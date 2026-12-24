use std::cmp::Ordering;

use verdigris_protocol::combat_tables::{Blocking, WornSlot, combat_traits};
use verdigris_protocol::damage::{
    TAG_BYPASSES_ARMOR, TAG_BYPASSES_EFFECTS, TAG_BYPASSES_ENCHANTMENTS, TAG_BYPASSES_RESISTANCE,
    TAG_DAMAGES_HELMET, TAG_IS_FIRE, TAG_IS_PROJECTILE, has_damage_tag,
};

use crate::attributes::{Attribute, Attributes};
use crate::dice::Dice;
use crate::enchant_effects::capped;
use crate::enchants::Enchants;
use crate::fighter::piece_index;
use crate::knockback::{cosine, normalized, radians, sine};
use crate::player::ItemSlot;
use crate::vitals::DamageSource;
use crate::wear::{Worn, wear};

const ARMOR_SCALE: f32 = 25.0;
const ARMOR_CAP: f32 = 20.0;
const ARMOR_FLOOR: f32 = 0.2;
const RESISTANCE_STEP: i32 = 5;
const HELMET_SHARE: f32 = 0.75;
const WEAR_SHARE: f32 = 4.0;
const THORNS_SPREAD: f32 = 4.0;
const THORNS_WEAR: i32 = 2;
const TICKS_PER_SECOND: f32 = 20.0;
const LOWEST_CLANG: f32 = 0.8;
const CLANG_SPREAD: f32 = 0.4;

pub trait Guard {
    fn shrugs_off(&mut self, source: &DamageSource) -> bool;
    fn parry(&mut self, source: &DamageSource, amount: f32) -> f32;
    fn soften(&mut self, source: &DamageSource, amount: f32) -> f32;
    fn clang(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Effects {
    pub(crate) resistance: i32,
    pub(crate) fire_resistance: bool,
    pub(crate) blindness: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Threat {
    pub(crate) origin: Option<[f64; 3]>,
    pub(crate) breach: f32,
    pub(crate) disables_shield: f32,
}

pub(crate) struct Shield<'a> {
    pub(crate) item: &'a mut Option<ItemSlot>,
    pub(crate) place: WornSlot,
    pub(crate) ticks: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Clang {
    pub(crate) sound: Option<String>,
    pub(crate) pitch: f32,
}

impl Clang {
    fn of(sound: Option<String>, dice: &mut dyn Dice) -> Self {
        Clang {
            sound,
            pitch: LOWEST_CLANG + dice.float() * CLANG_SPREAD,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Report {
    pub(crate) stopped: bool,
    pub(crate) disabled: Option<(i32, Clang)>,
    pub(crate) clang: Option<Clang>,
    pub(crate) broken: Vec<WornSlot>,
    pub(crate) changed: Vec<WornSlot>,
}

pub(crate) struct Gear<'a> {
    pub(crate) pieces: &'a mut [Option<ItemSlot>; 4],
    pub(crate) attributes: &'a mut Attributes,
    pub(crate) effects: Effects,
    pub(crate) shield: Option<Shield<'a>>,
    pub(crate) threat: Threat,
    pub(crate) feet: [f64; 3],
    pub(crate) facing: f32,
    pub(crate) wears_out: bool,
    pub(crate) dice: &'a mut dyn Dice,
    pub(crate) blocked_with: Option<Blocking>,
    pub(crate) report: Report,
}

impl Gear<'_> {
    fn block(&mut self, source: &DamageSource, amount: f32) -> f32 {
        let Some(shield) = &mut self.shield else {
            return 0.0;
        };
        let held = shield.item.as_ref();
        let Some(blocking) =
            held.and_then(|item| combat_traits(item.item, &item.components).blocking)
        else {
            return 0.0;
        };
        if shield.ticks < blocking.delay_ticks() || blocking.is_bypassed_by(source.kind) {
            return 0.0;
        }
        let angle = facing_angle(self.threat.origin, self.feet, self.facing);
        let blocked = stopped(&blocking, angle, amount);
        if blocked <= 0.0 {
            return 0.0;
        }
        let place = shield.place;
        let worn = if self.wears_out {
            wear(shield.item, blocking.wear(blocked), self.dice)
        } else {
            Worn::Untouched
        };
        self.note(place, worn);
        if worn == Worn::Broken {
            return blocked;
        }
        if self.threat.disables_shield > 0.0 && !has_damage_tag(source.kind, TAG_IS_PROJECTILE) {
            let seconds = self.threat.disables_shield * blocking.cooldown_scale;
            let ticks = (seconds * TICKS_PER_SECOND).round() as i32;
            let clang = Clang::of(blocking.disabled_sound.clone(), self.dice);
            self.report.disabled = Some((ticks, clang));
        }
        self.blocked_with = Some(blocking);
        blocked
    }

    fn note(&mut self, place: WornSlot, worn: Worn) {
        if worn != Worn::Untouched && !self.report.changed.contains(&place) {
            self.report.changed.push(place);
        }
        if worn == Worn::Broken {
            self.report.broken.push(place);
            self.attributes.strip(place);
        }
    }

    fn wear_piece(&mut self, place: WornSlot, source: &DamageSource, amount: f32) {
        let Some(index) = piece_index(place) else {
            return;
        };
        let exposed = self.pieces[index].as_ref().is_some_and(|item| {
            let traits = combat_traits(item.item, &item.components);
            traits
                .equippable
                .as_ref()
                .is_some_and(|equippable| equippable.wears_on_hurt)
                && !traits.resists(source.kind)
        });
        if exposed {
            let points = (amount / WEAR_SHARE).max(1.0) as i32;
            let worn = wear(&mut self.pieces[index], points, self.dice);
            self.note(place, worn);
        }
    }

    pub(crate) fn prick(&mut self) -> Vec<f32> {
        let mut pains = Vec::new();
        for (place, index) in WornSlot::ARMOR.into_iter().zip([3, 2, 1, 0]) {
            if !Enchants::of(self.pieces[index].as_ref()).pricks(self.dice) {
                continue;
            }
            pains.push(1.0 + self.dice.float() * THORNS_SPREAD);
            if self.wears_out {
                let worn = wear(&mut self.pieces[index], THORNS_WEAR, self.dice);
                self.note(place, worn);
            }
        }
        pains
    }

    fn armor(&mut self, source: &DamageSource, amount: f32) -> f32 {
        if self.wears_out && amount > 0.0 {
            for place in WornSlot::ARMOR {
                self.wear_piece(place, source, amount);
            }
        }
        past_armor(self.attributes, self.threat.breach, amount)
    }

    fn enchantments(&self, kind: i32) -> f32 {
        self.pieces
            .iter()
            .map(|piece| Enchants::of(piece.as_ref()).protection(kind))
            .sum()
    }
}

pub(crate) fn past_armor(attributes: &Attributes, breach: f32, amount: f32) -> f32 {
    let armor = attributes.value(Attribute::Armor).floor() as f32;
    let toughness = attributes.value(Attribute::ArmorToughness) as f32;
    let give = 2.0 + toughness / 4.0;
    let held = clamp(armor - amount / give, armor * ARMOR_FLOOR, ARMOR_CAP);
    let mut share = held / ARMOR_SCALE;
    if breach != 0.0 {
        share = (share + breach).clamp(0.0, 1.0);
    }
    amount * (1.0 - share)
}

pub(crate) fn past_enchantments(protection: f32, amount: f32) -> f32 {
    if protection > 0.0 {
        amount * (1.0 - capped(protection) / ARMOR_SCALE)
    } else {
        amount
    }
}

fn clamp(value: f32, low: f32, high: f32) -> f32 {
    if value < low { low } else { value.min(high) }
}

fn facing_angle(origin: Option<[f64; 3]>, feet: [f64; 3], yaw: f32) -> f64 {
    let Some(origin) = origin else {
        return std::f64::consts::PI;
    };
    let toward = normalized([origin[0] - feet[0], 0.0, origin[2] - feet[2]]);
    (toward[0] * sine(-yaw) + toward[2] * cosine(-yaw)).acos()
}

fn stopped(blocking: &Blocking, angle: f64, amount: f32) -> f32 {
    let total: f32 = blocking
        .reductions
        .iter()
        .filter(|reduction| {
            let limit = f64::from(radians(reduction.angle));
            angle.partial_cmp(&limit) != Some(Ordering::Greater)
        })
        .map(|reduction| (reduction.base + reduction.factor * amount).clamp(0.0, amount))
        .sum();
    total.clamp(0.0, amount)
}

impl Guard for Gear<'_> {
    fn shrugs_off(&mut self, source: &DamageSource) -> bool {
        self.effects.fire_resistance && has_damage_tag(source.kind, TAG_IS_FIRE)
    }

    fn parry(&mut self, source: &DamageSource, amount: f32) -> f32 {
        let blocked = self.block(source, amount);
        let amount = amount - blocked;
        self.report.stopped = blocked > 0.0 && amount <= 0.0;
        if !has_damage_tag(source.kind, TAG_DAMAGES_HELMET) || self.pieces[0].is_none() {
            return amount;
        }
        if self.wears_out {
            self.wear_piece(WornSlot::Head, source, amount);
        }
        amount * HELMET_SHARE
    }

    fn soften(&mut self, source: &DamageSource, amount: f32) -> f32 {
        let kind = source.kind;
        let mut amount = amount;
        if !has_damage_tag(kind, TAG_BYPASSES_ARMOR) {
            amount = self.armor(source, amount);
        }
        if has_damage_tag(kind, TAG_BYPASSES_EFFECTS) {
            return amount;
        }
        if self.effects.resistance > 0 && !has_damage_tag(kind, TAG_BYPASSES_RESISTANCE) {
            let left = 25 - RESISTANCE_STEP * self.effects.resistance;
            amount = (amount * left as f32 / ARMOR_SCALE).max(0.0);
        }
        if amount <= 0.0 || has_damage_tag(kind, TAG_BYPASSES_ENCHANTMENTS) {
            return amount.max(0.0);
        }
        past_enchantments(self.enchantments(kind), amount)
    }

    fn clang(&mut self) {
        if let Some(blocking) = self.blocked_with.take() {
            self.report.clang = Some(Clang::of(blocking.block_sound, self.dice));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dice::tests::{Draw, Script};
    use crate::difficulty::Difficulty;
    use crate::enchants::tests::enchanted;
    use crate::rules::RuleSet;
    use crate::vitals::{Rules, Vitals};
    use verdigris_protocol::damage::{FALL, LAVA, damage_type_id};
    use verdigris_protocol::{GameMode, item_id_of_name};

    fn kind(name: &str) -> i32 {
        damage_type_id(&format!("minecraft:{name}")).unwrap()
    }

    type Piece = (WornSlot, &'static str, i32, &'static [(&'static str, i32)]);

    struct Wearer {
        vitals: Vitals,
        pieces: [Option<ItemSlot>; 4],
        attributes: Attributes,
        effects: Effects,
    }

    impl Wearer {
        fn dressed(pieces: &[Piece]) -> Self {
            let mut wearer = Wearer {
                vitals: Vitals::new(),
                pieces: [const { None }; 4],
                attributes: Attributes::new(),
                effects: Effects::default(),
            };
            wearer.vitals.finish_loading();
            for &(worn, name, damage, levels) in pieces {
                let id = item_id_of_name(&format!("minecraft:{name}")).unwrap();
                let mut item = enchanted(id, levels);
                item.components = item.components.with_damage(damage);
                wearer.attributes.equip(worn, Some(&item));
                wearer.pieces[piece_index(worn).unwrap()] = Some(item);
            }
            wearer
        }

        fn hurt(&mut self, kind: i32, amount: f32, draws: &[f32]) -> (f32, Report) {
            let mut dice = Script::of(draws.iter().map(|&draw| Draw::Float(draw)));
            let mut gear = Gear {
                pieces: &mut self.pieces,
                attributes: &mut self.attributes,
                effects: self.effects,
                shield: None,
                threat: Threat::default(),
                feet: [0.0; 3],
                facing: 0.0,
                blocked_with: None,
                wears_out: true,
                dice: &mut dice,
                report: Report::default(),
            };
            let rules = Rules {
                mode: GameMode::Survival,
                difficulty: Difficulty::Normal,
                set: RuleSet::default(),
            };
            let source = DamageSource::environment(kind);
            self.vitals.suffer(&source, amount, rules, &mut gear);
            let report = gear.report;
            assert!(dice.0.is_empty(), "tirages restants : {:?}", dice.0);
            (self.vitals.health(), report)
        }

        fn damages(&self) -> [Option<i32>; 4] {
            let damage = |piece: &Option<ItemSlot>| Some(piece.as_ref()?.components.damage());
            [0, 1, 2, 3].map(|index| damage(&self.pieces[index]))
        }
    }

    const DIAMOND: [Piece; 4] = [
        (WornSlot::Feet, "diamond_boots", 0, &[]),
        (WornSlot::Legs, "diamond_leggings", 0, &[]),
        (WornSlot::Chest, "diamond_chestplate", 0, &[]),
        (WornSlot::Head, "diamond_helmet", 0, &[]),
    ];

    #[test]
    fn armure_de_diamant() {
        let mut wearer = Wearer::dressed(&DIAMOND);
        let (health, report) = wearer.hurt(kind("cactus"), 8.0, &[]);
        assert_eq!(health, 20.0 - 8.0 * (1.0 - 18.0 / 25.0));
        assert_eq!(report.changed, WornSlot::ARMOR);
        assert_eq!(report.broken, []);
        assert_eq!(wearer.damages(), [Some(2); 4]);
    }

    #[test]
    fn chute_ignore_l_armure_mais_pas_les_protections() {
        let mut bare = Wearer::dressed(&DIAMOND);
        assert_eq!(bare.hurt(FALL, 8.0, &[]).0, 12.0);
        assert_eq!(bare.damages(), [Some(0); 4]);
        let boots = [(
            WornSlot::Feet,
            "diamond_boots",
            0,
            &[("feather_falling", 4), ("protection", 4)][..],
        )];
        let mut soft = Wearer::dressed(&boots);
        assert_eq!(
            soft.hurt(FALL, 10.0, &[]).0,
            20.0 - 10.0 * (1.0 - 16.0 / 25.0)
        );
    }

    #[test]
    fn piece_cassee_ne_protege_pas() {
        let worn = [(
            WornSlot::Chest,
            "golden_chestplate",
            111,
            &[("protection", 4)][..],
        )];
        let mut wearer = Wearer::dressed(&worn);
        let (health, report) = wearer.hurt(kind("cactus"), 4.0, &[]);
        assert_eq!(health, 16.0);
        assert_eq!(report.broken, [WornSlot::Chest]);
        assert_eq!(wearer.pieces[1], None);
        assert_eq!(wearer.attributes.value(Attribute::Armor), 0.0);
    }

    #[test]
    fn solidite_tiree_par_point_et_par_piece() {
        let worn = [
            (WornSlot::Feet, "iron_boots", 0, &[("unbreaking", 1)][..]),
            (WornSlot::Head, "iron_helmet", 0, &[("unbreaking", 3)][..]),
        ];
        let mut wearer = Wearer::dressed(&worn);
        wearer.hurt(kind("cactus"), 8.0, &[0.1, 0.2, 0.29, 0.31]);
        assert_eq!(wearer.damages(), [Some(1), None, None, Some(1)]);
    }

    #[test]
    fn netherite_intacte_dans_la_lave() {
        let worn = [
            (WornSlot::Feet, "netherite_boots", 0, &[][..]),
            (WornSlot::Head, "iron_helmet", 0, &[][..]),
        ];
        let mut wearer = Wearer::dressed(&worn);
        wearer.hurt(LAVA, 4.0, &[]);
        assert_eq!(wearer.damages(), [Some(1), None, None, Some(0)]);
    }

    #[test]
    fn effets_branches_par_la_suite() {
        let mut immune = Wearer::dressed(&[]);
        immune.effects.fire_resistance = true;
        assert_eq!(immune.hurt(LAVA, 4.0, &[]).0, 20.0);
        assert_eq!(immune.hurt(kind("cactus"), 4.0, &[]).0, 16.0);
        let mut tough = Wearer::dressed(&[]);
        tough.effects.resistance = 2;
        assert_eq!(tough.hurt(kind("cactus"), 10.0, &[]).0, 14.0);
        tough.effects.resistance = 5;
        let mut solid = Wearer::dressed(&[]);
        solid.effects.resistance = 5;
        assert_eq!(solid.hurt(kind("cactus"), 10.0, &[]).0, 20.0);
    }

    #[test]
    fn enclume_sur_un_casque() {
        let mut wearer = Wearer::dressed(&[(WornSlot::Head, "leather_helmet", 0, &[][..])]);
        let (health, _) = wearer.hurt(kind("falling_anvil"), 8.0, &[]);
        let held = (1.0 - 6.0 / 2.0f32).max(0.2) / 25.0;
        assert_eq!(health, 20.0 - 6.0 * (1.0 - held));
        assert_eq!(wearer.damages()[0], Some(3));
    }
}
