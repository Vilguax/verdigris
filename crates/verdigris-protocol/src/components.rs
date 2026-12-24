use std::sync::{Arc, LazyLock};

use crate::blocks;
use crate::component_shape::{check_component, component_type_id};
use crate::error::ProtocolError;
use crate::play::{take_bool, take_var_int};
use crate::varint::{read_var_int, write_var_int};

#[derive(Debug, Default, PartialEq, Eq)]
struct Patch {
    added: Vec<(i32, Box<[u8]>)>,
    removed: Vec<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemComponents(Option<Arc<Patch>>);

pub struct ComponentIds {
    pub max_stack_size: i32,
    pub max_damage: i32,
    pub damage: i32,
    pub unbreakable: i32,
    pub enchantments: i32,
    pub dye: i32,
    pub dyed_color: i32,
    pub map_id: i32,
    pub map_post_processing: i32,
    pub charged_projectiles: i32,
    pub bundle_contents: i32,
    pub potion_contents: i32,
    pub written_book_content: i32,
    pub firework_explosion: i32,
    pub fireworks: i32,
    pub banner_patterns: i32,
    pub base_color: i32,
    pub pot_decorations: i32,
    pub container: i32,
    pub custom_name: i32,
}

pub fn component_ids() -> &'static ComponentIds {
    static IDS: LazyLock<ComponentIds> = LazyLock::new(|| {
        let id = |name: &str| {
            component_type_id(name).unwrap_or_else(|| panic!("type de composant {name} absent"))
        };
        ComponentIds {
            max_stack_size: id("minecraft:max_stack_size"),
            max_damage: id("minecraft:max_damage"),
            damage: id("minecraft:damage"),
            unbreakable: id("minecraft:unbreakable"),
            enchantments: id("minecraft:enchantments"),
            dye: id("minecraft:dye"),
            dyed_color: id("minecraft:dyed_color"),
            map_id: id("minecraft:map_id"),
            map_post_processing: id("minecraft:map_post_processing"),
            charged_projectiles: id("minecraft:charged_projectiles"),
            bundle_contents: id("minecraft:bundle_contents"),
            potion_contents: id("minecraft:potion_contents"),
            written_book_content: id("minecraft:written_book_content"),
            firework_explosion: id("minecraft:firework_explosion"),
            fireworks: id("minecraft:fireworks"),
            banner_patterns: id("minecraft:banner_patterns"),
            base_color: id("minecraft:base_color"),
            pot_decorations: id("minecraft:pot_decorations"),
            container: id("minecraft:container"),
            custom_name: id("minecraft:custom_name"),
        }
    });
    &IDS
}

pub struct Stored {
    pub components: ItemComponents,
    pub dropped: usize,
}

fn take_delimited<'a>(cursor: &mut &'a [u8]) -> Result<&'a [u8], ProtocolError> {
    let len = take_count(cursor)?;
    let (value, rest) = cursor
        .split_at_checked(len)
        .ok_or(ProtocolError::UnexpectedEof)?;
    *cursor = rest;
    Ok(value)
}

fn checked_value(ty: i32, value: &[u8]) -> Result<(), ProtocolError> {
    let mut rest = value;
    check_component(ty, &mut rest)?;
    if rest.is_empty() {
        Ok(())
    } else {
        Err(ProtocolError::TrailingBytes)
    }
}

fn take_count(cursor: &mut &[u8]) -> Result<usize, ProtocolError> {
    usize::try_from(take_var_int(cursor)?).map_err(|_| ProtocolError::PrefixedArrayLengthNegative)
}

impl Patch {
    fn insert(&mut self, ty: i32, value: Box<[u8]>) {
        self.clear(ty);
        let index = self.added.partition_point(|(other, _)| *other < ty);
        self.added.insert(index, (ty, value));
    }

    fn exclude(&mut self, ty: i32) {
        self.clear(ty);
        let index = self.removed.partition_point(|other| *other < ty);
        self.removed.insert(index, ty);
    }

    fn clear(&mut self, ty: i32) {
        self.added.retain(|(other, _)| *other != ty);
        self.removed.retain(|other| *other != ty);
    }
}

impl ItemComponents {
    pub const EMPTY: Self = Self(None);

    fn from_patch(patch: Patch) -> Self {
        if patch.added.is_empty() && patch.removed.is_empty() {
            Self::EMPTY
        } else {
            Self(Some(Arc::new(patch)))
        }
    }

    fn edited(&self, edit: impl FnOnce(&mut Patch)) -> Self {
        let mut patch = self
            .0
            .as_deref()
            .map_or_else(Patch::default, |patch| Patch {
                added: patch.added.clone(),
                removed: patch.removed.clone(),
            });
        edit(&mut patch);
        Self::from_patch(patch)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub fn added(&self) -> impl Iterator<Item = (i32, &[u8])> {
        self.0
            .iter()
            .flat_map(|patch| patch.added.iter().map(|(ty, value)| (*ty, &**value)))
    }

    pub fn removed(&self) -> &[i32] {
        self.0.as_deref().map_or(&[], |patch| &patch.removed)
    }

    pub fn get(&self, ty: i32) -> Option<&[u8]> {
        let added = &self.0.as_deref()?.added;
        let index = added.binary_search_by_key(&ty, |(other, _)| *other).ok()?;
        Some(&added[index].1)
    }

    pub fn is_removed(&self, ty: i32) -> bool {
        self.removed().binary_search(&ty).is_ok()
    }

    pub fn with(&self, ty: i32, value: Vec<u8>) -> Result<Self, ProtocolError> {
        checked_value(ty, &value)?;
        Ok(self.edited(|patch| patch.insert(ty, value.into_boxed_slice())))
    }

    pub fn excluding(&self, ty: i32) -> Result<Self, ProtocolError> {
        if component_known(ty) {
            Ok(self.edited(|patch| patch.exclude(ty)))
        } else {
            Err(ProtocolError::UnknownComponentType(ty))
        }
    }

    pub fn restored(&self, ty: i32) -> Self {
        self.edited(|patch| patch.clear(ty))
    }

    pub fn keeping(&self, kept: impl Fn(i32) -> bool) -> Self {
        self.edited(|patch| {
            patch.removed.clear();
            patch.added.retain(|(ty, _)| kept(*ty));
        })
    }

    pub(crate) fn with_unless_default(
        &self,
        ty: i32,
        value: Vec<u8>,
        default: &[u8],
    ) -> Option<Self> {
        if value == default {
            Some(self.restored(ty))
        } else {
            self.with(ty, value).ok()
        }
    }

    pub(crate) fn copying(&self, from: &Self, ty: i32, default: &[u8]) -> Option<Self> {
        if from.is_removed(ty) {
            return self.excluding(ty).ok();
        }
        let value = from.get(ty).unwrap_or(default);
        self.with_unless_default(ty, value.to_vec(), default)
    }

    fn number(&self, ty: i32, default: i32) -> i32 {
        if self.is_removed(ty) {
            return 0;
        }
        self.get(ty)
            .and_then(|value| read_var_int(value).ok().flatten())
            .map_or(default, |(value, _)| value)
    }

    pub fn damage(&self) -> i32 {
        self.number(component_ids().damage, 0)
    }

    pub fn max_damage(&self, item: i32) -> i32 {
        self.number(component_ids().max_damage, blocks::max_damage(item))
    }

    pub fn stacks_and_wears(&self, item: i32) -> bool {
        self.has_durability(component_ids().max_damage, item) && self.max_stack_size(item) > 1
    }

    pub(crate) fn tracks_damage(&self, item: i32) -> bool {
        let ids = component_ids();
        self.has_durability(ids.max_damage, item) && self.has_durability(ids.damage, item)
    }

    fn has_durability(&self, ty: i32, item: i32) -> bool {
        self.get(ty).is_some() || blocks::max_damage(item) > 0 && !self.is_removed(ty)
    }

    fn overfills(&self, ty: i32, optional: bool) -> Result<bool, ProtocolError> {
        let Some(mut value) = self.get(ty) else {
            return Ok(false);
        };
        for _ in 0..take_count(&mut value)? {
            if optional && !take_bool(&mut value)? {
                continue;
            }
            let item = take_var_int(&mut value)?;
            let count = take_var_int(&mut value)?;
            if count > Self::read(&mut value)?.max_stack_size(item) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn fits(&self, item: i32, count: i32) -> bool {
        let ids = component_ids();
        let max = self.max_stack_size(item);
        let overfilled = [
            (ids.container, true),
            (ids.bundle_contents, false),
            (ids.charged_projectiles, false),
        ]
        .into_iter()
        .any(|(ty, optional)| self.overfills(ty, optional).unwrap_or(true));
        count <= max && (max == 1 || !self.has_durability(ids.max_damage, item)) && !overfilled
    }

    pub(crate) fn with_durability(&self, item: i32, max_damage: i32, damage: i32) -> Option<Self> {
        let (ids, prototype) = (component_ids(), blocks::max_damage(item));
        let encoded = |value| {
            let mut out = Vec::with_capacity(5);
            write_var_int(value, &mut out);
            out
        };
        let default = if prototype > 0 { vec![0] } else { Vec::new() };
        self.with_unless_default(ids.max_damage, encoded(max_damage), &encoded(prototype))?
            .with_unless_default(ids.damage, encoded(damage), &default)
    }

    pub fn is_damageable(&self, item: i32) -> bool {
        let ids = component_ids();
        let tracks_damage = blocks::max_damage(item) > 0 && !self.is_removed(ids.damage)
            || self.get(ids.damage).is_some();
        tracks_damage && self.max_damage(item) > 0 && self.get(ids.unbreakable).is_none()
    }

    pub fn with_damage(&self, damage: i32) -> Self {
        let ty = component_ids().damage;
        if damage <= 0 {
            return self.restored(ty);
        }
        let mut value = Vec::with_capacity(5);
        write_var_int(damage, &mut value);
        self.edited(|patch| patch.insert(ty, value.into_boxed_slice()))
    }

    pub fn max_stack_size(&self, item: i32) -> i32 {
        self.number(
            component_ids().max_stack_size,
            blocks::max_stack_size(item).into(),
        )
        .max(1)
    }

    fn write_counts(&self, out: &mut Vec<u8>) {
        let added = self.0.as_deref().map_or(0, |patch| patch.added.len());
        write_var_int(added as i32, out);
        write_var_int(self.removed().len() as i32, out);
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        self.write_counts(out);
        for (ty, value) in self.added() {
            write_var_int(ty, out);
            out.extend_from_slice(value);
        }
        for &ty in self.removed() {
            write_var_int(ty, out);
        }
    }

    pub fn write_delimited(&self, out: &mut Vec<u8>) {
        self.write_counts(out);
        for (ty, value) in self.added() {
            write_var_int(ty, out);
            write_var_int(value.len() as i32, out);
            out.extend_from_slice(value);
        }
        for &ty in self.removed() {
            write_var_int(ty, out);
        }
    }

    pub fn read(cursor: &mut &[u8]) -> Result<Self, ProtocolError> {
        Self::read_with(cursor, |ty, cursor| {
            let start = *cursor;
            check_component(ty, cursor)?;
            Ok(Some(&start[..start.len() - cursor.len()]))
        })
    }

    pub fn read_delimited(cursor: &mut &[u8]) -> Result<Self, ProtocolError> {
        Self::read_with(cursor, |ty, cursor| {
            let value = take_delimited(cursor)?;
            checked_value(ty, value)?;
            Ok(Some(value))
        })
    }

    pub fn read_stored(cursor: &mut &[u8]) -> Result<Stored, ProtocolError> {
        let mut dropped = 0;
        let components = Self::read_with(cursor, |ty, cursor| {
            let value = take_delimited(cursor)?;
            match checked_value(ty, value) {
                Err(ProtocolError::InvalidComponentContent) => {
                    dropped += 1;
                    Ok(None)
                }
                checked => checked.map(|()| Some(value)),
            }
        })?;
        Ok(Stored {
            components,
            dropped,
        })
    }

    fn read_with<'a>(
        cursor: &mut &'a [u8],
        mut take_value: impl FnMut(i32, &mut &'a [u8]) -> Result<Option<&'a [u8]>, ProtocolError>,
    ) -> Result<Self, ProtocolError> {
        let added = take_count(cursor)?;
        let removed = take_count(cursor)?;
        let mut patch = Patch::default();
        for _ in 0..added {
            let ty = take_var_int(cursor)?;
            if let Some(value) = take_value(ty, cursor)? {
                patch.insert(ty, value.into());
            }
        }
        for _ in 0..removed {
            let ty = take_var_int(cursor)?;
            if !component_known(ty) {
                return Err(ProtocolError::UnknownComponentType(ty));
            }
            patch.exclude(ty);
        }
        Ok(Self::from_patch(patch))
    }
}

fn component_known(ty: i32) -> bool {
    crate::component_shape::component_name(ty).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::item_id_of_name;
    use crate::play::{ItemStack, write_item_stack};

    const CORPUS: &str = include_str!("../tests/data/components-26.3.txt");
    const TYPE_COUNT: i32 = 122;

    fn accepted_values() -> Vec<(i32, Vec<u8>)> {
        CORPUS
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split(' ').collect();
                let consumed: usize = fields[2].parse().unwrap();
                let bytes: Vec<u8> = (0..consumed)
                    .map(|index| {
                        u8::from_str_radix(&fields[3][2 * index..2 * index + 2], 16).unwrap()
                    })
                    .collect();
                (fields[1] == "y").then(|| (fields[0].parse().unwrap(), bytes))
            })
            .collect()
    }

    fn one_of_each() -> ItemComponents {
        let mut patch = ItemComponents::EMPTY;
        for (ty, value) in accepted_values() {
            patch = patch.with(ty, value).unwrap();
        }
        assert_eq!(patch.added().count(), TYPE_COUNT as usize);
        patch
    }

    fn written(components: &ItemComponents, delimited: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if delimited {
            components.write_delimited(&mut out);
        } else {
            components.write(&mut out);
        }
        out
    }

    #[test]
    fn every_type_round_trips_on_both_wires() {
        for (ty, value) in accepted_values() {
            let components = ItemComponents::EMPTY.with(ty, value.clone()).unwrap();
            for delimited in [false, true] {
                let mut bytes = written(&components, delimited);
                bytes.push(0x5A);
                let mut cursor = bytes.as_slice();
                let read = if delimited {
                    ItemComponents::read_delimited(&mut cursor)
                } else {
                    ItemComponents::read(&mut cursor)
                };
                assert_eq!(read, Ok(components.clone()), "type {ty}: {value:02x?}");
                assert_eq!(cursor, [0x5A]);
                assert_eq!(components.get(ty), Some(value.as_slice()));
            }
        }
    }

    #[test]
    fn all_types_travel_together_byte_for_byte() {
        let components = one_of_each();
        for delimited in [false, true] {
            let bytes = written(&components, delimited);
            let mut cursor = bytes.as_slice();
            let read = if delimited {
                ItemComponents::read_delimited(&mut cursor)
            } else {
                ItemComponents::read(&mut cursor)
            }
            .unwrap();
            assert!(cursor.is_empty());
            assert_eq!(read, components);
            assert_eq!(written(&read, delimited), bytes);
        }
    }

    #[test]
    fn every_truncation_is_refused_without_panicking() {
        let bytes = written(&one_of_each(), true);
        for len in 0..bytes.len() {
            assert!(ItemComponents::read_delimited(&mut &bytes[..len]).is_err());
        }
        let bytes = written(&one_of_each(), false);
        for len in 0..bytes.len() {
            assert!(ItemComponents::read(&mut &bytes[..len]).is_err());
        }
    }

    #[test]
    fn removed_types_are_kept_and_win_over_added_ones() {
        let mut bytes = vec![2, 2, 3, 1, 5, 6, 3, 8, 0, 0, 10, 3];
        let components = ItemComponents::read_delimited(&mut bytes.as_slice()).unwrap();
        assert_eq!(components.removed(), [3, 10]);
        assert_eq!(
            components.added().collect::<Vec<_>>(),
            [(6, &[8, 0, 0][..])]
        );
        assert_eq!(written(&components, true), [1, 2, 6, 3, 8, 0, 0, 3, 10]);
        bytes[2] = 122;
        assert_eq!(
            ItemComponents::read_delimited(&mut bytes.as_slice()),
            Err(ProtocolError::UnknownComponentType(122))
        );
    }

    #[test]
    fn equality_ignores_the_order_of_arrival() {
        let one = ItemComponents::read_delimited(&mut &[2, 0, 3, 1, 5, 19, 1, 7][..]).unwrap();
        let two = ItemComponents::read_delimited(&mut &[2, 0, 19, 1, 7, 3, 1, 5][..]).unwrap();
        assert_eq!(one, two);
        assert_ne!(one, one.with_damage(6));
        assert_ne!(one, ItemComponents::EMPTY);
        assert_eq!(
            ItemComponents::read_delimited(&mut &[0, 0][..]).unwrap(),
            ItemComponents::EMPTY
        );
    }

    #[test]
    fn a_stored_text_that_clients_refuse_is_dropped_alone() {
        let named = |color: &[u8]| {
            let mut name = b"\x0a\x08\x00\x04text\x00\x01a\x08\x00\x05color\x00".to_vec();
            name.push(color.len() as u8);
            name.extend_from_slice(color);
            name.push(0);
            let mut bytes = vec![2, 1, 6, name.len() as u8];
            bytes.extend_from_slice(&name);
            bytes.extend([3, 1, 5, 10]);
            bytes
        };
        let read = |bytes: &[u8]| ItemComponents::read_stored(&mut &bytes[..]);
        let kept = read(&named(b"red")).unwrap();
        assert_eq!(kept.dropped, 0);
        assert_eq!(
            kept.components,
            ItemComponents::read_delimited(&mut named(b"red").as_slice()).unwrap()
        );
        let cleaned = read(&named(b"roux")).unwrap();
        assert_eq!(cleaned.dropped, 1);
        assert_eq!(cleaned.components.damage(), 5);
        assert_eq!(cleaned.components.added().count(), 1);
        assert_eq!(cleaned.components.removed(), [10]);
        assert_eq!(
            ItemComponents::read_delimited(&mut named(b"roux").as_slice()),
            Err(ProtocolError::InvalidComponentContent)
        );
        assert!(read(&[1, 0, 1, 1, 100]).is_err());
    }

    #[test]
    fn damage_follows_the_item_and_its_patch() {
        let pickaxe = item_id_of_name("minecraft:iron_pickaxe").unwrap();
        let stick = item_id_of_name("minecraft:stick").unwrap();
        let ids = component_ids();
        let plain = ItemComponents::EMPTY;
        assert_eq!(plain.damage(), 0);
        assert_eq!(plain.max_damage(pickaxe), 250);
        assert!(plain.is_damageable(pickaxe));
        assert!(!plain.is_damageable(stick));
        let worn = plain.with_damage(300);
        assert_eq!(worn.damage(), 300);
        assert_eq!(worn.get(ids.damage), Some(&[0xAC, 0x02][..]));
        assert_eq!(worn.with_damage(0), plain);
        let unbreakable = plain.with(ids.unbreakable, Vec::new()).unwrap();
        assert!(!unbreakable.is_damageable(pickaxe));
        assert!(!plain.excluding(ids.damage).unwrap().is_damageable(pickaxe));
        let short = plain.with(ids.max_damage, vec![7]).unwrap();
        assert_eq!(short.max_damage(pickaxe), 7);
        assert!(!short.is_damageable(stick));
        assert!(short.with_damage(1).is_damageable(stick));
    }

    #[test]
    fn stack_size_follows_the_patch() {
        let stone = item_id_of_name("minecraft:stone").unwrap();
        let ids = component_ids();
        let plain = ItemComponents::EMPTY;
        assert_eq!(plain.max_stack_size(stone), 64);
        let small = plain.with(ids.max_stack_size, vec![5]).unwrap();
        assert_eq!(small.max_stack_size(stone), 5);
        let without = plain.excluding(ids.max_stack_size).unwrap();
        assert_eq!(without.max_stack_size(stone), 1);
    }

    #[test]
    fn stacks_carry_their_patch_on_the_wire() {
        let components = ItemComponents::EMPTY.with_damage(12);
        let mut out = Vec::new();
        write_item_stack(&ItemStack::with_components(55, 1, components), &mut out);
        assert_eq!(out, [1, 55, 1, 0, 3, 12]);
    }
}
