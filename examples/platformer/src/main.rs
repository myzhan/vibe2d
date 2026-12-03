use anyhow::{Context as _, ensure};
use vibe_physics::{Aabb, ColliderKind, CollisionWorld};
use vibe2d::prelude::*;
use vibe2d::tilemap::tiled::{self, TiledCollisionKind, TiledObject};

const PLAYER_SIZE: Vec2 = Vec2::new(10.0, 12.0);

struct RelayRun {
    map: TileMap,
    collision: CollisionWorld,
    body: Aabb,
    spawn: Aabb,
    goal: Vec2,
    vertical_speed: f32,
    grounded: bool,
    won: bool,
    white: TextureId,
}

fn marker(objects: &[TiledObject], class: &str) -> anyhow::Result<Vec2> {
    let mut markers = objects.iter().filter(|object| object.class() == class);
    let marker = markers
        .next()
        .with_context(|| format!("missing {class} marker"))?;
    ensure!(
        marker.point && markers.next().is_none(),
        "expected one {class} point marker"
    );
    Ok(Vec2::new(marker.x, marker.y))
}

impl RelayRun {
    fn reset(&mut self) {
        self.body = self.spawn;
        self.vertical_speed = 0.0;
        self.grounded = self
            .collision
            .move_body(self.body, Vec2::Y * 0.01)
            .contacts
            .ground;
        self.won = false;
    }

    fn camera_x(&self, viewport: f32) -> f32 {
        let limit = (self.map.world_size()[0] - viewport).max(0.0);
        (self.body.min().x - viewport * 0.4).clamp(0.0, limit)
    }
}

impl Game for RelayRun {
    fn new(ctx: &mut Context, renderer: &Renderer) -> Self {
        let white = ctx
            .assets
            .register_texture("platformer_white", renderer.create_white_pixel_texture());
        let tiled::TiledMap {
            tiles: map,
            objects,
            collisions,
        } = tiled::import(
            include_bytes!("../assets/relay-run.tmj"),
            |source| {
                ensure!(
                    source == "relay-tiles.tsj",
                    "unexpected Relay Run tileset {source:?}"
                );
                Ok(include_bytes!("../assets/relay-tiles.tsj").to_vec())
            },
            |_, image| {
                ensure!(
                    image == "relay-tiles.png",
                    "unexpected Relay Run atlas {image:?}"
                );
                let texture = ctx
                    .assets
                    .texture_id("relay_tiles")
                    .context("missing relay_tiles texture")?;
                let (width, height) = ctx.assets.texture_size(texture);
                Ok((texture, [width, height]))
            },
        )
        .expect("import Relay Run map");
        let spawn = marker(&objects, "spawn").expect("read Relay Run spawn");
        let spawn = Aabb::new(spawn, PLAYER_SIZE).expect("valid Relay Run spawn");
        let goal = marker(&objects, "goal").expect("read Relay Run goal");
        let mut collision = CollisionWorld::new(Vec2::from_array(map.world_size()));
        for surface in collisions {
            let [x, y, width, height] = surface.rect;
            let bounds = Aabb::new(Vec2::new(x, y), Vec2::new(width, height))
                .expect("valid Tiled collision cell");
            let kind = match surface.kind {
                TiledCollisionKind::Solid => ColliderKind::Solid,
                TiledCollisionKind::OneWay => ColliderKind::OneWay,
            };
            collision.insert(bounds, kind);
        }
        let mut game = Self {
            map,
            collision,
            body: spawn,
            spawn,
            goal,
            vertical_speed: 0.0,
            grounded: false,
            won: false,
            white,
        };
        game.reset();
        game
    }

    fn update(&mut self, _ctx: &mut Context, dt: f32, input: &InputState) {
        if input.is_action_just_pressed("restart") {
            self.reset();
            return;
        }
        if self.won {
            return;
        }
        let direction =
            input.is_action_pressed("right") as i32 - input.is_action_pressed("left") as i32;
        if self.grounded && input.is_action_just_pressed("jump") {
            self.vertical_speed = -315.0;
        }
        let dt = dt.min(1.0 / 30.0);
        self.vertical_speed = (self.vertical_speed + 650.0 * dt).min(300.0);
        let motion = self.collision.move_body(
            self.body,
            Vec2::new(direction as f32 * 115.0, self.vertical_speed) * dt,
        );
        self.body = motion.body;
        self.grounded = motion.contacts.ground;
        if self.grounded || motion.contacts.ceiling {
            self.vertical_speed = 0.0;
        }
        if self.body.min().y > self.map.world_size()[1] + 24.0 || self.body.min().x < -24.0 {
            self.reset();
        }
        self.won = self.body.min().x >= self.goal.x && self.grounded;
    }

    fn draw(&self, _ctx: &Context, screen: &mut Screen) {
        screen.set_camera(self.camera_x(screen.virtual_width), 0.0);
        self.map.draw(screen);
        let player = self.body.min();
        let signal = if self.won { 0x9feaa2 } else { 0xfce59b };
        for (rect, color) in [
            ([self.goal.x, self.goal.y, 3.0, 43.0], 0x83a3c8),
            ([self.goal.x + 3.0, self.goal.y, 17.0, 11.0], signal),
            ([player.x, player.y, PLAYER_SIZE.x, PLAYER_SIZE.y], 0xf3b478),
            ([player.x + 2.0, player.y + 2.0, 6.0, 4.0], 0x30496a),
        ] {
            screen.draw_sprite_region_tinted(
                self.white,
                [0.0, 0.0, 1.0, 1.0],
                rect,
                Color::from_hex(color),
            );
        }
    }

    fn clear_color(&self) -> Color {
        Color::from_hex(0x0b182b)
    }

    #[cfg(feature = "vdp")]
    fn inspect(&self) -> serde_json::Value {
        #[derive(serde::Serialize)]
        struct PlayerView {
            x: f32,
            y: f32,
            grounded: bool,
            won: bool,
        }
        let position = self.body.min();
        serde_json::to_value(PlayerView {
            x: position.x,
            y: position.y,
            grounded: self.grounded,
            won: self.won,
        })
        .unwrap_or(serde_json::Value::Null)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    vibe2d::run::<RelayRun>("game.yaml");
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn web_main() {
    wasm_bindgen_futures::spawn_local(async {
        vibe2d::run_web::<RelayRun>("game.yaml").await;
    });
}
