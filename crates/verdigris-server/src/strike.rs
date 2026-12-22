use verdigris_protocol::damage::{MACE_SMASH, PLAYER_ATTACK};

use crate::enchants::Enchants;

const FULL_CHARGE: f32 = 0.9;
const CRITICAL: f32 = 1.5;
const SMASH_FALL: f64 = 1.5;
const SWEEP_SPEED: f64 = 2.5;
const SPRINT_SHOVE: f32 = 0.5;
const TICKS_PER_SECOND: f64 = 20.0;

pub(crate) fn delay(attack_speed: f64) -> f32 {
    (1.0 / attack_speed * TICKS_PER_SECOND) as f32
}

pub(crate) fn charge(ticks: i32, lead: f32, attack_speed: f64) -> f32 {
    ((ticks as f32 + lead) / delay(attack_speed)).clamp(0.0, 1.0)
}

pub(crate) struct Attack<'a> {
    pub(crate) damage: f32,
    pub(crate) charge: f32,
    pub(crate) kind: Option<i32>,
    pub(crate) enchants: &'a Enchants,
    pub(crate) target: i32,
    pub(crate) sprinting: bool,
    pub(crate) on_ground: bool,
    pub(crate) hindered: bool,
    pub(crate) fall: f64,
    pub(crate) movement: [f64; 3],
    pub(crate) movement_speed: f64,
    pub(crate) sweeps: bool,
    pub(crate) smashes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stroke {
    pub(crate) kind: i32,
    pub(crate) base: f32,
    pub(crate) bonus: f32,
    pub(crate) charge: f32,
    pub(crate) full: bool,
    pub(crate) sprint: bool,
    pub(crate) critical: bool,
    pub(crate) sweeping: bool,
    pub(crate) smash: Option<f64>,
}

impl Attack<'_> {
    pub(crate) fn stroke(&self) -> Option<Stroke> {
        let charge = self.charge;
        let bonus = charge * (self.enchants.sharpen(self.damage, self.target) - self.damage);
        let mut base = self.damage * tempered(charge);
        if base <= 0.0 && bonus <= 0.0 {
            return None;
        }
        let full = charge > FULL_CHARGE;
        let sprint = full && self.sprinting;
        let smash = (self.smashes && self.fall > SMASH_FALL).then_some(self.fall);
        if let Some(fall) = smash {
            base += smash_bonus(fall, self.enchants.density());
        }
        let critical =
            full && self.fall > 0.0 && !self.on_ground && !self.hindered && !self.sprinting;
        if critical {
            base *= CRITICAL;
        }
        let kind = self.kind.unwrap_or(if smash.is_some() {
            MACE_SMASH
        } else {
            PLAYER_ATTACK
        });
        Some(Stroke {
            kind,
            base,
            bonus,
            charge,
            full,
            sprint,
            critical,
            sweeping: self.sweeps && full && !critical && !sprint && self.on_ground && self.walks(),
            smash,
        })
    }

    fn walks(&self) -> bool {
        let [dx, _, dz] = self.movement;
        let limit = self.movement_speed * SWEEP_SPEED;
        dx * dx + dz * dz < limit * limit
    }
}

pub(crate) fn tempered(charge: f32) -> f32 {
    0.2 + charge * charge * 0.8
}

fn smash_bonus(fall: f64, density: f32) -> f32 {
    let steep = if fall <= 3.0 {
        4.0 * fall
    } else if fall <= 8.0 {
        12.0 + 2.0 * (fall - 3.0)
    } else {
        22.0 + fall - 8.0
    };
    (steep + f64::from(density) * fall) as f32
}

impl Stroke {
    pub(crate) fn total(&self) -> f32 {
        self.base + self.bonus
    }

    pub(crate) fn shove(&self, knockback: f32) -> f32 {
        let sprint = if self.sprint { SPRINT_SHOVE } else { 0.0 };
        knockback / 2.0 + sprint
    }

    pub(crate) fn swept(&self, ratio: f64, enchants: &Enchants, target: i32) -> f32 {
        let damage = 1.0 + ratio as f32 * self.base;
        enchants.sharpen(damage, target) * self.charge
    }

    pub(crate) fn sound(&self) -> Option<&'static str> {
        if self.critical {
            Some("minecraft:entity.player.attack.crit")
        } else if self.sweeping {
            None
        } else if self.full {
            Some("minecraft:entity.player.attack.strong")
        } else {
            Some("minecraft:entity.player.attack.weak")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attack<'a>(enchants: &'a Enchants, damage: f32, ticks: i32, speed: f64) -> Attack<'a> {
        Attack {
            damage,
            charge: charge(ticks, 0.5, speed),
            kind: None,
            enchants,
            target: 0,
            sprinting: false,
            on_ground: true,
            hindered: false,
            fall: 0.0,
            movement: [0.0; 3],
            movement_speed: 0.1,
            sweeps: false,
            smashes: false,
        }
    }

    #[test]
    fn epee_pleine_puis_faible() {
        let bare = Enchants::default();
        let speed = 1.5999999046325684;
        let full = attack(&bare, 7.0, 13, speed).stroke().unwrap();
        assert_eq!((full.total(), full.full), (7.0, true));
        assert_eq!(full.sound(), Some("minecraft:entity.player.attack.strong"));
        let weak = attack(&bare, 7.0, 0, speed).stroke().unwrap();
        assert!(weak.total() < 1.5 && !weak.full);
        assert_eq!(weak.sound(), Some("minecraft:entity.player.attack.weak"));
        assert_eq!(attack(&bare, 0.0, 13, speed).stroke(), None);
    }

    #[test]
    fn critique_sprint_et_balayage() {
        let bare = Enchants::default();
        let falling = Attack {
            fall: 0.5,
            on_ground: false,
            sweeps: true,
            ..attack(&bare, 9.0, 22, 0.9000000953674316)
        };
        let stroke = falling.stroke().unwrap();
        assert!(stroke.critical && !stroke.sweeping);
        assert_eq!(stroke.total(), 13.5);
        let hindered = Attack {
            hindered: true,
            ..falling
        };
        assert!(!hindered.stroke().unwrap().critical);
        let still = Attack {
            sweeps: true,
            ..attack(&bare, 7.0, 13, 1.6)
        };
        assert!(still.stroke().unwrap().sweeping);
        let running = Attack {
            movement: [0.0, 0.0, 0.25],
            ..still
        };
        assert!(!running.stroke().unwrap().sweeping);
        let sprinting = Attack {
            movement: [0.0; 3],
            sprinting: true,
            ..running
        };
        let stroke = sprinting.stroke().unwrap();
        assert!(stroke.sprint && !stroke.sweeping);
        assert_eq!((stroke.shove(0.0), stroke.shove(2.0)), (0.5, 1.5));
    }

    #[test]
    fn masse_en_chute() {
        let bare = Enchants::default();
        let mace = |fall: f64| Attack {
            fall,
            on_ground: false,
            smashes: true,
            ..attack(&bare, 6.0, 33, 0.5999999046325684)
        };
        let stroke = mace(2.0).stroke().unwrap();
        assert_eq!((stroke.total(), stroke.kind), (21.0, MACE_SMASH));
        assert_eq!(mace(5.0).stroke().unwrap().total(), 33.0);
        assert_eq!(mace(10.0).stroke().unwrap().total(), 45.0);
        let low = mace(1.5).stroke().unwrap();
        assert_eq!(
            (low.total(), low.kind, low.smash),
            (9.0, PLAYER_ATTACK, None)
        );
    }
}
