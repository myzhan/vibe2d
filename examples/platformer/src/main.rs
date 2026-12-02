use vibe_physics::{Aabb, ColliderKind, CollisionWorld};
use vibe2d::prelude::*;

const CELL: f32 = 16.0;
const COLUMNS: usize = 60;
const ROWS: usize = 12;
const PLAYER_SIZE: Vec2 = Vec2::new(10.0, 12.0);
const START: Vec2 = Vec2::new(42.0, 148.0);
const GOAL_X: f32 = CELL * 57.0;

struct RelayRun {
    map: TileMap,
    collision: CollisionWorld,
    body: Aabb,
    vertical_speed: f32,
    grounded: bool,
    won: bool,
    white: TextureId,
}

fn paint(layer: &mut TileLayer, column: usize, row: usize, texture: TextureId, hex: u32) {
    let tile = Tile {
        tint: Color::from_hex(hex),
        ..Tile::new(texture)
    };
    layer.set(column, row, Some(tile));
}

fn add_surface(
    layer: &mut TileLayer,
    collision: &mut CollisionWorld,
    (column, row): (usize, usize),
    kind: ColliderKind,
    white: TextureId,
) {
    let tint = match kind {
        ColliderKind::Solid => 0x29475d,
        ColliderKind::OneWay => 0x326e62,
    };
    paint(layer, column, row, white, tint);
    let min = Vec2::new(column as f32 * CELL, row as f32 * CELL);
    collision.insert(Aabb::new(min, Vec2::splat(CELL)).unwrap(), kind);
}

impl RelayRun {
    fn reset(&mut self) {
        self.body = Aabb::new(START, PLAYER_SIZE).unwrap();
        self.vertical_speed = 0.0;
        self.grounded = true;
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
        let mut map = TileMap::new([COLUMNS, ROWS], [CELL, CELL]).unwrap();
        let mut collision = CollisionWorld::new(Vec2::from_array(map.world_size()));
        let sky = map.add_layer(-2).unwrap();
        for column in (0..COLUMNS).step_by(3) {
            paint(sky, column, (column * 7) % 5, white, 0x152b44);
        }
        let structures = map.add_layer(-1).unwrap();
        for column in 0..COLUMNS {
            if (15..18).contains(&column)
                || (32..36).contains(&column)
                || (46..49).contains(&column)
            {
                continue;
            }
            add_surface(
                structures,
                &mut collision,
                (column, 10),
                ColliderKind::Solid,
                white,
            );
            paint(structures, column, 11, white, 0x1a3549);
        }
        for (row, columns) in [(6, 2..5), (8, 14..19), (8, 31..37), (8, 45..50)] {
            for column in columns {
                add_surface(
                    structures,
                    &mut collision,
                    (column, row),
                    ColliderKind::OneWay,
                    white,
                );
            }
        }
        for (column, row) in [(24, 9), (25, 9), (25, 8), (41, 9), (42, 9)] {
            add_surface(
                structures,
                &mut collision,
                (column, row),
                ColliderKind::Solid,
                white,
            );
        }
        Self {
            map,
            collision,
            body: Aabb::new(START, PLAYER_SIZE).unwrap(),
            vertical_speed: 0.0,
            grounded: true,
            won: false,
            white,
        }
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
        if self.body.min().y > ROWS as f32 * CELL + 24.0 || self.body.min().x < -24.0 {
            self.reset();
        }
        self.won = self.body.min().x >= GOAL_X && self.grounded;
    }

    fn draw(&self, _ctx: &Context, screen: &mut Screen) {
        screen.set_camera(self.camera_x(screen.virtual_width), 0.0);
        self.map.draw(screen);
        let player = self.body.min();
        let signal = if self.won { 0x9feaa2 } else { 0xfce59b };
        for (rect, color) in [
            ([GOAL_X, 117.0, 3.0, 43.0], 0x83a3c8),
            ([GOAL_X + 3.0, 117.0, 17.0, 11.0], signal),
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
