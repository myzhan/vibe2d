//! Import finite orthogonal Tiled JSON maps into the engine's tile renderer.

use std::collections::HashMap;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use vibe_render::TextureId;

use super::{Tile, TileMap};
use crate::Color;

pub struct TiledMap {
    pub tiles: TileMap,
    pub objects: Vec<TiledObject>,
    pub collisions: Vec<TiledCollision>,
}

#[derive(Debug, Deserialize)]
pub struct TiledObject {
    pub id: u32,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub class: String,
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub height: f32,
    #[serde(default)]
    pub point: bool,
    #[serde(default)]
    pub properties: Vec<TiledProperty>,
    #[serde(default)]
    rotation: f32,
    #[serde(flatten)]
    extra: HashMap<String, Value>,
}

impl TiledObject {
    /// Class names are called `type` in most Tiled JSON versions.
    pub fn class(&self) -> &str {
        if self.class.is_empty() {
            &self.kind
        } else {
            &self.class
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct TiledProperty {
    pub name: String,
    pub value: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TiledCollisionKind {
    Solid,
    OneWay,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TiledCollision {
    /// Top-left position and size in virtual pixels.
    pub rect: [f32; 4],
    pub kind: TiledCollisionKind,
}

#[derive(Deserialize)]
struct MapData {
    orientation: String,
    #[serde(default)]
    infinite: bool,
    width: usize,
    height: usize,
    tilewidth: u32,
    tileheight: u32,
    layers: Vec<LayerData>,
    #[serde(default)]
    tilesets: Vec<TilesetRef>,
}

#[derive(Deserialize)]
struct LayerData {
    name: String,
    #[serde(default = "one")]
    opacity: f32,
    #[serde(default = "visible")]
    visible: bool,
    #[serde(default)]
    offsetx: f32,
    #[serde(default)]
    offsety: f32,
    #[serde(default = "one")]
    parallaxx: f32,
    #[serde(default = "one")]
    parallaxy: f32,
    tintcolor: Option<String>,
    #[serde(flatten)]
    data: LayerKind,
}

fn one() -> f32 {
    1.0
}
fn visible() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum LayerKind {
    #[serde(rename = "tilelayer")]
    Tiles {
        width: usize,
        height: usize,
        #[serde(default)]
        x: i32,
        #[serde(default)]
        y: i32,
        data: Vec<u32>,
    },
    #[serde(rename = "objectgroup")]
    Objects { objects: Vec<TiledObject> },
}

#[derive(Deserialize)]
struct TilesetRef {
    firstgid: u32,
    source: Option<String>,
    #[serde(flatten)]
    inline: Value,
}

#[derive(Deserialize)]
struct TilesetData {
    image: String,
    columns: u32,
    tilecount: u32,
    tilewidth: u32,
    tileheight: u32,
    #[serde(default)]
    margin: u32,
    #[serde(default)]
    spacing: u32,
    #[serde(default)]
    tiles: Vec<TileData>,
    tileoffset: Option<Position>,
}

#[derive(Deserialize)]
struct Position {
    x: i32,
    y: i32,
}

#[derive(Deserialize)]
struct TileData {
    id: u32,
    #[serde(default)]
    properties: Vec<TiledProperty>,
}

struct Tileset {
    start: u32,
    end: u32,
    texture: TextureId,
    size: [u32; 2],
    data: TilesetData,
    collisions: HashMap<u32, TiledCollisionKind>,
}

/// Import a Tiled JSON map. Resolve external JSON tilesets and atlas textures
/// with the supplied callbacks, which can read files or return bundled data.
/// The texture resolver receives the optional tileset source and its image path
/// as written in Tiled. Image paths are relative to their declaring document.
pub fn import(
    json: &[u8],
    mut tileset_bytes: impl FnMut(&str) -> Result<Vec<u8>>,
    mut texture: impl FnMut(Option<&str>, &str) -> Result<(TextureId, [u32; 2])>,
) -> Result<TiledMap> {
    let data: MapData = serde_json::from_slice(json).context("read Tiled map JSON")?;
    ensure!(
        data.orientation == "orthogonal" && !data.infinite,
        "Tiled import needs a finite orthogonal map"
    );
    let dimensions = [data.width, data.height];
    let cell_size = [data.tilewidth as f32, data.tileheight as f32];
    let mut tiles = TileMap::new(dimensions, cell_size)?;
    let mut tilesets = Vec::new();
    for entry in data.tilesets {
        let source = entry.source.as_deref();
        let definition: TilesetData = match source {
            Some(path) => serde_json::from_slice(&tileset_bytes(path)?)
                .with_context(|| format!("read external Tiled tileset {path:?}"))?,
            None => serde_json::from_value(entry.inline).context("read embedded Tiled tileset")?,
        };
        ensure!(
            [definition.tilewidth, definition.tileheight] == [data.tilewidth, data.tileheight],
            "Tiled tileset {:?} must use the map's cell size",
            definition.image
        );
        tilesets.push(Tileset::new(
            entry.firstgid,
            definition,
            source,
            &mut texture,
        )?);
    }
    tilesets.sort_unstable_by_key(|set| set.start);
    ensure!(
        tilesets.windows(2).all(|sets| sets[0].end <= sets[1].start),
        "overlapping Tiled tileset GID ranges"
    );

    let mut objects = Vec::new();
    let mut collisions = Vec::new();
    let mut draw_order = -i32::try_from(data.layers.len())?;
    for layer in data.layers {
        match layer.data {
            LayerKind::Tiles {
                width,
                height,
                x,
                y,
                data,
            } => {
                ensure!(
                    [width, height] == dimensions && data.len() == tiles.cells_per_layer,
                    "Tiled layer {:?} has inconsistent dimensions or cell count",
                    layer.name
                );
                ensure!(
                    x == 0 && y == 0 && layer.offsetx == 0.0 && layer.offsety == 0.0,
                    "Tiled tile layer {:?} must start at the map origin",
                    layer.name
                );
                ensure!(
                    layer.parallaxx == 1.0 && layer.parallaxy == 1.0 && layer.tintcolor.is_none(),
                    "Tiled tile layer {:?} uses parallax or tint",
                    layer.name
                );
                ensure!(
                    (0.0..=1.0).contains(&layer.opacity),
                    "invalid opacity in Tiled layer {:?}",
                    layer.name
                );
                if !layer.visible {
                    continue;
                }
                let output = tiles.add_layer(draw_order)?;
                draw_order += 1;
                for (index, gid) in data.into_iter().enumerate() {
                    let id = gid & 0x0fff_ffff;
                    if id == 0 {
                        continue;
                    }
                    ensure!(
                        gid & 0x2000_0000 == 0,
                        "Tiled layer {:?} contains a diagonal flip at cell {index}",
                        layer.name
                    );
                    let set_index = tilesets.partition_point(|set| set.start <= id);
                    let set = set_index
                        .checked_sub(1)
                        .and_then(|index| tilesets.get(index))
                        .filter(|set| id < set.end)
                        .with_context(|| {
                            format!("unknown Tiled GID {id} in layer {:?}", layer.name)
                        })?;
                    let column = index % width;
                    let row = index / width;
                    let local = id - set.start;
                    output.set(column, row, Some(set.tile(local, gid, layer.opacity)));
                    if let Some(&kind) = set.collisions.get(&local) {
                        let [w, h] = cell_size;
                        collisions.push(TiledCollision {
                            rect: [column as f32 * w, row as f32 * h, w, h],
                            kind,
                        });
                    }
                }
            }
            LayerKind::Objects {
                objects: layer_objects,
            } => {
                for mut object in layer_objects {
                    ensure!(
                        object.rotation == 0.0
                            && ![
                                "gid", "ellipse", "polygon", "polyline", "text", "template",
                                "capsule"
                            ]
                            .iter()
                            .any(|key| object.extra.contains_key(*key)),
                        "Tiled object {} in {:?} must be a point or an axis-aligned rectangle",
                        object.id,
                        layer.name
                    );
                    object.x += layer.offsetx;
                    object.y += layer.offsety;
                    ensure!(
                        [object.x, object.y, object.width, object.height]
                            .iter()
                            .all(|value| value.is_finite()),
                        "Tiled object {} in {:?} has invalid coordinates",
                        object.id,
                        layer.name
                    );
                    objects.push(object);
                }
            }
        }
    }
    Ok(TiledMap {
        tiles,
        objects,
        collisions,
    })
}

impl Tileset {
    fn new(
        start: u32,
        data: TilesetData,
        source: Option<&str>,
        texture: &mut impl FnMut(Option<&str>, &str) -> Result<(TextureId, [u32; 2])>,
    ) -> Result<Self> {
        let end = start
            .checked_add(data.tilecount)
            .context("Tiled tileset GID overflow")?;
        ensure!(
            start > 0
                && end <= 0x1000_0000
                && data.tilecount > 0
                && data.columns > 0
                && data.tilewidth > 0
                && data.tileheight > 0,
            "invalid Tiled tileset dimensions or GID range"
        );
        ensure!(
            data.tileoffset
                .as_ref()
                .is_none_or(|offset| offset.x == 0 && offset.y == 0),
            "Tiled tileset {:?} must have zero tile offset",
            data.image
        );
        let (texture, size) = texture(source, &data.image)
            .with_context(|| format!("resolve Tiled tileset image {:?}", data.image))?;
        let columns = data.columns.min(data.tilecount);
        let rows = data.tilecount.div_ceil(data.columns);
        for (count, cell, extent) in [
            (columns, data.tilewidth, size[0]),
            (rows, data.tileheight, size[1]),
        ] {
            let needed = u64::from(data.margin)
                + u64::from(count - 1) * u64::from(data.spacing)
                + u64::from(count) * u64::from(cell);
            ensure!(
                needed <= u64::from(extent),
                "Tiled tileset {:?} exceeds the loaded atlas",
                data.image
            );
        }
        let mut collisions = HashMap::new();
        for tile in &data.tiles {
            ensure!(
                tile.id < data.tilecount,
                "invalid local tile ID {} in {:?}",
                tile.id,
                data.image
            );
            for property in &tile.properties {
                if property.name != "collision" {
                    continue;
                }
                let kind = match property.value.as_str() {
                    Some("solid") => TiledCollisionKind::Solid,
                    Some("one_way") => TiledCollisionKind::OneWay,
                    _ => bail!(
                        "unknown Tiled collision property on tile {} in {:?}",
                        tile.id,
                        data.image
                    ),
                };
                ensure!(
                    collisions.insert(tile.id, kind).is_none(),
                    "duplicate Tiled collision property on tile {}",
                    tile.id
                );
            }
        }
        Ok(Self {
            start,
            end,
            texture,
            size,
            data,
            collisions,
        })
    }

    fn tile(&self, local: u32, gid: u32, opacity: f32) -> Tile {
        let data = &self.data;
        let [width, height] = self.size.map(|size| size as f32);
        let uv = |index: u32, cell: u32, atlas: f32, flip: bool| {
            let start = data.margin as f32 + index as f32 * (cell as f32 + data.spacing as f32);
            let cell = cell as f32;
            if flip {
                [(start + cell) / atlas, -cell / atlas]
            } else {
                [start / atlas, cell / atlas]
            }
        };
        let [u, w] = uv(
            local % data.columns,
            data.tilewidth,
            width,
            gid & 0x8000_0000 != 0,
        );
        let [v, h] = uv(
            local / data.columns,
            data.tileheight,
            height,
            gid & 0x4000_0000 != 0,
        );
        Tile {
            texture: self.texture,
            uv_rect: [u, v, w, h],
            tint: Color {
                a: opacity,
                ..Color::WHITE
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &[u8] = br#"{
        "orientation":"orthogonal","width":3,"height":1,"tilewidth":8,"tileheight":8,
        "tilesets":[{"firstgid":10,"source":"sets/terrain.tsj"},
            {"firstgid":1,"image":"decor.png","columns":1,"tilecount":1,"tilewidth":8,"tileheight":8}],
        "layers":[
            {"name":"Terrain","type":"tilelayer","width":3,"height":1,"opacity":0.5,
             "data":[1,2147483659,0]},
            {"name":"Markers","type":"objectgroup","offsetx":2,
             "objects":[{"id":1,"name":"Start","type":"spawn","point":true,"x":3,"y":4}]}
        ]
    }"#;

    const TERRAIN: &[u8] = br#"{
        "image":"terrain.png","columns":2,"tilecount":2,"tilewidth":8,"tileheight":8,
        "margin":1,"spacing":2,
        "tiles":[{"id":1,"properties":[{"name":"collision","value":"one_way"}]}]
    }"#;

    #[test]
    fn maps_gid_to_atlas_and_reads_collision_and_marker_data() -> Result<()> {
        let mut map = import(
            MAP,
            |path| {
                assert_eq!(path, "sets/terrain.tsj");
                Ok(TERRAIN.to_vec())
            },
            |source, image| match (source, image) {
                (Some("sets/terrain.tsj"), "terrain.png") => Ok((TextureId(2), [20, 10])),
                (None, "decor.png") => Ok((TextureId(1), [8, 8])),
                _ => bail!("unexpected atlas lookup"),
            },
        )?;
        assert_eq!(map.tiles.world_size(), [24.0, 8.0]);
        let layer = map.tiles.layer_mut(0).context("missing layer")?;
        assert_eq!(
            layer.get(0, 0).context("missing decor")?.texture,
            TextureId(1)
        );
        let terrain = layer.get(1, 0).context("missing terrain")?;
        assert_eq!(terrain.texture, TextureId(2));
        assert_eq!(terrain.uv_rect, [19.0 / 20.0, 0.1, -0.4, 0.8]);
        assert_eq!(terrain.tint.a, 0.5);
        assert!(layer.get(2, 0).is_none());
        assert_eq!(
            map.collisions,
            [TiledCollision {
                rect: [8.0, 0.0, 8.0, 8.0],
                kind: TiledCollisionKind::OneWay,
            }]
        );
        assert_eq!(map.objects[0].class(), "spawn");
        assert_eq!([map.objects[0].x, map.objects[0].y], [5.0, 4.0]);
        Ok(())
    }

    #[test]
    fn rejects_unknown_gids_and_inconsistent_layer_sizes() -> Result<()> {
        let json = std::str::from_utf8(MAP)?;
        for (replacement, message) in [
            ("1,12,0", "unknown Tiled GID 12"),
            ("1,11", "inconsistent dimensions or cell count"),
            ("1,536870923,0", "diagonal flip"),
        ] {
            let json = json.replace("1,2147483659,0", replacement);
            let result = import(
                json.as_bytes(),
                |_| Ok(TERRAIN.to_vec()),
                |source, _| {
                    Ok((
                        TextureId(1),
                        if source.is_some() { [20, 10] } else { [8, 8] },
                    ))
                },
            );
            let error = result.err().context("unexpectedly imported invalid map")?;
            assert!(error.to_string().contains(message), "{error:#}");
        }
        Ok(())
    }
}
