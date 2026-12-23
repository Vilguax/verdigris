use verdigris_protocol::ENTITY_TYPE_REGISTRY;
use verdigris_protocol::damage::{
    TAG_BYPASSES_INVULNERABILITY, TAG_IS_EXPLOSION, TAG_IS_FALL, TAG_IS_FIRE, TAG_IS_PROJECTILE,
    has_damage_tag,
};

use verdigris_protocol::item_tables::tag_ids;

use crate::dice::Dice;
use crate::enchants::{Enchant, Enchants};

const PROTECTION_CAP: f32 = 20.0;
const TICKS_PER_SECOND: f32 = 20.0;
const PUNCH: f64 = 0.6;

fn linear(base: f32, step: f32, level: i32) -> f32 {
    base + step * (level - 1) as f32
}

fn sharpness(enchant: Enchant, level: i32, target: i32) -> Option<f32> {
    let tag = match enchant {
        Enchant::Sharpness => return Some(linear(1.0, 0.5, level)),
        Enchant::Smite => "minecraft:sensitive_to_smite",
        Enchant::BaneOfArthropods => "minecraft:sensitive_to_bane_of_arthropods",
        Enchant::Impaling => "minecraft:sensitive_to_impaling",
        _ => return None,
    };
    tag_ids(ENTITY_TYPE_REGISTRY, tag)
        .is_some_and(|ids| ids.contains(&target))
        .then(|| linear(2.5, 2.5, level))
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
    pub(crate) fn sharpen(&self, damage: f32, target: i32) -> f32 {
        self.iter()
            .filter_map(|(enchant, level)| sharpness(enchant, level, target))
            .fold(damage, |total, extra| total + extra)
    }

    pub(crate) fn knockback(&self) -> f32 {
        self.level(Enchant::Knockback) as f32
    }

    pub(crate) fn density(&self) -> f32 {
        match self.level(Enchant::Density) {
            0 => 0.0,
            level => linear(0.5, 0.5, level),
        }
    }

    pub(crate) fn breach(&self) -> f32 {
        match self.level(Enchant::Breach) {
            0 => 0.0,
            level => linear(-0.15, -0.15, level),
        }
    }

    pub(crate) fn ignition_ticks(&self) -> i32 {
        match self.level(Enchant::FireAspect) {
            0 => 0,
            level => (linear(4.0, 4.0, level) * TICKS_PER_SECOND).floor() as i32,
        }
    }

    pub(crate) fn arrow_damage(&self, base: f32) -> f32 {
        match self.level(Enchant::Power) {
            0 => base,
            level => base + linear(1.0, 0.5, level),
        }
    }

    pub(crate) fn punch(&self) -> f64 {
        f64::from(self.level(Enchant::Punch)) * PUNCH
    }

    pub(crate) fn pricks(&self, dice: &mut dyn Dice) -> bool {
        match self.level(Enchant::Thorns) {
            0 => false,
            level => dice.float() < linear(0.15, 0.15, level),
        }
    }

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
    use crate::dice::tests::{Draw, Script};
    use crate::enchants::tests::enchanted;
    use verdigris_protocol::damage::{FALL, GENERIC_KILL, LAVA};
    use verdigris_protocol::{item_id_of_name, static_registry_id};

    fn of(name: &str, levels: &[(&str, i32)]) -> Enchants {
        let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        Enchants::of(Some(&enchanted(item, levels)))
    }

    fn entity(name: &str) -> i32 {
        static_registry_id(ENTITY_TYPE_REGISTRY, &format!("minecraft:{name}")).unwrap()
    }

    #[test]
    fn degats_selon_la_cible() {
        let blade = of("iron_sword", &[("sharpness", 5), ("smite", 2)]);
        assert_eq!(blade.sharpen(7.0, entity("player")), 10.0);
        assert_eq!(blade.sharpen(7.0, entity("zombie")), 15.0);
        let bane = of("iron_sword", &[("bane_of_arthropods", 1)]);
        assert_eq!(bane.sharpen(1.0, entity("spider")), 3.5);
        assert_eq!(bane.sharpen(1.0, entity("player")), 1.0);
    }

    #[test]
    fn effets_par_niveau() {
        let mace = of(
            "mace",
            &[
                ("density", 3),
                ("breach", 2),
                ("fire_aspect", 2),
                ("knockback", 2),
            ],
        );
        assert_eq!((mace.density(), mace.breach()), (1.5, -0.3));
        assert_eq!((mace.ignition_ticks(), mace.knockback()), (160, 2.0));
        let bare = Enchants::default();
        assert_eq!((bare.density(), bare.breach()), (0.0, 0.0));
        assert_eq!((bare.ignition_ticks(), bare.knockback()), (0, 0.0));
        let thorns = of("iron_chestplate", &[("thorns", 2)]);
        let mut dice = Script::of([Draw::Float(0.29), Draw::Float(0.31)]);
        assert!(thorns.pricks(&mut dice));
        assert!(!thorns.pricks(&mut dice));
        assert!(!bare.pricks(&mut dice));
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
