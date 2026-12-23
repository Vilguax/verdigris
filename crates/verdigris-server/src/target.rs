use verdigris_protocol::collision::Aabb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prey {
    Player(u128),
    Creature(i32),
}

#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub(crate) prey: Prey,
    pub(crate) entity_type: i32,
    pub(crate) feet: [f64; 3],
    pub(crate) half: f64,
    pub(crate) height: f64,
    pub(crate) on_ground: bool,
    pub(crate) drift: [f64; 3],
    pub(crate) alive: bool,
    pub(crate) spectator: bool,
}

impl Target {
    pub(crate) fn bounds(&self) -> Aabb {
        let [x, y, z] = self.feet;
        Aabb {
            min: [x - self.half, y, z - self.half],
            max: [x + self.half, y + self.height, z + self.half],
        }
    }

    pub(crate) fn middle(&self) -> [f64; 3] {
        let [x, y, z] = self.feet;
        [x, y + self.height * 0.5, z]
    }
}
