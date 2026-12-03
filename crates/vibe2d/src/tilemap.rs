//! Layered tile rendering in virtual world coordinates.

use std::ops::Range;

use anyhow::{Result, ensure};
use vibe_render::TextureId;

use crate::{Color, Screen};

pub mod tiled;

/// One tile, backed by a full texture or a normalized atlas region.
#[derive(Clone, Copy, Debug)]
pub struct Tile {
    pub texture: TextureId,
    /// Normalized atlas rectangle in `[u, v, width, height]` order.
    pub uv_rect: [f32; 4],
    pub tint: Color,
}

impl Tile {
    pub fn new(texture: TextureId) -> Self {
        Self {
            texture,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            tint: Color::WHITE,
        }
    }
}

/// A dense rectangular tile layer with a `Screen` draw order.
pub struct TileLayer {
    draw_order: i32,
    dimensions: [usize; 2],
    tiles: Vec<Option<Tile>>,
}

impl TileLayer {
    fn index(&self, column: usize, row: usize) -> Option<usize> {
        let [columns, rows] = self.dimensions;
        (column < columns && row < rows).then(|| row * columns + column)
    }

    pub fn get(&self, column: usize, row: usize) -> Option<Tile> {
        self.tiles[self.index(column, row)?]
    }

    /// Set or clear a cell. Returns false if the coordinates are out of bounds.
    pub fn set(&mut self, column: usize, row: usize, tile: Option<Tile>) -> bool {
        let Some(index) = self.index(column, row) else {
            return false;
        };
        self.tiles[index] = tile;
        true
    }
}

/// Layered, orthogonal tilemap whose origin is the top left of the world.
pub struct TileMap {
    dimensions: [usize; 2],
    tile_size: [f32; 2],
    cells_per_layer: usize,
    layers: Vec<TileLayer>,
}

impl TileMap {
    /// `dimensions` is `[columns, rows]`. Tile sizes are in virtual pixels.
    pub fn new(dimensions: [usize; 2], tile_size: [f32; 2]) -> Result<Self> {
        ensure!(
            !dimensions.contains(&0),
            "tilemap dimensions must be positive"
        );
        let cells_per_layer = dimensions[0]
            .checked_mul(dimensions[1])
            .ok_or_else(|| anyhow::anyhow!("tilemap dimensions overflow"))?;
        ensure!(
            tile_size.iter().zip(dimensions).all(|(&size, count)| {
                size.is_finite() && size > 0.0 && (size * count as f32).is_finite()
            }),
            "tilemap tile sizes and world extents must be positive and finite"
        );
        Ok(Self {
            dimensions,
            tile_size,
            cells_per_layer,
            layers: Vec::new(),
        })
    }

    pub fn world_size(&self) -> [f32; 2] {
        [
            self.dimensions[0] as f32 * self.tile_size[0],
            self.dimensions[1] as f32 * self.tile_size[1],
        ]
    }

    /// Append an empty layer. Layers with the same draw order render in insertion order.
    pub fn add_layer(&mut self, draw_order: i32) -> Result<&mut TileLayer> {
        let mut tiles = Vec::new();
        tiles.try_reserve_exact(self.cells_per_layer)?;
        tiles.resize(self.cells_per_layer, None);
        let index = self.layers.len();
        self.layers.push(TileLayer {
            draw_order,
            dimensions: self.dimensions,
            tiles,
        });
        Ok(&mut self.layers[index])
    }

    pub fn layer_mut(&mut self, index: usize) -> Option<&mut TileLayer> {
        self.layers.get_mut(index)
    }

    /// Draw the cells that intersect the current camera viewport.
    ///
    /// The viewport includes screen shake. Tiles are axis-aligned; the
    /// previous rotation and draw layer are restored after rendering.
    pub fn draw(&self, screen: &mut Screen<'_>) {
        let camera = screen.camera();
        let shake = screen.shake();
        let [tile_width, tile_height] = self.tile_size;
        let columns = visible_cells(
            camera[0] - shake[0],
            screen.virtual_width,
            tile_width,
            self.dimensions[0],
        );
        let rows = visible_cells(
            camera[1] - shake[1],
            screen.virtual_height,
            tile_height,
            self.dimensions[1],
        );
        if columns.is_empty() || rows.is_empty() {
            return;
        }
        screen.rotated(0.0, |screen| {
            for layer in &self.layers {
                screen.on_layer(layer.draw_order, |screen| {
                    for row in rows.clone() {
                        for column in columns.clone() {
                            if let Some(tile) = layer.get(column, row) {
                                screen.draw_sprite_region_tinted(
                                    tile.texture,
                                    tile.uv_rect,
                                    [
                                        column as f32 * tile_width,
                                        row as f32 * tile_height,
                                        tile_width,
                                        tile_height,
                                    ],
                                    tile.tint,
                                );
                            }
                        }
                    }
                });
            }
        });
    }
}

fn visible_cells(offset: f32, viewport: f32, tile_size: f32, count: usize) -> Range<usize> {
    if !offset.is_finite() || !viewport.is_finite() || viewport <= 0.0 {
        return 0..0;
    }
    // Expand before dividing so very small viewports at tile boundaries retain
    // their fractional extent even when the world offset is much larger.
    let start = f64::from(offset);
    let end = start + f64::from(viewport);
    let tile_size = f64::from(tile_size);
    ((start / tile_size).floor() as usize).min(count)
        ..((end / tile_size).ceil() as usize).min(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn culling_excludes_touching_tiles_and_clamps_outside_viewports() {
        assert_eq!(visible_cells(16.0, 32.0, 16.0, 10), 1..3);
        assert_eq!(visible_cells(15.5, 32.0, 16.0, 10), 0..3);
        assert_eq!(visible_cells(-10.0, 16.0, 16.0, 10), 0..1);
        assert_eq!(visible_cells(-32.0, 16.0, 16.0, 10), 0..0);
        assert_eq!(visible_cells(160.0, 16.0, 16.0, 10), 10..10);
    }

    #[test]
    fn layers_are_independent_and_index_cells_by_column_and_row() {
        let mut map = TileMap::new([2, 3], [16.0, 8.0]).unwrap();
        let tile = Tile::new(TextureId(42));
        let layer = map.add_layer(1).unwrap();
        assert!(layer.set(1, 2, Some(tile)));
        assert!(!layer.set(2, 1, Some(tile)));
        assert!(map.add_layer(-1).unwrap().get(1, 2).is_none());
        let layer = map.layer_mut(0).unwrap();
        assert_eq!(layer.get(1, 2).unwrap().texture, tile.texture);
        assert!(layer.set(1, 2, None));
        assert!(layer.get(1, 2).is_none());
        assert_eq!(map.world_size(), [32.0, 24.0]);
    }
}
