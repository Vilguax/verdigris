use std::hash::{DefaultHasher, Hash, Hasher};

use verdigris_protocol::nbtfile::{Compound, Tag, TagList, decode_nbt, encode_nbt};

use super::coat::{Attire, Coat, SKINS};
use super::creature::{Creature, Credit};
use super::health::{MOST_CREDIT, MOST_FLINCH};
use super::random::Random;
use super::saddle::Saddle;
use super::species::species_of_name;
use crate::vitals::{DROWNING_AIR, MAX_AIR, VANISH_TICKS};

pub(crate) const FARTHEST: f64 = 3.0e7;
const FASTEST: f64 = 10.0;
const REACH: &str = "minecraft:follow_range";
const REACH_BASE: f64 = 16.0;
const REACH_BONUS: &str = "minecraft:random_spawn_bonus";
const SHARE_OF_BASE: &str = "add_multiplied_base";
const AGE_STEP: i32 = 1200;
const LAYING: &str = "EggLayTime";
const FLINCH: &str = "HurtTime";
const HURT_BY: &str = "last_hurt_by_player";
const HURT_BY_TIME: &str = "last_hurt_by_player_memory_time";

pub(crate) struct Record {
    pub(crate) creature: Creature,
    pub(crate) uuid: Option<u128>,
    pub(crate) rest: Compound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Stamp {
    steady: u64,
    whole: u64,
}

impl Stamp {
    pub(crate) fn of(creature: &Creature) -> Self {
        let mut hasher = DefaultHasher::new();
        let coat = creature.marks.coat;
        creature.pos.map(f64::to_bits).hash(&mut hasher);
        creature.health.to_bits().hash(&mut hasher);
        creature.age.div_euclid(AGE_STEP).hash(&mut hasher);
        (creature.love > 0, creature.burning > 0).hash(&mut hasher);
        let care = &creature.care;
        (care.debt, care.locked, care.kept).hash(&mut hasher);
        (coat.skin, coat.tone, coat.wool, coat.shorn).hash(&mut hasher);
        creature.saddle.is_some().hash(&mut hasher);
        let steady = hasher.finish();
        [creature.yaw, creature.pitch]
            .map(f32::to_bits)
            .hash(&mut hasher);
        (creature.age, creature.love, creature.egg, creature.dying).hash(&mut hasher);
        (creature.burning, creature.air, creature.flinch).hash(&mut hasher);
        creature.credit.hash(&mut hasher);
        creature.fall.to_bits().hash(&mut hasher);
        creature.velocity.map(f64::to_bits).hash(&mut hasher);
        Stamp {
            steady,
            whole: hasher.finish(),
        }
    }

    pub(crate) fn matches(&self, other: &Stamp, whole: bool) -> bool {
        self.steady == other.steady && (!whole || self.whole == other.whole)
    }
}

fn split(uuid: u128) -> Vec<i32> {
    (0..4)
        .rev()
        .map(|part| (uuid >> (32 * part)) as i32)
        .collect()
}

fn joined(parts: &[i32]) -> Option<u128> {
    (parts.len() == 4).then(|| {
        parts
            .iter()
            .fold(0, |uuid, part| uuid << 32 | u128::from(*part as u32))
    })
}

fn attributes(reach: f64) -> Tag {
    let mut bonus = Compound::new();
    bonus.set("id", Tag::text(REACH_BONUS));
    bonus.set("amount", Tag::Double(reach));
    bonus.set("operation", Tag::text(SHARE_OF_BASE));
    let mut attribute = Compound::new();
    attribute.set("id", Tag::text(REACH));
    attribute.set("base", Tag::Double(REACH_BASE));
    attribute.set("modifiers", Tag::List(TagList::compounds(vec![bonus])));
    Tag::List(TagList::compounds(vec![attribute]))
}

fn named<'a>(list: &'a Tag, id: &str) -> Option<&'a Compound> {
    list.as_list()?
        .iter()
        .filter_map(Tag::as_compound)
        .find(|entry| entry.get("id").and_then(Tag::as_text).as_deref() == Some(id))
}

fn reach_of(attributes: &Tag) -> Option<f64> {
    let bonus = named(named(attributes, REACH)?.get("modifiers")?, REACH_BONUS)?;
    bonus
        .get("amount")?
        .as_f64()
        .filter(|bonus| bonus.is_finite())
}

fn dress(root: &mut Compound, attire: &Attire, coat: &Coat) {
    match attire {
        Attire::Skinned { tones, .. } => {
            for (key, names, rank) in [
                ("variant", &SKINS[..], coat.skin),
                ("sound_variant", tones, coat.tone),
            ] {
                if let Some(name) = names.get(usize::from(rank)) {
                    root.set(key, Tag::text(&format!("minecraft:{name}")));
                }
            }
        }
        Attire::Woolly => {
            root.set("Color", Tag::Byte(coat.wool as i8));
            root.set("Sheared", Tag::Byte(i8::from(coat.shorn)));
        }
    }
}

fn undress(root: &mut Compound, attire: &Attire) -> Coat {
    let mut coat = attire.plain();
    match attire {
        Attire::Skinned { tones, .. } => {
            for (key, names, rank) in [
                ("variant", &SKINS[..], &mut coat.skin),
                ("sound_variant", tones, &mut coat.tone),
            ] {
                let name = root.remove(key).and_then(|tag| tag.as_text());
                let known = name.as_deref().and_then(|name| {
                    let name = name.strip_prefix("minecraft:").unwrap_or(name);
                    names.iter().position(|known| *known == name)
                });
                *rank = known.map_or(*rank, |known| known as u8);
            }
        }
        Attire::Woolly => {
            coat.wool = whole(root, "Color").map_or(coat.wool, |color| (color & 15) as u8);
            coat.shorn = flag(root, "Sheared");
        }
    }
    coat
}

fn whole(root: &mut Compound, key: &str) -> Option<i32> {
    root.remove(key)?.as_i32()
}

fn flag(root: &mut Compound, key: &str) -> bool {
    whole(root, key).is_some_and(|value| value != 0)
}

fn numbers<const N: usize>(root: &mut Compound, key: &str) -> Option<[f64; N]> {
    let list = root.remove(key)?;
    let numbers: Vec<f64> = list.as_list()?.iter().filter_map(Tag::as_f64).collect();
    let numbers = <[f64; N]>::try_from(numbers).ok()?;
    numbers
        .iter()
        .all(|side| side.is_finite())
        .then_some(numbers)
}

fn identity(root: &mut Compound, key: &str) -> Option<u128> {
    match root.remove(key)? {
        Tag::IntArray(parts) => joined(&parts),
        _ => None,
    }
}

fn credit(root: &mut Compound) -> Option<Credit> {
    let left = whole(root, HURT_BY_TIME)?.min(MOST_CREDIT);
    let player = identity(root, HURT_BY)?;
    (left > 0).then_some(Credit { player, left })
}

pub(crate) fn write(creature: &Creature, uuid: Option<u128>, rest: &Compound) -> Option<Vec<u8>> {
    let short = |value: i32| Tag::Short(value.clamp(0, i32::from(i16::MAX)) as i16);
    let mut root = Compound::new();
    root.set("id", Tag::text(creature.species.name));
    if let Some(uuid) = uuid {
        root.set("UUID", Tag::IntArray(split(uuid)));
    }
    root.set("Pos", Tag::List(TagList::doubles(&creature.pos)));
    root.set("Motion", Tag::List(TagList::doubles(&creature.velocity)));
    let turned = [creature.yaw, creature.pitch];
    root.set("Rotation", Tag::List(TagList::floats(&turned)));
    root.set("OnGround", Tag::Byte(i8::from(creature.on_ground)));
    root.set("fall_distance", Tag::Double(creature.fall));
    root.set("Fire", short(creature.burning));
    root.set("Air", Tag::Short(creature.air as i16));
    root.set("Health", Tag::Float(creature.health));
    root.set(FLINCH, short(creature.flinch));
    root.set("DeathTime", short(creature.dying));
    if let Some(Credit { player, left }) = creature.credit {
        root.set(HURT_BY, Tag::IntArray(split(player)));
        root.set(HURT_BY_TIME, Tag::Int(left));
    }
    if let Some(saddle) = creature.saddle {
        saddle.write(&mut root, rest);
    }
    root.set("Age", Tag::Int(creature.age));
    root.set("InLove", Tag::Int(creature.love));
    root.set("ForcedAge", Tag::Int(creature.care.debt));
    root.set("AgeLocked", Tag::Byte(i8::from(creature.care.locked)));
    root.set(
        "PersistenceRequired",
        Tag::Byte(i8::from(creature.care.kept)),
    );
    let left = i8::from(creature.marks.left_handed);
    root.set("LeftHanded", Tag::Byte(left));
    if let Some(reach) = creature.marks.reach {
        root.set("attributes", attributes(reach));
    }
    if creature.species.habits.lays {
        root.set(LAYING, Tag::Int(creature.egg));
    }
    dress(&mut root, &creature.species.attire, &creature.marks.coat);
    root.fill_from(rest.clone());
    encode_nbt(&root).ok()
}

pub(crate) fn is_readable(bytes: &[u8]) -> bool {
    read(bytes, Random::seeded(0)).is_some()
}

pub(crate) fn read(bytes: &[u8], dice: Random) -> Option<Record> {
    let mut root = decode_nbt(bytes).ok()?;
    let species = species_of_name(&root.remove("id")?.as_text()?)?;
    let pos = numbers::<3>(&mut root, "Pos")?;
    if pos.iter().any(|side| side.abs() > FARTHEST) {
        return None;
    }
    let [yaw, pitch] = numbers::<2>(&mut root, "Rotation").unwrap_or_default();
    let mut creature = Creature::new(species, pos, yaw as f32 % 360.0, dice);
    creature.pitch = pitch.clamp(-90.0, 90.0) as f32;
    creature.velocity = numbers::<3>(&mut root, "Motion")
        .unwrap_or_default()
        .map(|speed| if speed.abs() > FASTEST { 0.0 } else { speed });
    creature.on_ground = flag(&mut root, "OnGround");
    let fall = root.remove("fall_distance").and_then(|tag| tag.as_f64());
    creature.fall = fall.filter(|fall| fall.is_finite()).unwrap_or_default();
    creature.burning = whole(&mut root, "Fire").unwrap_or_default().max(0);
    creature.air = whole(&mut root, "Air").map_or(MAX_AIR, |air| air.clamp(DROWNING_AIR, MAX_AIR));
    let health = root.remove("Health").and_then(|tag| tag.as_f64());
    creature.health = health
        .filter(|health| health.is_finite())
        .map_or(species.health, |health| {
            (health as f32).clamp(0.0, species.health)
        });
    creature.flinch = whole(&mut root, FLINCH).map_or(0, |ticks| ticks.clamp(0, MOST_FLINCH));
    creature.credit = credit(&mut root);
    creature.saddle = Saddle::read(&mut root);
    let dying = whole(&mut root, "DeathTime").unwrap_or_default();
    creature.dying = dying.clamp(0, VANISH_TICKS as i32);
    creature.age = whole(&mut root, "Age").unwrap_or_default();
    creature.love = whole(&mut root, "InLove").unwrap_or_default().max(0);
    creature.care.debt = whole(&mut root, "ForcedAge").unwrap_or_default();
    creature.care.locked = flag(&mut root, "AgeLocked");
    creature.care.kept = flag(&mut root, "PersistenceRequired");
    if species.habits.lays {
        creature.egg = whole(&mut root, LAYING).unwrap_or(creature.egg);
    }
    creature.marks.left_handed = flag(&mut root, "LeftHanded");
    creature.marks.reach = root.remove("attributes").as_ref().and_then(reach_of);
    creature.marks.coat = undress(&mut root, &species.attire);
    let uuid = identity(&mut root, "UUID");
    Some(Record {
        creature,
        uuid,
        rest: root,
    })
}

#[cfg(test)]
mod tests {
    use super::super::species::{CHICKEN, COW, PIG, SHEEP, Species};
    use super::*;

    const UUID: Option<u128> = Some(0x5929_478f_856f_4c0f_99c7_9036_1e5c_be10);

    fn lived(species: &'static Species) -> Creature {
        let pos = [-3.25, 64.5, 1_000.062_5];
        let mut creature = Creature::new(species, pos, -47.5, Random::seeded(1));
        creature.pitch = 12.0;
        creature.velocity = [0.1, -0.078_4, 0.0];
        creature.on_ground = true;
        creature.fall = 1.5;
        creature.burning = 37;
        creature.air = 120;
        creature.health = 3.5;
        creature.dying = 4;
        creature.flinch = 7;
        creature.credit = Some(Credit {
            player: 0x1234_5678_9abc_def0_0fed_cba9_8765_4321,
            left: 62,
        });
        creature.saddle = (species.name == PIG.name).then_some(Saddle { chance: 2.0 });
        creature.age = -12_345;
        creature.care.debt = 2_400;
        creature.care.locked = true;
        creature.care.kept = true;
        creature.love = 90;
        creature.egg = if species.habits.lays { 8127 } else { 0 };
        creature.marks.left_handed = true;
        creature.marks.reach = Some(-0.040_946_592_128_067_28);
        let coat = &mut creature.marks.coat;
        match species.attire {
            Attire::Skinned { .. } => (coat.skin, coat.tone) = (2, 1),
            Attire::Woolly => (coat.wool, coat.shorn) = (12, true),
        }
        creature
    }

    fn restored(bytes: &[u8]) -> Record {
        read(bytes, Random::seeded(9)).unwrap()
    }

    #[test]
    fn une_creature_revient_telle_quelle() {
        for species in [&COW, &PIG, &SHEEP, &CHICKEN] {
            let before = lived(species);
            let bytes = write(&before, UUID, &Compound::new()).unwrap();
            let Record {
                creature: after,
                uuid,
                rest,
            } = restored(&bytes);
            assert_eq!(uuid, UUID);
            assert!(rest.is_empty(), "{rest:?}");
            assert_eq!(after.species.name, species.name);
            assert_eq!(after.pos, before.pos);
            assert_eq!(Stamp::of(&after), Stamp::of(&before));
            assert_eq!(after.on_ground, before.on_ground);
            assert_eq!(after.marks.left_handed, before.marks.left_handed);
            assert_eq!(after.marks.reach, before.marks.reach);
            assert_eq!(after.marks.coat, before.marks.coat);
            assert_eq!(after.saddle, before.saddle);
            assert_eq!(after.care, before.care);
            assert_eq!((after.flinch, after.credit), (before.flinch, before.credit));
        }
    }

    #[test]
    fn un_champ_inconnu_traverse_la_sauvegarde() {
        let mut rest = Compound::new();
        rest.set("IsChickenJockey", Tag::Byte(1));
        rest.set("Age", Tag::Int(1));
        let bytes = write(&lived(&CHICKEN), UUID, &rest).unwrap();
        let record = restored(&bytes);
        assert_eq!(record.creature.age, -12_345);
        rest.remove("Age");
        assert_eq!(record.rest, rest);
    }

    #[test]
    fn les_noms_sont_ceux_de_vanilla() {
        let bytes = write(&lived(&PIG), UUID, &Compound::new()).unwrap();
        let root = decode_nbt(&bytes).unwrap();
        assert_eq!(root.get("variant"), Some(&Tag::text("minecraft:warm")));
        let tone = Tag::text("minecraft:classic");
        assert_eq!(root.get("sound_variant"), Some(&tone));
        let ints = [0x5929_478f_u32, 0x856f_4c0f, 0x99c7_9036, 0x1e5c_be10];
        let ints = ints.map(|part| part as i32).to_vec();
        assert_eq!(root.get("UUID"), Some(&Tag::IntArray(ints)));
        assert_eq!(root.get("ForcedAge"), Some(&Tag::Int(2_400)));
        assert_eq!(root.get("AgeLocked"), Some(&Tag::Byte(1)));
        assert_eq!(root.get("PersistenceRequired"), Some(&Tag::Byte(1)));
        assert_eq!(root.get("HurtTime"), Some(&Tag::Short(7)));
        let left = root.get("last_hurt_by_player_memory_time");
        assert_eq!(left, Some(&Tag::Int(62)));
        let player = [0x1234_5678_u32, 0x9abc_def0, 0x0fed_cba9, 0x8765_4321];
        let player = Tag::IntArray(player.map(|part| part as i32).to_vec());
        assert_eq!(root.get("last_hurt_by_player"), Some(&player));
    }

    #[test]
    fn la_selle_cohabite_avec_le_reste_de_l_equipement() {
        let inside = |tag: Option<&Tag>, key: &str| {
            let slots = tag.unwrap().as_compound().unwrap();
            slots.get(key).cloned()
        };
        let mut others = Compound::new();
        others.set("body", Tag::Int(1));
        let mut rest = Compound::new();
        rest.set("equipment", Tag::Compound(others));
        let mut pig = lived(&PIG);
        let bytes = write(&pig, UUID, &rest).unwrap();
        let root = decode_nbt(&bytes).unwrap();
        let worn = inside(root.get("equipment"), "saddle").unwrap();
        assert_eq!(
            inside(Some(&worn), "id"),
            Some(Tag::text("minecraft:saddle"))
        );
        assert_eq!(inside(root.get("equipment"), "body"), Some(Tag::Int(1)));
        let chance = inside(root.get("drop_chances"), "saddle");
        assert_eq!(chance, Some(Tag::Float(2.0)));
        let record = restored(&bytes);
        assert_eq!((record.creature.saddle, &record.rest), (pig.saddle, &rest));
        pig.saddle = Some(Saddle { chance: 0.085 });
        let bytes = write(&pig, UUID, &rest).unwrap();
        assert_eq!(decode_nbt(&bytes).unwrap().get("drop_chances"), None);
        assert_eq!(restored(&bytes).creature.saddle, pig.saddle);
    }

    #[test]
    fn un_credit_incomplet_ou_epuise_est_oublie() {
        let bytes = write(&lived(&COW), UUID, &Compound::new()).unwrap();
        for (key, tag) in [
            ("last_hurt_by_player", Tag::Int(1)),
            ("last_hurt_by_player_memory_time", Tag::Int(0)),
        ] {
            let mut root = decode_nbt(&bytes).unwrap();
            root.set(key, tag);
            let record = restored(&encode_nbt(&root).unwrap());
            assert_eq!(record.creature.credit, None);
            assert!(record.rest.is_empty());
        }
    }

    #[test]
    fn un_enregistrement_faux_est_refuse_ou_ramene_dans_les_bornes() {
        let changed = |key: &str, tag: Tag| {
            let bytes = write(&lived(&COW), UUID, &Compound::new()).unwrap();
            let mut root = decode_nbt(&bytes).unwrap();
            root.set(key, tag);
            read(&encode_nbt(&root).unwrap(), Random::seeded(0))
        };
        let doubles = |values: &[f64]| Tag::List(TagList::doubles(values));
        for (key, tag) in [
            ("id", Tag::text("minecraft:zombie")),
            ("id", Tag::Int(3)),
            ("Pos", doubles(&[0.0, f64::NAN, 0.0])),
            ("Pos", doubles(&[0.0, 64.0])),
            ("Pos", doubles(&[4.0e7, 64.0, 0.0])),
            ("Pos", Tag::Int(0)),
        ] {
            assert!(changed(key, tag.clone()).is_none(), "{key} {tag:?}");
        }
        assert!(read(&[1, 2, 3], Random::seeded(0)).is_none());
        let healthy = changed("Health", Tag::Float(f32::NAN)).unwrap();
        assert_eq!(healthy.creature.health, COW.health);
        let strong = changed("Health", Tag::Float(9000.0)).unwrap();
        assert_eq!(strong.creature.health, COW.health);
        let fast = changed("Motion", doubles(&[50.0, 0.2, f64::MIN])).unwrap();
        assert_eq!(fast.creature.velocity, [0.0, 0.2, 0.0]);
        let odd = changed("variant", Tag::text("minecraft:purple")).unwrap();
        assert_eq!(odd.creature.marks.coat.skin, 1);
        let nobody = changed("UUID", Tag::IntArray(vec![1, 2])).unwrap();
        assert_eq!(nobody.uuid, None);
    }

    #[test]
    fn l_empreinte_reguliere_ignore_les_compteurs() {
        let before = lived(&COW);
        let mut after = before.clone();
        after.age += 1;
        after.air -= 1;
        after.yaw += 3.0;
        let [old, new] = [&before, &after].map(Stamp::of);
        assert!(old.matches(&new, false));
        assert!(!old.matches(&new, true));
        after.pos[0] += 1.0e-9;
        assert!(!old.matches(&Stamp::of(&after), false));
    }
}
