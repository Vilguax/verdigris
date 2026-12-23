use std::hash::{DefaultHasher, Hash, Hasher};

use verdigris_protocol::nbtfile::{Compound, Tag, TagList, decode_nbt, encode_nbt};
use verdigris_protocol::{
    block_of_state, default_state_of_name, property_of, state_to_block, state_with,
};

use super::Link;
use super::flight::{ARROW_HIT, Arrow, BASE_DAMAGE, BOLT_HIT, Pickup, QUIVER};
use super::shot::{ARROW, SPECTRAL_ARROW, ammo_of, kind_of};
use crate::creatures::Random;
use crate::creatures::record::{FARTHEST, FASTEST, Stamp, flag, identity, numbers, split, whole};
use crate::enchants::Enchants;
use crate::item_slot::{slot_of, stack_of};
use crate::player::ItemSlot;
use crate::playerdata::{read_stack, write_stack};

const BLOCK: &str = "inBlockState";
const DAMAGE: &str = "damage";
const PIERCING: &str = "PierceLevel";
const FREED: &str = "LeftOwner";
const FLOWN: &str = "HasBeenShot";
const SOUND: &str = "SoundEvent";
const GLOW: &str = "Duration";
const GLOW_TICKS: i32 = 200;
const PICKUPS: [Pickup; 3] = [Pickup::Never, Pickup::Anyone, Pickup::Creative];

pub(crate) struct Record {
    pub(super) arrow: Arrow,
    pub(super) uuid: Option<u128>,
    pub(super) owner: Option<u128>,
    pub(super) weapon: Option<ItemSlot>,
    pub(super) rest: Compound,
}

pub(super) fn stamp_of(arrow: &Arrow) -> Stamp {
    let mut hasher = DefaultHasher::new();
    arrow.body.pos.map(f64::to_bits).hash(&mut hasher);
    arrow.planted.hash(&mut hasher);
    let steady = hasher.finish();
    arrow.body.velocity.map(f64::to_bits).hash(&mut hasher);
    arrow.look.map(f32::to_bits).hash(&mut hasher);
    (arrow.life, arrow.shake, arrow.burning, arrow.freed).hash(&mut hasher);
    Stamp::new(steady, hasher.finish())
}

fn write_block(state: i32) -> Compound {
    let block = state_to_block(state);
    let mut entry = Compound::new();
    entry.set("id", Tag::text(&block.name));
    let mut properties = Compound::new();
    for property in &block.properties {
        if let Some(value) = property_of(state, &property.name) {
            properties.set(&property.name, Tag::text(value));
        }
    }
    if !properties.is_empty() {
        entry.set("properties", Tag::Compound(properties));
    }
    entry
}

fn read_block(entry: &Compound) -> Option<i32> {
    let state = default_state_of_name(&entry.get("id")?.as_text()?)?;
    let Some(stored) = entry.get("properties").and_then(Tag::as_compound) else {
        return Some(state);
    };
    let properties: Vec<(String, String)> = stored
        .iter()
        .map(|(name, value)| Some((name.to_text()?, value.as_text()?)))
        .collect::<Option<_>>()?;
    let properties: Vec<(&str, &str)> = properties
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    state_with(block_of_state(state), &properties)
}

pub(super) fn write(link: &Link) -> Option<Vec<u8>> {
    let arrow = &link.arrow;
    let truth = |value: bool| Tag::Byte(i8::from(value));
    let short = |value: i32| Tag::Short(value.clamp(0, i32::from(i16::MAX)) as i16);
    let mut root = Compound::new();
    let kind = kind_of(&arrow.ammo);
    root.set("id", Tag::text(kind));
    let uuid = split(link.presence.uuid());
    root.set("UUID", Tag::IntArray(uuid));
    root.set("Pos", Tag::List(TagList::doubles(&arrow.body.pos)));
    let motion = TagList::doubles(&arrow.body.velocity);
    root.set("Motion", Tag::List(motion));
    root.set("Rotation", Tag::List(TagList::floats(&arrow.look)));
    root.set("Fire", short(arrow.burning));
    root.set("life", short(arrow.life));
    root.set("shake", Tag::Byte(arrow.shake as i8));
    root.set("inGround", truth(arrow.planted));
    let pickup = PICKUPS.iter().position(|pickup| *pickup == arrow.pickup);
    root.set("pickup", Tag::Byte(pickup.unwrap_or_default() as i8));
    root.set(DAMAGE, Tag::Double(arrow.damage));
    root.set("crit", truth(arrow.critical));
    root.set(PIERCING, Tag::Byte(arrow.pierce as i8));
    if arrow.freed {
        root.set(FREED, truth(true));
    }
    if arrow.age > 0 {
        root.set(FLOWN, truth(true));
    }
    if let Some(wall) = arrow.wall {
        root.set(BLOCK, Tag::Compound(write_block(wall)));
    }
    if let Some(owner) = link.owner {
        root.set("Owner", Tag::IntArray(split(owner)));
    }
    for (key, item) in [
        ("item", slot_of(arrow.ammo.clone())),
        ("weapon", link.weapon.clone()),
    ] {
        if let Some(entry) = item.and_then(|item| write_stack(Compound::new(), &item)) {
            root.set(key, Tag::Compound(entry));
        }
    }
    root.fill_from(link.lodging.rest.clone());
    if kind == SPECTRAL_ARROW && root.get(GLOW).is_none() {
        root.set(GLOW, Tag::Int(GLOW_TICKS));
    }
    if root.get(SOUND).is_none() {
        let sound = if arrow.bolt { BOLT_HIT } else { ARROW_HIT };
        root.set(SOUND, Tag::text(sound));
    }
    encode_nbt(&root).ok()
}

pub(crate) fn is_readable(bytes: &[u8]) -> bool {
    read(bytes, Random::seeded(0)).is_some()
}

fn stack(root: &mut Compound, key: &str) -> Option<ItemSlot> {
    let entry = root.remove(key)?;
    read_stack(entry.as_compound()?).ok()?
}

pub(crate) fn read(bytes: &[u8], dice: Random) -> Option<Record> {
    let mut root = decode_nbt(bytes).ok()?;
    let id = root.remove("id")?.as_text()?;
    let kind = [ARROW, SPECTRAL_ARROW]
        .into_iter()
        .find(|kind| id == *kind)?;
    let pos = numbers::<3>(&mut root, "Pos")?;
    if pos.iter().any(|side| side.abs() > FARTHEST) {
        return None;
    }
    let velocity = numbers::<3>(&mut root, "Motion")
        .unwrap_or_default()
        .map(|speed| if speed.abs() > FASTEST { 0.0 } else { speed });
    let weapon = stack(&mut root, "weapon");
    let ammo = stack(&mut root, "item").map_or_else(|| ammo_of(kind), |item| stack_of(Some(item)));
    let arms = Enchants::of(weapon.as_ref());
    let mut arrow = Arrow::new(pos, velocity, ammo, dice).armed(arms);
    let look = numbers::<2>(&mut root, "Rotation").unwrap_or_default();
    arrow.look = [look[0] as f32 % 360.0, look[1].clamp(-90.0, 90.0) as f32];
    let mut count = |key: &str, most: i32| whole(&mut root, key).map_or(0, |n| n.clamp(0, most));
    arrow.burning = count("Fire", i32::from(i16::MAX));
    arrow.life = count("life", i32::from(i16::MAX));
    arrow.shake = count("shake", QUIVER);
    arrow.pierce = count(PIERCING, i32::from(i8::MAX));
    arrow.pickup = PICKUPS[count("pickup", PICKUPS.len() as i32 - 1) as usize];
    arrow.planted = flag(&mut root, "inGround");
    arrow.critical = flag(&mut root, "crit");
    arrow.freed = flag(&mut root, FREED);
    let damage = root.remove(DAMAGE).and_then(|tag| tag.as_f64());
    arrow.damage = damage
        .filter(|damage| damage.is_finite())
        .unwrap_or(BASE_DAMAGE);
    let sound = root.get(SOUND).and_then(Tag::as_text);
    arrow.bolt = sound.is_some_and(|sound| sound == BOLT_HIT);
    if arrow.bolt {
        root.remove(SOUND);
    }
    let wall = root.remove(BLOCK);
    arrow.wall = wall
        .as_ref()
        .and_then(Tag::as_compound)
        .and_then(read_block);
    Some(Record {
        arrow,
        uuid: identity(&mut root, "UUID"),
        owner: identity(&mut root, "Owner"),
        weapon,
        rest: root,
    })
}
