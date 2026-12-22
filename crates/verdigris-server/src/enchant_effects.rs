use verdigris_protocol::damage::{
    TAG_BYPASSES_INVULNERABILITY, TAG_IS_EXPLOSION, TAG_IS_FALL, TAG_IS_FIRE, TAG_IS_PROJECTILE,
    has_damage_tag,
};

use crate::enchants::{Enchant, Enchants};

const PROTECTION_CAP: f32 = 20.0;

fn linear(base: f32, step: f32, level: i32) -> f32 {
    base + step * (level - 1) as f32
}

fn shielding(enchant: Enchant, level: i32, damage_type: i32) -> f32 {
    let (tag, step) = match enchant {
        Enchant::Protection => return level as f32,
        Enchant::FireProtection => (TAG_IS_FIRE, 2.0),
        Enchant::BlastProtection => (TAG_IS_EXPLOSION, 2.0),
        Enchant::ProjectileProtection => (TAG_IS_PROJECTILE, 2.0),
        Enchant::FeatherFalling => (TAG_IS_FALL, 3.0),
        _ => return 0.0,
    };
    if has_damage_tag(damage_type, tag) {
        linear(step, step, level)
    } else {
        0.0
    }
}

impl Enchants {
    pub(crate) fn protection(&self, damage_type: i32) -> f32 {
        if has_damage_tag(damage_type, TAG_BYPASSES_INVULNERABILITY) {
            return 0.0;
        }
        self.iter()
            .map(|(enchant, level)| shielding(enchant, level, damage_type))
            .sum()
    }
}

pub(crate) fn capped(protection: f32) -> f32 {
    protection.clamp(0.0, PROTECTION_CAP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enchants::tests::enchanted;
    use verdigris_protocol::damage::{FALL, GENERIC_KILL, LAVA};
    use verdigris_protocol::item_id_of_name;

    fn of(name: &str, levels: &[(&str, i32)]) -> Enchants {
        let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        Enchants::of(Some(&enchanted(item, levels)))
    }

    #[test]
    fn protections_par_type() {
        let boots = of(
            "iron_boots",
            &[
                ("protection", 4),
                ("fire_protection", 2),
                ("feather_falling", 3),
            ],
        );
        assert_eq!(boots.protection(LAVA), 8.0);
        assert_eq!(boots.protection(FALL), 13.0);
        assert_eq!(boots.protection(GENERIC_KILL), 0.0);
        assert_eq!(capped(33.0), 20.0);
    }
}
