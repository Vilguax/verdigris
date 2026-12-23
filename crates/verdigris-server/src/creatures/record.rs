use std::hash::{DefaultHasher, Hash, Hasher};

use verdigris_protocol::combat_tables::Operation;
use verdigris_protocol::nbtfile::{Compound, Tag, TagList, decode_nbt, encode_nbt};

use super::coat::{Attire, Coat, SKINS};
use super::creature::{Creature, Credit};
use super::fiend::{Fiend, STEADY};
use super::fuse::Fuse;
use super::health::{MOST_CREDIT, MOST_FLINCH};
use super::passengers::disembark;
use super::random::Random;
use super::species::{Nature, species_of_name};
use crate::attributes::{Attribute, Modifier};
use crate::vitals::{DROWNING_AIR, MAX_AIR, VANISH_TICKS};

pub(crate) const FARTHEST: f64 = 3.0e7;
pub(crate) const FASTEST: f64 = 10.0;
const ATTRIBUTES: &str = "attributes";
const FROST: &str = "TicksFrozen";
const MODIFIERS: &str = "modifiers";
const AGE_STEP: i32 = 1200;
const LAYING: &str = "EggLayTime";
const RIDDEN: &str = "IsChickenJockey";
const FLINCH: &str = "HurtTime";
const HURT_BY: &str = "last_hurt_by_player";
const HURT_BY_TIME: &str = "last_hurt_by_player_memory_time";

pub(crate) struct Record {
    pub(crate) creature: Creature,
    pub(crate) uuid: Option<u128>,
    pub(crate) rest: Compound,
    pub(crate) rider: Option<Box<Record>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Stamp {
    steady: u64,
    whole: u64,
}

impl Stamp {
    pub(crate) fn new(steady: u64, whole: u64) -> Self {
        Stamp { steady, whole }
    }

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
        creature.gear.revision().hash(&mut hasher);
        (creature.is_small(), creature.marks.loots).hash(&mut hasher);
        creature.saddle.steed.hash(&mut hasher);
        creature.fiend.breaks_doors.hash(&mut hasher);
        let fuse = &creature.fuse;
        (fuse.length, fuse.radius, fuse.charged, fuse.lit).hash(&mut hasher);
        let steady = hasher.finish();
        [creature.yaw, creature.pitch]
            .map(f32::to_bits)
            .hash(&mut hasher);
        (creature.age, creature.love, creature.egg, creature.dying).hash(&mut hasher);
        (creature.burning, creature.air, creature.flinch).hash(&mut hasher);
        creature.credit.hash(&mut hasher);
        creature.fiend.hash(&mut hasher);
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

pub(crate) fn split(uuid: u128) -> Vec<i32> {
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

pub(crate) fn compounds<'a>(root: &'a Compound, key: &str) -> impl Iterator<Item = &'a Compound> {
    let list = root.get(key).and_then(Tag::as_list);
    let entries = list.into_iter().flat_map(|list| list.iter());
    entries.filter_map(Tag::as_compound)
}

fn write_modifier(modifier: &Modifier) -> Compound {
    let mut entry = Compound::new();
    entry.set("id", Tag::text(&modifier.id));
    entry.set("amount", Tag::Double(modifier.amount));
    entry.set("operation", Tag::text(modifier.operation.name()));
    entry
}

fn read_modifier(attribute: Attribute, entry: &Compound) -> Option<Modifier> {
    let amount = entry.get("amount")?.as_f64()?;
    let modifier = Modifier {
        attribute,
        id: entry.get("id")?.as_text()?,
        amount,
        operation: Operation::from_name(&entry.get("operation")?.as_text()?)?,
    };
    amount.is_finite().then_some(modifier)
}

fn write_attributes(root: &mut Compound, creature: &Creature, rest: &Compound) {
    let mut entries = Vec::new();
    for attribute in Attribute::all() {
        let base = creature.attributes.base(attribute);
        let given = creature.attributes.lasting();
        let given = given.filter(|given| given.attribute == attribute);
        let modifiers: Vec<Compound> = given.map(write_modifier).collect();
        if modifiers.is_empty() && base == creature.species.base(attribute) {
            continue;
        }
        let mut entry = Compound::new();
        entry.set("id", Tag::text(&attribute.full_name()));
        entry.set("base", Tag::Double(base));
        if !modifiers.is_empty() {
            entry.set(MODIFIERS, Tag::List(TagList::compounds(modifiers)));
        }
        entries.push(entry);
    }
    entries.extend(compounds(rest, ATTRIBUTES).cloned());
    if !entries.is_empty() {
        root.set(ATTRIBUTES, Tag::List(TagList::compounds(entries)));
    }
}

fn read_attributes(root: &mut Compound, creature: &mut Creature) {
    let mut others = Vec::new();
    for entry in compounds(root, ATTRIBUTES) {
        let name = entry.get("id").and_then(Tag::as_text);
        let Some(attribute) = name.as_deref().and_then(Attribute::of_name) else {
            others.push(entry.clone());
            continue;
        };
        let base = entry.get("base").and_then(Tag::as_f64);
        if let Some(base) = base.filter(|base| base.is_finite()) {
            creature.attributes.set_base(attribute, base);
        }
        for modifier in compounds(entry, MODIFIERS) {
            if let Some(modifier) = read_modifier(attribute, modifier) {
                creature.attributes.bestow(modifier);
            }
        }
    }
    root.remove(ATTRIBUTES);
    if !others.is_empty() {
        root.set(ATTRIBUTES, Tag::List(TagList::compounds(others)));
    }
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
        Attire::Bare => {}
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
        Attire::Bare => {}
    }
    coat
}

pub(crate) fn whole(root: &mut Compound, key: &str) -> Option<i32> {
    root.remove(key)?.as_i32()
}

pub(crate) fn flag(root: &mut Compound, key: &str) -> bool {
    whole(root, key).is_some_and(|value| value != 0)
}

pub(crate) fn numbers<const N: usize>(root: &mut Compound, key: &str) -> Option<[f64; N]> {
    let list = root.remove(key)?;
    let numbers: Vec<f64> = list.as_list()?.iter().filter_map(Tag::as_f64).collect();
    let numbers = <[f64; N]>::try_from(numbers).ok()?;
    numbers
        .iter()
        .all(|side| side.is_finite())
        .then_some(numbers)
}

pub(crate) fn identity(root: &mut Compound, key: &str) -> Option<u128> {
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
    encode_nbt(&inscribe(creature, uuid, rest)).ok()
}

pub(crate) fn inscribe(creature: &Creature, uuid: Option<u128>, rest: &Compound) -> Compound {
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
    if creature.frost > 0 {
        root.set(FROST, Tag::Int(creature.frost));
    }
    root.set("Health", Tag::Float(creature.health));
    root.set(FLINCH, short(creature.flinch));
    root.set("DeathTime", short(creature.dying));
    if let Some(Credit { player, left }) = creature.credit {
        root.set(HURT_BY, Tag::IntArray(split(player)));
        root.set(HURT_BY_TIME, Tag::Int(left));
    }
    creature.gear.write(&mut root, rest);
    let truth = |value: bool| Tag::Byte(i8::from(value));
    if creature.species.nature == Nature::Animal {
        root.set("Age", Tag::Int(creature.age));
        root.set("InLove", Tag::Int(creature.love));
        root.set("ForcedAge", Tag::Int(creature.care.debt));
        root.set("AgeLocked", truth(creature.care.locked));
    }
    if creature.species.habits.turns {
        let fiend = &creature.fiend;
        root.set("IsBaby", truth(creature.is_small()));
        root.set("CanBreakDoors", truth(fiend.breaks_doors));
        root.set("InWaterTime", Tag::Int(fiend.wet));
        root.set("DrownedConversionTime", Tag::Int(fiend.turning));
    }
    if creature.species.habits.swells {
        let fuse = &creature.fuse;
        root.set("Fuse", Tag::Short(fuse.length as i16));
        root.set("ExplosionRadius", Tag::Byte(fuse.radius as i8));
        root.set("powered", truth(fuse.charged));
        root.set("ignited", truth(fuse.lit));
    }
    if creature.species.habits.freezes {
        let fiend = &creature.fiend;
        let frozen = if creature.powdered { fiend.wet } else { STEADY };
        root.set("FreezingTime", Tag::Int(frozen));
        root.set("StrayConversionTime", Tag::Int(fiend.turning));
    }
    root.set("PersistenceRequired", truth(creature.care.kept));
    root.set("LeftHanded", truth(creature.marks.left_handed));
    root.set("CanPickUpLoot", truth(creature.marks.loots));
    write_attributes(&mut root, creature, rest);
    if creature.species.habits.lays {
        root.set(LAYING, Tag::Int(creature.egg));
        root.set(RIDDEN, truth(!creature.lasting));
    }
    dress(&mut root, &creature.species.attire, &creature.marks.coat);
    root.fill_from(rest.clone());
    root
}

pub(crate) fn is_readable(bytes: &[u8]) -> bool {
    read(bytes, Random::seeded(0)).is_some()
}

pub(crate) fn read(bytes: &[u8], dice: Random) -> Option<Record> {
    recognize(decode_nbt(bytes).ok()?, dice)
}

pub(crate) fn recognize(mut root: Compound, dice: Random) -> Option<Record> {
    let rider = disembark(&mut root, &dice);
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
    creature.frost = whole(&mut root, FROST).unwrap_or_default().max(0);
    creature.air = whole(&mut root, "Air").map_or(MAX_AIR, |air| air.clamp(DROWNING_AIR, MAX_AIR));
    read_attributes(&mut root, &mut creature);
    let most = creature.most_health();
    let health = root.remove("Health").and_then(|tag| tag.as_f64());
    creature.health = health
        .filter(|health| health.is_finite())
        .map_or(most, |health| (health as f32).clamp(0.0, most));
    creature.flinch = whole(&mut root, FLINCH).map_or(0, |ticks| ticks.clamp(0, MOST_FLINCH));
    creature.credit = credit(&mut root);
    creature.read_gear(&mut root);
    let dying = whole(&mut root, "DeathTime").unwrap_or_default();
    creature.dying = dying.clamp(0, VANISH_TICKS as i32);
    if species.nature == Nature::Animal {
        creature.age = whole(&mut root, "Age").unwrap_or_default();
        creature.love = whole(&mut root, "InLove").unwrap_or_default().max(0);
        creature.care.debt = whole(&mut root, "ForcedAge").unwrap_or_default();
        creature.care.locked = flag(&mut root, "AgeLocked");
    }
    if species.habits.turns {
        let small = flag(&mut root, "IsBaby");
        creature.set_small(small);
        creature.fiend = Fiend {
            breaks_doors: flag(&mut root, "CanBreakDoors"),
            wet: whole(&mut root, "InWaterTime").unwrap_or_default(),
            turning: whole(&mut root, "DrownedConversionTime").unwrap_or(STEADY),
        };
    }
    if species.habits.swells {
        let usual = Fuse::default();
        let length = whole(&mut root, "Fuse").map(|ticks| i32::from(ticks as i16));
        let radius = whole(&mut root, "ExplosionRadius").map(|blocks| i32::from(blocks as i8));
        creature.fuse = Fuse {
            length: length.unwrap_or(usual.length),
            radius: radius.unwrap_or(usual.radius),
            charged: flag(&mut root, "powered"),
            lit: flag(&mut root, "ignited"),
            ..usual
        };
    }
    if species.habits.freezes {
        creature.fiend.wet = whole(&mut root, "FreezingTime").unwrap_or_default();
        creature.fiend.turning = whole(&mut root, "StrayConversionTime").unwrap_or(STEADY);
    }
    creature.care.kept = flag(&mut root, "PersistenceRequired");
    if species.habits.lays {
        creature.egg = whole(&mut root, LAYING).unwrap_or(creature.egg);
        creature.lasting = !flag(&mut root, RIDDEN);
    }
    creature.marks.left_handed = flag(&mut root, "LeftHanded");
    creature.marks.loots = flag(&mut root, "CanPickUpLoot");
    creature.marks.coat = undress(&mut root, &species.attire);
    let uuid = identity(&mut root, "UUID");
    Some(Record {
        creature,
        uuid,
        rest: root,
        rider,
    })
}

#[cfg(test)]
mod tests {
    use super::super::gear::{Piece, SADDLE_PLACE};
    use super::super::species::{
        CHICKEN, COW, CREEPER, PIG, SHEEP, SKELETON, SPIDER, Species, ZOMBIE,
    };
    use super::*;
    use crate::player::ItemSlot;
    use verdigris_protocol::item_id_of_name;

    const UUID: Option<u128> = Some(0x5929_478f_856f_4c0f_99c7_9036_1e5c_be10);

    fn item(name: &str) -> ItemSlot {
        ItemSlot::new(item_id_of_name(&format!("minecraft:{name}")).unwrap(), 1)
    }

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
        if species.name == PIG.name {
            creature.wear(SADDLE_PLACE, Some(Piece::given(item("saddle"))));
        }
        if species.nature == Nature::Animal {
            creature.age = -12_345;
            creature.care.debt = 2_400;
            creature.care.locked = true;
            creature.love = 90;
        } else if species.habits.freezes {
            (creature.fiend.wet, creature.fiend.turning) = (140, 217);
            creature.powdered = true;
            creature.wear(0, Some(Piece::usual(item("bow"))));
        } else if species.habits.turns {
            creature.set_small(true);
            creature.fiend = Fiend {
                breaks_doors: true,
                wet: 312,
                turning: 41,
            };
            creature.wear(3, Some(Piece::usual(item("leather_leggings"))));
        }
        if species.habits.swells {
            creature.fuse = Fuse {
                length: 12,
                radius: 5,
                charged: true,
                lit: true,
                ..Fuse::default()
            };
        }
        creature.care.kept = true;
        creature.egg = if species.habits.lays { 8127 } else { 0 };
        creature.lasting = species.nature == Nature::Animal && !species.habits.lays;
        creature.marks.left_handed = true;
        creature.marks.loots = true;
        creature.stretch(-0.040_946_592_128_067_28);
        let coat = &mut creature.marks.coat;
        match species.attire {
            Attire::Skinned { .. } => (coat.skin, coat.tone) = (2, 1),
            Attire::Woolly => (coat.wool, coat.shorn) = (12, true),
            Attire::Bare => {}
        }
        creature
    }

    fn restored(bytes: &[u8]) -> Record {
        read(bytes, Random::seeded(9)).unwrap()
    }

    #[test]
    fn une_creature_revient_telle_quelle() {
        for species in [
            &COW, &PIG, &SHEEP, &CHICKEN, &ZOMBIE, &SPIDER, &CREEPER, &SKELETON,
        ] {
            let before = lived(species);
            let bytes = write(&before, UUID, &Compound::new()).unwrap();
            let Record {
                creature: after,
                uuid,
                rest,
                rider,
            } = restored(&bytes);
            assert_eq!(uuid, UUID);
            assert!(rest.is_empty() && rider.is_none(), "{rest:?}");
            assert_eq!(after.species.name, species.name);
            assert_eq!(after.pos, before.pos);
            assert_eq!(Stamp::of(&after), Stamp::of(&before));
            assert_eq!(after.on_ground, before.on_ground);
            assert_eq!(after.marks, before.marks);
            assert_eq!(after.stretched(), before.stretched());
            assert_eq!(after.speed(), before.speed());
            assert_eq!(after.gear, before.gear);
            assert_eq!(after.fiend, before.fiend);
            assert_eq!(after.fuse, before.fuse);
            assert_eq!(after.care, before.care);
            assert_eq!(after.lasting, before.lasting);
            assert_eq!((after.flinch, after.credit), (before.flinch, before.credit));
        }
    }

    #[test]
    fn la_conversion_d_un_squelette_porte_ses_noms_et_ses_defauts() {
        let bytes = write(&lived(&SKELETON), UUID, &Compound::new()).unwrap();
        let mut root = decode_nbt(&bytes).unwrap();
        let taken = ["FreezingTime", "StrayConversionTime"].map(|key| root.remove(key));
        assert_eq!(taken, [140, 217].map(|ticks| Some(Tag::Int(ticks))));
        assert_eq!((root.get("InWaterTime"), root.get("IsBaby")), (None, None));
        let bare = restored(&encode_nbt(&root).unwrap()).creature.fiend;
        assert_eq!((bare.wet, bare.turning), (0, -1));
        let calm = Creature::new(&SKELETON, [0.5; 3], 0.0, Random::seeded(1));
        let bytes = write(&calm, UUID, &Compound::new()).unwrap();
        let root = decode_nbt(&bytes).unwrap();
        for key in ["FreezingTime", "StrayConversionTime"] {
            assert_eq!(root.get(key), Some(&Tag::Int(-1)), "{key}");
        }
    }

    #[test]
    fn le_gel_n_est_ecrit_que_s_il_existe() {
        let mut cow = lived(&COW);
        for (frost, told) in [(0, None), (97, Some(Tag::Int(97)))] {
            cow.frost = frost;
            let bytes = write(&cow, UUID, &Compound::new()).unwrap();
            assert_eq!(decode_nbt(&bytes).unwrap().remove("TicksFrozen"), told);
            assert_eq!(restored(&bytes).creature.frost, frost);
        }
    }

    #[test]
    fn un_champ_inconnu_traverse_la_sauvegarde() {
        let mut rest = Compound::new();
        rest.set("LoveCause", Tag::Int(1));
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
        assert_eq!(
            (record.creature.gear, &record.rest),
            (pig.gear.clone(), &rest)
        );
        pig.wear(SADDLE_PLACE, Some(Piece::usual(item("saddle"))));
        let bytes = write(&pig, UUID, &rest).unwrap();
        assert_eq!(decode_nbt(&bytes).unwrap().get("drop_chances"), None);
        assert_eq!(restored(&bytes).creature.gear, pig.gear);
    }

    #[test]
    fn les_attributs_reviennent_et_les_inconnus_restent() {
        let mut zombie = lived(&ZOMBIE);
        zombie.attributes.bestow(Modifier {
            attribute: Attribute::MaxHealth,
            id: "minecraft:leader_zombie_bonus".to_owned(),
            amount: 3.5,
            operation: Operation::AddMultipliedTotal,
        });
        zombie
            .attributes
            .set_base(Attribute::SpawnReinforcements, 0.05);
        zombie.health = 90.0;
        let mut strange = Compound::new();
        strange.set("id", Tag::text("minecraft:luck"));
        strange.set("base", Tag::Double(2.0));
        let mut rest = Compound::new();
        rest.set(ATTRIBUTES, Tag::List(TagList::compounds(vec![strange])));
        let bytes = write(&zombie, UUID, &rest).unwrap();
        let root = decode_nbt(&bytes).unwrap();
        let names: Vec<String> = compounds(&root, ATTRIBUTES)
            .map(|entry| entry.get("id").unwrap().as_text().unwrap())
            .collect();
        let known = ["follow_range", "max_health", "spawn_reinforcements", "luck"];
        assert_eq!(names, known.map(|name| format!("minecraft:{name}")));
        for (key, tag) in [
            ("IsBaby", Tag::Byte(1)),
            ("CanBreakDoors", Tag::Byte(1)),
            ("CanPickUpLoot", Tag::Byte(1)),
            ("InWaterTime", Tag::Int(312)),
            ("DrownedConversionTime", Tag::Int(41)),
        ] {
            assert_eq!(root.get(key), Some(&tag), "{key}");
        }
        assert_eq!((root.get("Age"), root.get("InLove")), (None, None));
        let Record {
            creature,
            rest: left,
            ..
        } = restored(&bytes);
        assert_eq!(left, rest);
        assert_eq!((creature.most_health(), creature.health), (90.0, 90.0));
        let bonus = creature.attributes.value(Attribute::SpawnReinforcements);
        assert_eq!(bonus, 0.05);
        assert_eq!(creature.speed(), 0.23_f32 as f64 * 1.5);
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
            ("id", Tag::text("minecraft:warden")),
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
        assert_eq!(healthy.creature.health, 10.0);
        let strong = changed("Health", Tag::Float(9000.0)).unwrap();
        assert_eq!(strong.creature.health, 10.0);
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

    #[test]
    fn toucher_a_la_meche_fait_reecrire_le_creeper() {
        let before = lived(&CREEPER);
        let known = |change: fn(&mut Fuse)| {
            let mut after = before.clone();
            change(&mut after.fuse);
            Stamp::of(&before).matches(&Stamp::of(&after), false)
        };
        assert!(known(|fuse| fuse.swelling = 9), "jamais sauvé");
        assert!(!known(|fuse| fuse.length += 1));
        assert!(!known(|fuse| fuse.radius += 1));
        assert!(!known(|fuse| fuse.charged = false));
        assert!(!known(|fuse| fuse.lit = false));
    }
}
