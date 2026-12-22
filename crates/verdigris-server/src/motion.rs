use crate::knockback::{cosine, sine};

const GRAVITY: f64 = 0.08;
const AIR_DRAG: f64 = 0.98f32 as f64;
const AIR_SLIDE: f64 = 0.91f32 as f64;
const GROUND_SLIDE: f64 = (0.6f32 * 0.91f32) as f64;
const WATER_DRAG: f64 = 0.8f32 as f64;
const WATER_SINK: f64 = 0.005;
const FLIGHT_DRAG: f64 = 0.6;
const STILL: f64 = 0.003;
const JUMP: f64 = 0.42f32 as f64;
const SPRINT_LEAP: f64 = 0.2f32 as f64;
const SAME: f64 = 1.0e-7;
const BRAKED: f64 = 0.6;
const LONGEST_STEP: f64 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Medium {
    pub(crate) on_ground: bool,
    pub(crate) in_water: bool,
    pub(crate) flying: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Audience {
    Everyone,
    Others,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Motion {
    pub(crate) velocity: [f64; 3],
    pub(crate) bumped: bool,
    pub(crate) pushed: bool,
    sent: [f64; 3],
    known: [f64; 3],
    walked: bool,
}

impl Motion {
    pub(crate) fn known(&self) -> [f64; 3] {
        self.known
    }

    pub(crate) fn walk(&mut self, delta: [f64; 3]) {
        self.walked = true;
        let length: f64 = delta.iter().map(|value| value * value).sum();
        self.known = if length <= LONGEST_STEP {
            delta
        } else {
            [0.0; 3]
        };
    }

    pub(crate) fn end_client_tick(&mut self) -> bool {
        let stopped = !std::mem::take(&mut self.walked) && self.known != [0.0; 3];
        if stopped {
            self.known = [0.0; 3];
        }
        stopped
    }

    pub(crate) fn jump(&mut self, yaw: f32, sprinting: bool) {
        self.velocity[1] = JUMP;
        if sprinting {
            self.velocity[0] -= sine(yaw) * SPRINT_LEAP;
            self.velocity[2] += cosine(yaw) * SPRINT_LEAP;
        }
        self.pushed = true;
    }

    pub(crate) fn brake(&mut self) {
        self.velocity[0] *= BRAKED;
        self.velocity[2] *= BRAKED;
    }

    pub(crate) fn step(&mut self, medium: Medium) {
        let [x, y, z] = self
            .velocity
            .map(|value| if value.abs() < STILL { 0.0 } else { value });
        let slide = if medium.in_water {
            WATER_DRAG
        } else if medium.on_ground {
            GROUND_SLIDE
        } else {
            AIR_SLIDE
        };
        let y = if medium.on_ground { y.max(0.0) } else { y };
        let y = if medium.flying {
            y * FLIGHT_DRAG
        } else if medium.in_water {
            y * WATER_DRAG - WATER_SINK
        } else {
            (y - GRAVITY) * AIR_DRAG
        };
        self.velocity = [x * slide, y, z * slide];
    }

    pub(crate) fn take_news(&mut self) -> Option<(Audience, [f64; 3])> {
        let bumped = std::mem::take(&mut self.bumped);
        let pushed = std::mem::take(&mut self.pushed);
        let gap: f64 = (0..3)
            .map(|axis| (self.velocity[axis] - self.sent[axis]).powi(2))
            .sum();
        let audience = if bumped {
            Audience::Everyone
        } else if pushed && gap > SAME {
            Audience::Others
        } else {
            return None;
        };
        self.sent = self.velocity;
        Some((audience, self.velocity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUND: Medium = Medium {
        on_ground: true,
        in_water: false,
        flying: false,
    };
    const AIR: Medium = Medium {
        on_ground: false,
        ..GROUND
    };

    #[test]
    fn repos_au_sol_puis_saut() {
        let mut motion = Motion::default();
        for _ in 0..5 {
            motion.step(GROUND);
            assert_eq!(motion.velocity, [0.0, -0.0784000015258789, 0.0]);
        }
        motion.jump(0.0, false);
        assert_eq!(motion.velocity[1], 0.41999998688697815);
        motion.step(AIR);
        assert_eq!(motion.velocity[1], 0.33319999363422365);
        for _ in 0..30 {
            motion.step(AIR);
        }
        assert!(motion.velocity[1] < -1.0);
        motion.step(GROUND);
        assert_eq!(motion.velocity[1], -0.0784000015258789);
    }

    #[test]
    fn elan_du_sprint_et_frottement() {
        let mut motion = Motion::default();
        motion.jump(0.0, true);
        assert_eq!(motion.velocity[2], 0.20000000298023224);
        motion.step(AIR);
        assert_eq!(motion.velocity[2], 0.20000000298023224 * AIR_SLIDE);
        motion.step(GROUND);
        assert!(motion.velocity[2] < 0.1);
        for _ in 0..20 {
            motion.step(GROUND);
        }
        assert_eq!(motion.velocity[2], 0.0);
    }

    #[test]
    fn mouvement_connu_oublie_au_tick_immobile() {
        let mut motion = Motion::default();
        motion.walk([0.2, 0.0, 0.1]);
        assert!(!motion.end_client_tick());
        assert_eq!(motion.known(), [0.2, 0.0, 0.1]);
        assert!(motion.end_client_tick());
        assert_eq!(motion.known(), [0.0; 3]);
        for forged in [[f64::NAN, 0.0, 0.0], [0.0, 10.1, 0.0], [f64::MAX; 3]] {
            motion.walk(forged);
            assert_eq!(motion.known(), [0.0; 3]);
        }
    }

    #[test]
    fn vitesse_envoyee_une_seule_fois() {
        let mut motion = Motion::default();
        motion.step(GROUND);
        assert_eq!(motion.take_news(), None);
        motion.pushed = true;
        let rest = motion.velocity;
        assert_eq!(motion.take_news(), Some((Audience::Others, rest)));
        motion.pushed = true;
        assert_eq!(motion.take_news(), None);
        motion.bumped = true;
        assert_eq!(motion.take_news(), Some((Audience::Everyone, rest)));
    }
}
