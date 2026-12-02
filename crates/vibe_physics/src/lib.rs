//! Axis-aligned kinematic bodies and static colliders.

use std::collections::HashMap;

use glam::Vec2;
use vibe_aoi::{AoiWorld, Shape};

pub use vibe_aoi::EntityId as ColliderId;

/// An axis-aligned rectangle, using a top-left corner and positive dimensions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    min: Vec2,
    size: Vec2,
}

impl Aabb {
    pub fn new(min: Vec2, size: Vec2) -> Option<Self> {
        let max = min + size;
        (min.is_finite()
            && size.is_finite()
            && max.is_finite()
            && max.cmpgt(min).all()
            && size.cmpgt(Vec2::ZERO).all())
        .then_some(Self { min, size })
    }

    pub fn min(self) -> Vec2 {
        self.min
    }

    pub fn max(self) -> Vec2 {
        self.min + self.size
    }

    pub fn size(self) -> Vec2 {
        self.size
    }

    fn shape(self) -> Shape {
        let half = self.size * 0.5;
        Shape::aabb(self.min + half, half)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColliderKind {
    Solid,
    /// Accepts downward landings from above. The Y axis increases downwards.
    OneWay,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Contacts {
    pub left: bool,
    pub right: bool,
    pub ceiling: bool,
    pub ground: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub body: Aabb,
    pub contacts: Contacts,
}

/// Static geometry indexed by the AOI broadphase.
pub struct CollisionWorld {
    aoi: AoiWorld,
    colliders: HashMap<ColliderId, (Aabb, ColliderKind)>,
}

impl CollisionWorld {
    /// Size of the world's positive quadrant in virtual pixels.
    pub fn new(world_size: Vec2) -> Self {
        Self {
            aoi: AoiWorld::new(world_size),
            colliders: HashMap::new(),
        }
    }

    pub fn insert(&mut self, bounds: Aabb, kind: ColliderKind) -> ColliderId {
        let id = self.aoi.insert(bounds.shape());
        self.colliders.insert(id, (bounds, kind));
        id
    }

    /// Removes a collider. Handles may be reused after removal.
    pub fn remove(&mut self, id: ColliderId) {
        self.colliders.remove(&id);
        self.aoi.remove(id);
    }

    /// Sweep the requested offset along X, then Y, stopping at each first contact.
    ///
    /// The caller controls velocity, gravity, and the timestep. Contacts report
    /// blocked motion, including a move that lands exactly on a surface. Spawn
    /// bodies clear of solid geometry since the sweep assumes a clear start.
    pub fn move_body(&mut self, body: Aabb, delta: Vec2) -> Motion {
        let mut motion = Motion {
            body,
            contacts: Contacts::default(),
        };
        if Aabb::new(body.min + delta, body.size).is_none() {
            return motion;
        }
        let x_hit = self.move_axis(&mut motion.body, 0, delta.x);
        let y_hit = self.move_axis(&mut motion.body, 1, delta.y);
        motion.contacts.left = x_hit && delta.x < 0.0;
        motion.contacts.right = x_hit && delta.x > 0.0;
        motion.contacts.ceiling = y_hit && delta.y < 0.0;
        motion.contacts.ground = y_hit && delta.y > 0.0;
        motion
    }

    fn move_axis(&mut self, body: &mut Aabb, axis: usize, delta: f32) -> bool {
        if delta == 0.0 {
            return false;
        }
        let start = body.min[axis];
        let mut end = start + delta;
        let mut sweep_min = body.min;
        let mut sweep_max = body.max();
        sweep_min[axis] = start.min(end);
        sweep_max[axis] = start.max(end) + body.size[axis];
        // AOI reconstructs query bounds from center and half-extents. Pad its
        // coarse rectangle so rounding cannot hide a contact on the boundary.
        let largest_coordinate = sweep_min.abs().max(sweep_max.abs());
        let padding = largest_coordinate.max(Vec2::ONE) * (8.0 * f32::EPSILON);
        let cross = 1 - axis;
        let mut hit = false;
        for id in self
            .aoi
            .query_aabb(sweep_min - padding, sweep_max + padding)
        {
            let (bounds, kind) = self.colliders[&id];
            if kind == ColliderKind::OneWay && !(axis == 1 && delta > 0.0) {
                continue;
            }
            let obstacle_max = bounds.max();
            // Touching edges on the other axis must allow sliding along a wall.
            if body.min[cross] >= obstacle_max[cross] || body.max()[cross] <= bounds.min[cross] {
                continue;
            }
            if delta > 0.0 {
                let boundary = bounds.min[axis] - body.size[axis];
                if start <= boundary && boundary <= end {
                    end = boundary;
                    hit = true;
                }
            } else {
                let boundary = obstacle_max[axis];
                if end <= boundary && boundary <= start {
                    end = boundary;
                    hit = true;
                }
            }
        }
        body.min[axis] = end;
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Aabb {
        Aabb::new(Vec2::new(x, y), Vec2::new(width, height)).unwrap()
    }

    #[test]
    fn sweeps_to_nearest_wall_even_when_motion_crosses_multiple_colliders() {
        let mut world = CollisionWorld::new(Vec2::splat(256.0));
        world.insert(rect(80.0, 16.0, 16.0, 32.0), ColliderKind::Solid);
        world.insert(rect(48.0, 16.0, 16.0, 32.0), ColliderKind::Solid);
        let motion = world.move_body(rect(0.0, 20.0, 8.0, 8.0), Vec2::new(120.0, 8.0));
        assert_eq!(motion.body.min(), Vec2::new(40.0, 28.0));
        assert!(motion.contacts.right);
        assert!(!motion.contacts.ground);
        let motion = world.move_body(rect(128.0, 20.0, 8.0, 8.0), Vec2::new(-100.0, 0.0));
        assert_eq!(motion.body.min().x, 96.0);
        assert!(motion.contacts.left);
    }

    #[test]
    fn one_way_accepts_only_downward_crossings_from_above() {
        let mut world = CollisionWorld::new(Vec2::splat(256.0));
        world.insert(rect(16.0, 32.0, 48.0, 16.0), ColliderKind::OneWay);
        let motion = world.move_body(rect(20.0, 54.0, 8.0, 8.0), Vec2::new(0.0, -40.0));
        assert_eq!(motion.body.min().y, 14.0);
        assert_eq!(motion.contacts, Contacts::default());
        let motion = world.move_body(motion.body, Vec2::new(0.0, 10.0));
        assert_eq!(motion.body.min().y, 24.0);
        assert!(motion.contacts.ground);
        let motion = world.move_body(rect(0.0, 34.0, 8.0, 8.0), Vec2::new(20.0, 20.0));
        assert_eq!(motion.body.min(), Vec2::new(20.0, 54.0));
        assert_eq!(motion.contacts, Contacts::default());
    }

    #[test]
    fn solid_ceiling_stops_upward_motion_until_removed() {
        let mut world = CollisionWorld::new(Vec2::splat(256.0));
        let collider = world.insert(rect(0.0, 16.0, 32.0, 16.0), ColliderKind::Solid);
        let body = rect(12.0, 48.0, 8.0, 8.0);
        let up = Vec2::new(0.0, -48.0);
        let motion = world.move_body(body, up);
        assert_eq!(motion.body.min().y, 32.0);
        assert!(motion.contacts.ceiling);
        world.remove(collider);
        assert_eq!(world.move_body(body, up).body.min().y, 0.0);
    }
}
