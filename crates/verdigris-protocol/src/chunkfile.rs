use std::collections::HashSet;

use flate2::Compression;
use flate2::bufread::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::blockentity::{BlockEntity, PendingLoot, block_entity_type, is_storable};
use crate::blocks::blocks_data;
use crate::chunk::{
    BIOMES_PER_SECTION, BLOCKS_PER_SECTION, ChunkColumn, MIN_Y, SECTION_COUNT, Section,
    WORLD_HEIGHT, bits_for, pack_longs, unpack_longs,
};
use crate::components::{ItemComponents, Stored};
use crate::error::ProtocolError;
use crate::furnace::{Cooking, Furnace};
use crate::play::ItemStack;
use crate::primitives::{write_i16, write_i64};
use crate::ticks::{HIGHEST_PRIORITY, LOWEST_PRIORITY, SavedTick, SavedTicks};
use crate::varint::write_var_int;

pub const MAGIC: [u8; 4] = *b"VRDG";
pub const FORMAT_VERSION: u16 = 8;
pub const CREATURES_FORMAT_VERSION: u16 = 7;
pub const CARRIED_FORMAT_VERSION: u16 = 6;
pub const GENERATED_FORMAT_VERSION: u16 = 5;
pub const TICKS_FORMAT_VERSION: u16 = 4;
pub const COMPONENTS_FORMAT_VERSION: u16 = 3;
pub const PLAIN_STACKS_FORMAT_VERSION: u16 = 2;
pub const LEGACY_FORMAT_VERSION: u16 = 1;

const LOOT_MARK: u8 = 1;
const CREATURE_MARK: u8 = 2;

const MAX_BODY_LEN: usize = 256 * 1024 * 1024;
const FLUID_COUNT: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkFileError {
    BadMagic,
    WrongFormatVersion { found: u16 },
    WrongGameVersion { found: String },
    Truncated,
    Corrupt(String),
}

impl core::fmt::Display for ChunkFileError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ChunkFileError::BadMagic => write!(f, "nombre magique invalide"),
            ChunkFileError::WrongFormatVersion { found } => write!(
                f,
                "version de format inattendue: {found} (attendu {FORMAT_VERSION})"
            ),
            ChunkFileError::WrongGameVersion { found } => write!(
                f,
                "version de jeu inattendue: {found} (attendu {})",
                crate::GAME_VERSION
            ),
            ChunkFileError::Truncated => write!(f, "données tronquées"),
            ChunkFileError::Corrupt(reason) => write!(f, "données corrompues: {reason}"),
        }
    }
}

impl std::error::Error for ChunkFileError {}

pub fn encode_chunk(column: &ChunkColumn) -> Vec<u8> {
    let mut body = Vec::new();
    for section in &column.sections {
        let states: Vec<u32> = section.states.iter().map(|&state| state as u32).collect();
        write_disk_container(&states, &mut body);
        let biomes: Vec<u32> = section.biomes.iter().map(|&biome| biome as u32).collect();
        write_disk_container(&biomes, &mut body);
    }

    let entries: Vec<(u8, u8, i32, &BlockEntity)> = column.block_entities().collect();
    write_var_int(entries.len() as i32, &mut body);
    for (x, z, y, entity) in entries {
        body.push((x & 15) << 4 | (z & 15));
        write_i16(y as i16, &mut body);
        write_var_int(entity.kind(), &mut body);
        let cases: Vec<(usize, ItemStack)> = entity.non_empty_slots().collect();
        write_var_int(cases.len() as i32, &mut body);
        for (slot, stack) in cases {
            body.push(slot as u8);
            if let ItemStack::Item {
                count,
                item,
                components,
            } = stack
            {
                write_var_int(item, &mut body);
                write_var_int(count, &mut body);
                components.write_delimited(&mut body);
            }
        }
        if let Some(furnace) = entity.furnace() {
            write_furnace(furnace, &mut body);
        }
    }
    write_ticks(&column.ticks.blocks, &mut body);
    write_ticks(&column.ticks.fluids, &mut body);
    write_generated(column, &mut body);
    write_carried(column, &mut body);
    write_i64(column.inhabited, &mut body);

    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_be_bytes());
    let game = crate::GAME_VERSION.as_bytes();
    write_var_int(game.len() as i32, &mut out);
    out.extend_from_slice(game);
    out.extend_from_slice(&deflate(&body));
    out.extend_from_slice(&deflate(&creature_list(&column.creatures)));
    out
}

fn creature_list(creatures: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    write_var_int(creatures.len() as i32, &mut out);
    for creature in creatures {
        write_var_int(creature.len() as i32, &mut out);
        out.extend_from_slice(creature);
    }
    out
}

fn read_creatures(stored: &[u8]) -> Result<Vec<Vec<u8>>, ChunkFileError> {
    let (list, _) = inflate(stored)?;
    let mut reader = Reader::new(&list);
    let count = reader.read_var_int()?;
    let mut creatures = Vec::new();
    for _ in 0..count {
        let len = usize::try_from(reader.read_var_int()?)
            .map_err(|_| ChunkFileError::Corrupt("longueur de créature négative".to_owned()))?;
        creatures.push(reader.read_bytes(len)?.to_vec());
    }
    if count < 0 || reader.remaining() != 0 {
        return Err(ChunkFileError::Corrupt(
            "liste de créatures invalide".to_owned(),
        ));
    }
    Ok(creatures)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadChunk {
    pub column: ChunkColumn,
    pub lost_creatures: Option<ChunkFileError>,
}

pub fn decode_chunk(bytes: &[u8]) -> Result<ChunkColumn, ChunkFileError> {
    read_chunk(bytes).map(|read| read.column)
}

pub fn read_chunk(bytes: &[u8]) -> Result<ReadChunk, ChunkFileError> {
    let mut reader = Reader::new(bytes);

    let magic = reader.read_bytes(MAGIC.len())?;
    if magic != &MAGIC[..] {
        return Err(ChunkFileError::BadMagic);
    }

    let version = reader.read_u16()?;
    if !(LEGACY_FORMAT_VERSION..=FORMAT_VERSION).contains(&version) {
        return Err(ChunkFileError::WrongFormatVersion { found: version });
    }

    let name_len = reader.read_var_int()?;
    if name_len < 0 {
        return Err(ChunkFileError::Corrupt(
            "longueur de version négative".to_owned(),
        ));
    }
    let name_bytes = reader.read_bytes(name_len as usize)?;
    let game = std::str::from_utf8(name_bytes)
        .map_err(|_| ChunkFileError::Corrupt("version de jeu non utf8".to_owned()))?;
    if game != crate::GAME_VERSION {
        return Err(ChunkFileError::WrongGameVersion {
            found: game.to_owned(),
        });
    }

    let rest = reader.remaining();
    let compressed = reader.read_bytes(rest)?;
    let (body, stored) = inflate(compressed)?;

    let mut body_reader = Reader::new(&body);
    let mut sections = Vec::with_capacity(SECTION_COUNT);
    for _ in 0..SECTION_COUNT {
        let states = read_disk_container(&mut body_reader, BLOCKS_PER_SECTION)?;
        let biomes = read_disk_container(&mut body_reader, BIOMES_PER_SECTION)?;
        let mut state_cells = [0u16; BLOCKS_PER_SECTION];
        state_cells.copy_from_slice(&states);
        let mut biome_cells = [0u16; BIOMES_PER_SECTION];
        biome_cells.copy_from_slice(&biomes);
        sections.push(Section::from_cells(&state_cells, &biome_cells));
    }

    let mut column = ChunkColumn::from_sections(sections);
    if version >= PLAIN_STACKS_FORMAT_VERSION {
        let with_components = version >= COMPONENTS_FORMAT_VERSION;
        read_block_entities(&mut body_reader, &mut column, with_components)?;
        if version >= TICKS_FORMAT_VERSION {
            column.ticks = SavedTicks {
                blocks: read_ticks(&mut body_reader, blocks_data().blocks.len())?,
                fluids: read_ticks(&mut body_reader, FLUID_COUNT)?,
            };
        }
        if version >= GENERATED_FORMAT_VERSION {
            read_generated(&mut body_reader, &mut column)?;
        }
        if version >= CARRIED_FORMAT_VERSION {
            read_carried(&mut body_reader, &mut column)?;
        }
        if version >= FORMAT_VERSION {
            column.inhabited = body_reader.read_i64()?.max(0);
        }
        if body_reader.remaining() != 0 {
            return Err(ChunkFileError::Corrupt(
                "octets restants en fin de chunk".to_owned(),
            ));
        }
    }
    let mut lost_creatures = None;
    if version >= CREATURES_FORMAT_VERSION {
        match read_creatures(stored) {
            Ok(creatures) => column.creatures = creatures,
            Err(err) => lost_creatures = Some(err),
        }
    }
    Ok(ReadChunk {
        column,
        lost_creatures,
    })
}

fn read_block_entities(
    reader: &mut Reader,
    column: &mut ChunkColumn,
    with_components: bool,
) -> Result<(), ChunkFileError> {
    let max_y = MIN_Y + WORLD_HEIGHT as i32 - 1;
    let count = reader.read_var_int()?;
    if count < 0 {
        return Err(ChunkFileError::Corrupt(
            "nombre de block entities négatif".to_owned(),
        ));
    }
    let mut seen = HashSet::new();
    for _ in 0..count {
        let packed = reader.read_u8()?;
        let x = (packed >> 4) & 15;
        let z = packed & 15;
        let y = reader.read_i16()? as i32;
        if !(MIN_Y..=max_y).contains(&y) {
            return Err(ChunkFileError::Corrupt(format!(
                "block entity hors hauteur: {y}"
            )));
        }
        let ty = reader.read_var_int()?;
        let rel = (y - MIN_Y) as usize;
        let state = column.state_at(x as usize, rel, z as usize) as i32;
        if block_entity_type(state) != Some(ty) {
            return Err(ChunkFileError::Corrupt(format!(
                "état {state} incompatible avec le type {ty} en ({x},{y},{z})"
            )));
        }
        if !seen.insert((x, z, y)) {
            return Err(ChunkFileError::Corrupt(format!(
                "block entity en double en ({x},{y},{z})"
            )));
        }
        let mut entity = BlockEntity::empty(ty);
        let case_count = reader.read_var_int()?;
        if !(0..=entity.slot_count() as i32).contains(&case_count) {
            return Err(ChunkFileError::Corrupt(format!(
                "nombre de cases invalide: {case_count}"
            )));
        }
        let mut cases = HashSet::new();
        for _ in 0..case_count {
            let case = reader.read_u8()?;
            if case as usize >= entity.slot_count() {
                return Err(ChunkFileError::Corrupt(format!("case hors borne: {case}")));
            }
            if !cases.insert(case) {
                return Err(ChunkFileError::Corrupt(format!("case en double: {case}")));
            }
            let item = reader.read_var_int()?;
            let quantity = reader.read_var_int()?;
            if !is_storable(item, quantity) {
                return Err(ChunkFileError::Corrupt(format!(
                    "pile invalide: objet {item}, quantité {quantity}"
                )));
            }
            let components = if with_components {
                reader.read_components()?.components
            } else {
                ItemComponents::EMPTY
            };
            entity.set_slot(
                case as usize,
                ItemStack::with_components(item, quantity, components),
            );
        }
        if let Some(furnace) = entity.furnace_mut() {
            read_furnace(reader, furnace)?;
        }
        column.insert_block_entity(x, y, z, entity);
    }
    Ok(())
}

fn write_ticks(ticks: &[SavedTick], out: &mut Vec<u8>) {
    write_var_int(ticks.len() as i32, out);
    for tick in ticks {
        out.push((tick.x & 15) << 4 | (tick.z & 15));
        write_i16(tick.y, out);
        write_var_int(i32::from(tick.kind), out);
        write_var_int(tick.delay, out);
        out.push(tick.priority as u8);
    }
}

fn read_ticks(reader: &mut Reader, kinds: usize) -> Result<Vec<SavedTick>, ChunkFileError> {
    let count = reader.read_var_int()?;
    if count < 0 {
        return Err(ChunkFileError::Corrupt(
            "nombre de ticks négatif".to_owned(),
        ));
    }
    let mut ticks = Vec::new();
    for _ in 0..count {
        let packed = reader.read_u8()?;
        let y = reader.read_i16()?;
        let kind = reader.read_var_int()?;
        let delay = reader.read_var_int()?;
        let priority = reader.read_u8()? as i8;
        let inside = (MIN_Y..MIN_Y + WORLD_HEIGHT as i32).contains(&i32::from(y));
        if !inside || !usize::try_from(kind).is_ok_and(|kind| kind < kinds) {
            return Err(ChunkFileError::Corrupt(format!(
                "tick planifié invalide: type {kind}, hauteur {y}"
            )));
        }
        ticks.push(SavedTick {
            x: packed >> 4,
            y,
            z: packed & 15,
            kind: kind as u16,
            delay,
            priority: priority.clamp(HIGHEST_PRIORITY, LOWEST_PRIORITY),
        });
    }
    Ok(ticks)
}

fn write_generated(column: &ChunkColumn, out: &mut Vec<u8>) {
    let marks: Vec<(u8, u8, i32, &BlockEntity)> = column
        .block_entities()
        .filter(|(.., entity)| entity.loot().is_some() || entity.creature().is_some())
        .collect();
    write_var_int(marks.len() as i32, out);
    for (x, z, y, entity) in marks {
        out.push((x & 15) << 4 | (z & 15));
        write_i16(y as i16, out);
        if let Some(loot) = entity.loot() {
            out.push(LOOT_MARK);
            write_var_int(loot.table.len() as i32, out);
            out.extend_from_slice(loot.table.as_bytes());
            write_i64(loot.seed, out);
        } else if let Some(creature) = entity.creature() {
            out.push(CREATURE_MARK);
            write_var_int(creature, out);
        }
    }
}

fn read_generated(reader: &mut Reader, column: &mut ChunkColumn) -> Result<(), ChunkFileError> {
    let count = reader.read_var_int()?;
    if count < 0 {
        return Err(ChunkFileError::Corrupt(
            "nombre de contenus générés négatif".to_owned(),
        ));
    }
    for _ in 0..count {
        let packed = reader.read_u8()?;
        let (x, z) = (packed >> 4, packed & 15);
        let y = i32::from(reader.read_i16()?);
        let refused =
            |what: &str| ChunkFileError::Corrupt(format!("{what} refusé en ({x},{y},{z})"));
        let entity = column
            .block_entities
            .get_mut(&(x, z, y))
            .filter(|entity| entity.loot().is_none() && entity.creature().is_none())
            .ok_or_else(|| refused("contenu généré"))?;
        match reader.read_u8()? {
            LOOT_MARK => {
                let len = usize::try_from(reader.read_var_int()?)
                    .map_err(|_| refused("nom de table négatif"))?;
                let table = String::from_utf8(reader.read_bytes(len)?.to_vec())
                    .map_err(|_| refused("nom de table non utf8"))?;
                let seed = reader.read_i64()?;
                if !entity.set_loot(PendingLoot { table, seed }) {
                    return Err(refused("butin"));
                }
            }
            CREATURE_MARK => {
                if !entity.set_creature(reader.read_var_int()?) {
                    return Err(refused("créature"));
                }
            }
            mark => return Err(refused(&format!("contenu généré {mark}"))),
        }
    }
    Ok(())
}

fn write_carried(column: &ChunkColumn, out: &mut Vec<u8>) {
    let dressed: Vec<(u8, u8, i32, &BlockEntity)> = column
        .block_entities()
        .filter(|(.., entity)| !entity.carried().is_empty())
        .collect();
    write_var_int(dressed.len() as i32, out);
    for (x, z, y, entity) in dressed {
        out.push((x & 15) << 4 | (z & 15));
        write_i16(y as i16, out);
        entity.carried().write_delimited(out);
    }
}

fn read_carried(reader: &mut Reader, column: &mut ChunkColumn) -> Result<(), ChunkFileError> {
    let count = reader.read_var_int()?;
    if count < 0 {
        return Err(ChunkFileError::Corrupt(
            "nombre de blocs habillés négatif".to_owned(),
        ));
    }
    for _ in 0..count {
        let packed = reader.read_u8()?;
        let (x, z) = (packed >> 4, packed & 15);
        let y = i32::from(reader.read_i16()?);
        let Stored {
            components: carried,
            dropped,
        } = reader.read_components()?;
        if carried.is_empty() && dropped > 0 {
            continue;
        }
        let restored = column
            .block_entities
            .get_mut(&(x, z, y))
            .filter(|entity| entity.carried().is_empty())
            .is_some_and(|entity| entity.restore_carried(carried));
        if !restored {
            return Err(ChunkFileError::Corrupt(format!(
                "composants de bloc refusés en ({x},{y},{z})"
            )));
        }
    }
    Ok(())
}

fn write_furnace(furnace: &Furnace, out: &mut Vec<u8>) {
    let cooking = &furnace.cooking;
    for value in [
        cooking.lit_remaining,
        cooking.lit_total,
        cooking.cook_time,
        cooking.cook_total,
        cooking.speed,
        furnace.recipes_used.len() as i32,
    ] {
        write_var_int(value, out);
    }
    for (id, &count) in &furnace.recipes_used {
        write_var_int(id.len() as i32, out);
        out.extend_from_slice(id.as_bytes());
        write_var_int(count, out);
    }
}

fn read_furnace(reader: &mut Reader, furnace: &mut Furnace) -> Result<(), ChunkFileError> {
    let cooking = Cooking {
        lit_remaining: reader.read_var_int()?,
        lit_total: reader.read_var_int()?,
        cook_time: reader.read_var_int()?,
        cook_total: reader.read_var_int()?,
        speed: reader.read_var_int()?,
    };
    if !cooking.is_valid() {
        return Err(ChunkFileError::Corrupt(format!(
            "cuisson invalide: {cooking:?}"
        )));
    }
    furnace.cooking = cooking;
    let count = reader.read_var_int()?;
    if count < 0 {
        return Err(ChunkFileError::Corrupt(
            "nombre de cuissons négatif".to_owned(),
        ));
    }
    for _ in 0..count {
        let len = reader.read_var_int()?;
        let len = usize::try_from(len)
            .map_err(|_| ChunkFileError::Corrupt("longueur de recette négative".to_owned()))?;
        let id = String::from_utf8_lossy(reader.read_bytes(len)?);
        let made = reader.read_var_int()?;
        let known = furnace.kind.recipe_id(&id);
        if made <= 0 || known.is_none_or(|id| furnace.recipes_used.insert(id, made).is_some()) {
            return Err(ChunkFileError::Corrupt(format!(
                "cuisson {id} invalide, {made} fois"
            )));
        }
    }
    Ok(())
}

fn write_disk_container(entries: &[u32], out: &mut Vec<u8>) {
    let mut palette: Vec<u32> = Vec::new();
    for &entry in entries {
        if !palette.contains(&entry) {
            palette.push(entry);
        }
    }

    write_var_int(palette.len() as i32, out);
    for &id in &palette {
        write_var_int(id as i32, out);
    }

    let bits = bits_for(palette.len());
    out.push(bits);

    let longs = if bits == 0 {
        Vec::new()
    } else {
        let indices: Vec<u32> = entries
            .iter()
            .map(|entry| palette.iter().position(|value| value == entry).unwrap() as u32)
            .collect();
        pack_longs(&indices, bits)
    };
    write_var_int(longs.len() as i32, out);
    for long in longs {
        write_i64(long, out);
    }
}

fn read_disk_container(reader: &mut Reader, count: usize) -> Result<Vec<u16>, ChunkFileError> {
    let palette_len = read_len(reader, count)?;
    let mut palette = Vec::with_capacity(palette_len);
    for _ in 0..palette_len {
        let id = reader.read_var_int()?;
        if id < 0 {
            return Err(ChunkFileError::Corrupt(
                "identifiant de palette négatif".to_owned(),
            ));
        }
        palette.push(id as u16);
    }

    let bits = reader.read_u8()?;
    if bits as usize > 32 {
        return Err(ChunkFileError::Corrupt(format!(
            "largeur de bits invalide: {bits}"
        )));
    }

    let longs_raw = reader.read_var_int()?;
    if longs_raw < 0 {
        return Err(ChunkFileError::Corrupt(
            "nombre de longs négatif".to_owned(),
        ));
    }
    let longs_len = longs_raw as usize;
    let expected = if bits == 0 {
        0
    } else {
        count.div_ceil(64 / bits as usize)
    };
    if longs_len != expected {
        return Err(ChunkFileError::Corrupt(format!(
            "nombre de longs {longs_len}, attendu {expected}"
        )));
    }

    let mut data = Vec::with_capacity(longs_len);
    for _ in 0..longs_len {
        data.push(reader.read_i64()?);
    }

    let indices = unpack_longs(&data, bits, count);
    let mut cells = Vec::with_capacity(count);
    for index in indices {
        let id = *palette.get(index as usize).ok_or_else(|| {
            ChunkFileError::Corrupt(format!("index de palette hors limites: {index}"))
        })?;
        cells.push(id);
    }
    Ok(cells)
}

fn read_len(reader: &mut Reader, max: usize) -> Result<usize, ChunkFileError> {
    let raw = reader.read_var_int()?;
    if raw < 0 || raw as usize > max {
        return Err(ChunkFileError::Corrupt(format!(
            "taille de palette invalide: {raw}"
        )));
    }
    Ok(raw as usize)
}

fn deflate(input: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(input)
        .expect("écriture en mémoire infaillible");
    encoder
        .finish()
        .expect("finalisation en mémoire infaillible")
}

fn inflate(input: &[u8]) -> Result<(Vec<u8>, &[u8]), ChunkFileError> {
    use std::io::Read;
    let mut decoder = ZlibDecoder::new(input).take(MAX_BODY_LEN as u64 + 1);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|_| ChunkFileError::Corrupt("flux zlib invalide".to_owned()))?;
    if out.len() > MAX_BODY_LEN {
        return Err(ChunkFileError::Corrupt(
            "flux décompressé trop volumineux".to_owned(),
        ));
    }
    Ok((out, decoder.into_inner().into_inner()))
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], ChunkFileError> {
        if self.remaining() < n {
            return Err(ChunkFileError::Truncated);
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_components(&mut self) -> Result<Stored, ChunkFileError> {
        let mut cursor = &self.data[self.pos..];
        let stored = ItemComponents::read_stored(&mut cursor).map_err(|error| match error {
            ProtocolError::UnexpectedEof => ChunkFileError::Truncated,
            other => ChunkFileError::Corrupt(format!("composants invalides: {other}")),
        })?;
        self.pos = self.data.len() - cursor.len();
        Ok(stored)
    }

    fn read_u8(&mut self) -> Result<u8, ChunkFileError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, ChunkFileError> {
        let bytes = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_i16(&mut self) -> Result<i16, ChunkFileError> {
        let bytes = self.read_bytes(2)?;
        Ok(i16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_i64(&mut self) -> Result<i64, ChunkFileError> {
        let bytes = self.read_bytes(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(i64::from_be_bytes(array))
    }

    fn read_var_int(&mut self) -> Result<i32, ChunkFileError> {
        let mut value: i32 = 0;
        let mut shift: u32 = 0;
        loop {
            if shift >= 35 {
                return Err(ChunkFileError::Corrupt("varint trop long".to_owned()));
            }
            let byte = self.read_u8()?;
            value |= ((byte & 0x7F) as i32) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blockentity::CONTAINER_SLOTS;
    use crate::chunk::block_index;
    use crate::nbtfile::{Compound, Tag, encode_network_nbt};

    fn sample_column() -> ChunkColumn {
        let mut column = ChunkColumn::empty(4);
        column.sections[0].states[0] = 1;
        column.sections[0].states[1] = 89;
        column.sections[0].states[block_index(5, 3, 2)] = 1234;
        column.sections[0].biomes[0] = 7;
        column.sections[0].biomes[biome_index_local()] = 11;
        column.sections[2].states[block_index(15, 15, 15)] = 50;
        column.sections[2].biomes[10] = 3;
        for (cell, state) in column.sections[5].states.iter_mut().take(300).enumerate() {
            *state = (cell as u16) + 1;
        }
        column.sections[23].states[42] = 35722;
        column
    }

    fn biome_index_local() -> usize {
        crate::chunk::biome_index(1, 2, 3)
    }

    #[test]
    fn round_trip_preserves_every_cell() {
        let column = sample_column();
        let encoded = encode_chunk(&column);
        let decoded = decode_chunk(&encoded).unwrap();
        assert_eq!(decoded, column);
    }

    #[test]
    fn empty_column_round_trips() {
        let column = ChunkColumn::empty(41);
        let decoded = decode_chunk(&encode_chunk(&column)).unwrap();
        assert_eq!(decoded, column);
    }

    #[test]
    fn wrong_format_version_is_reported() {
        let mut encoded = encode_chunk(&sample_column());
        encoded[4] = 0xFF;
        encoded[5] = 0xFF;
        assert_eq!(
            decode_chunk(&encoded),
            Err(ChunkFileError::WrongFormatVersion { found: 0xFFFF })
        );
    }

    #[test]
    fn wrong_game_version_is_reported() {
        let mut encoded = encode_chunk(&sample_column());
        encoded[7] = b'X';
        match decode_chunk(&encoded) {
            Err(ChunkFileError::WrongGameVersion { found }) => assert_eq!(found, "X6.3"),
            other => panic!("attendu WrongGameVersion, obtenu {other:?}"),
        }
    }

    #[test]
    fn bad_magic_is_reported() {
        let mut encoded = encode_chunk(&sample_column());
        encoded[0] = b'X';
        assert_eq!(decode_chunk(&encoded), Err(ChunkFileError::BadMagic));
    }

    #[test]
    fn truncated_header_does_not_panic() {
        let encoded = encode_chunk(&sample_column());
        assert_eq!(decode_chunk(&encoded[..3]), Err(ChunkFileError::Truncated));
    }

    #[test]
    fn truncated_body_does_not_panic() {
        let encoded = encode_chunk(&sample_column());
        let blocks = encoded.len() - deflate(&creature_list(&[])).len();
        for end in [blocks - 1, blocks / 2] {
            match decode_chunk(&encoded[..end]) {
                Err(ChunkFileError::Corrupt(_)) | Err(ChunkFileError::Truncated) => {}
                other => panic!("attendu Corrupt ou Truncated, obtenu {other:?}"),
            }
        }
    }

    #[test]
    fn empty_input_is_truncated() {
        assert_eq!(decode_chunk(&[]), Err(ChunkFileError::Truncated));
    }

    use crate::blocks::{block_states_of_name, item_id_of_name};
    use crate::static_registries::static_registry_id;
    use crate::varint::read_var_int;

    fn inflate_body(encoded: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut cursor = &encoded[6..];
        let (len, c) = read_var_int(cursor).unwrap().unwrap();
        cursor = &cursor[c + len as usize..];
        let mut decoder = ZlibDecoder::new(cursor);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).unwrap();
        out
    }

    fn deflate_body(input: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(input).unwrap();
        encoder.finish().unwrap()
    }

    fn wrap_body(version: u16, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&version.to_be_bytes());
        let game = crate::GAME_VERSION.as_bytes();
        write_var_int(game.len() as i32, &mut out);
        out.extend_from_slice(game);
        out.extend_from_slice(&deflate_body(body));
        out
    }

    fn sections_only() -> Vec<u8> {
        let chest = block_states_of_name("minecraft:chest").unwrap().start as u16;
        let mut base = ChunkColumn::empty(4);
        base.sections[0].states[block_index(0, 0, 0)] = chest;
        let full = inflate_body(&encode_chunk(&base));
        full[..full.len() - 5 - size_of::<i64>()].to_vec()
    }

    fn decode_tail(version: u16, tail: &[u8]) -> Result<ChunkColumn, ChunkFileError> {
        let mut body = sections_only();
        body.extend_from_slice(tail);
        decode_chunk(&wrap_body(version, &body))
    }

    #[test]
    fn u7_round_trips_block_entities_and_writes_version_eight() {
        let chest = block_states_of_name("minecraft:chest").unwrap().start as u16;
        let stone = item_id_of_name("minecraft:stone").unwrap();
        let eye = item_id_of_name("minecraft:ender_eye").unwrap();

        let mut column = ChunkColumn::empty(4);
        column.sections[0].states[block_index(2, 4, 0)] = chest;
        let mut entity = BlockEntity::empty(1);
        entity.set_slot(0, ItemStack::new(stone, 64));
        entity.set_slot(26, ItemStack::new(eye, 1));
        column.insert_block_entity(2, -60, 0, entity);

        let encoded = encode_chunk(&column);
        assert_eq!(encoded[4], 0x00);
        assert_eq!(encoded[5], 0x08);
        assert_eq!(decode_chunk(&encoded).unwrap(), column);

        let body = inflate_body(&encoded);
        let mut expected = vec![0x01, 0x20, 0xff, 0xc4, 0x01, 0x02, 0x00];
        write_var_int(stone, &mut expected);
        write_var_int(64, &mut expected);
        expected.extend([0, 0, 26]);
        write_var_int(eye, &mut expected);
        expected.extend([1, 0, 0, 0, 0, 0, 0]);
        expected.extend([0; 8]);
        assert!(body.ends_with(&expected), "corps = {body:02x?}");
    }

    #[test]
    fn full_barrel_and_two_chests_round_trip() {
        let chest = block_states_of_name("minecraft:chest").unwrap().start as u16;
        let barrel = block_states_of_name("minecraft:barrel").unwrap().start as u16;
        let mut column = ChunkColumn::empty(4);
        column.sections[0].states[block_index(2, 4, 0)] = chest;
        column.sections[0].states[block_index(2, 5, 0)] = chest;
        column.sections[23].states[block_index(15, 15, 15)] = barrel;
        let mut full = BlockEntity::empty(26);
        for slot in 0..CONTAINER_SLOTS {
            let count = slot as i32 + 1;
            assert!(full.set_slot(slot, ItemStack::new(1, count)));
        }
        column.insert_block_entity(2, -60, 0, BlockEntity::empty(1));
        column.insert_block_entity(2, -59, 0, BlockEntity::empty(1));
        column.insert_block_entity(15, 319, 15, full);
        assert_eq!(decode_chunk(&encode_chunk(&column)).unwrap(), column);
    }

    #[test]
    fn u8_reads_v1_and_rejects_unknown_versions() {
        let chest = block_states_of_name("minecraft:chest").unwrap().start as u16;
        let mut column = ChunkColumn::empty(4);
        column.sections[0].states[0] = chest;

        let mut v1 = encode_chunk(&column);
        v1[5] = 0x01;
        let decoded = decode_chunk(&v1).unwrap();
        assert_eq!(decoded.block_entities().count(), 0);
        assert_eq!(decoded.state_at(0, 0, 0), chest);

        for found in [0, 9] {
            let mut unknown = encode_chunk(&column);
            unknown[5] = found as u8;
            assert_eq!(
                decode_chunk(&unknown),
                Err(ChunkFileError::WrongFormatVersion { found })
            );
        }
    }

    #[test]
    fn version_two_stacks_are_still_read() {
        let stone = item_id_of_name("minecraft:stone").unwrap();
        let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x02, 0x03];
        write_var_int(stone, &mut tail);
        tail.extend([64, 26]);
        write_var_int(stone, &mut tail);
        tail.push(1);
        let column = decode_tail(PLAIN_STACKS_FORMAT_VERSION, &tail).unwrap();
        let entity = column.block_entity(0, -64, 0).unwrap();
        assert_eq!(entity.slot(3), ItemStack::new(stone, 64));
        assert_eq!(entity.slot(26), ItemStack::new(stone, 1));
        assert_eq!(entity.non_empty_slots().count(), 2);
        assert_eq!(decode_chunk(&encode_chunk(&column)).unwrap(), column);
    }

    fn tick(x: u8, y: i16, kind: u16, delay: i32, priority: i8) -> SavedTick {
        SavedTick {
            x,
            y,
            z: 15 - x,
            kind,
            delay,
            priority,
        }
    }

    #[test]
    fn planned_ticks_round_trip_in_order() {
        let mut column = ChunkColumn::empty(4);
        column.ticks = SavedTicks {
            blocks: vec![tick(5, 63, 200, 34, 0), tick(1, -64, 1, -7, -3)],
            fluids: vec![tick(3, 319, 4, 29, 3)],
        };
        assert_eq!(decode_chunk(&encode_chunk(&column)).unwrap(), column);
    }

    #[test]
    fn a_chunk_without_ticks_is_still_read() {
        let column = decode_tail(COMPONENTS_FORMAT_VERSION, &[0]).unwrap();
        assert!(column.ticks.is_empty());
        assert!(decode_tail(TICKS_FORMAT_VERSION, &[0, 0, 0]).is_ok());
        assert!(decode_tail(TICKS_FORMAT_VERSION, &[0]).is_err());
        assert!(decode_tail(GENERATED_FORMAT_VERSION, &[0, 0, 0, 0]).is_ok());
        assert!(decode_tail(GENERATED_FORMAT_VERSION, &[0, 0, 0]).is_err());
        assert!(decode_tail(CREATURES_FORMAT_VERSION, &[0, 0, 0, 0, 0]).is_ok());
        assert!(decode_tail(CREATURES_FORMAT_VERSION, &[0, 0, 0, 0]).is_err());
        assert!(decode_tail(FORMAT_VERSION, &[0; 13]).is_ok());
        assert!(decode_tail(FORMAT_VERSION, &[0; 12]).is_err());
    }

    #[test]
    fn malformed_ticks_are_corrupt_or_truncated() {
        let decode = |ticks: &[u8]| {
            let mut tail = vec![0, 0];
            tail.extend_from_slice(ticks);
            decode_tail(TICKS_FORMAT_VERSION, &tail)
        };
        let read = |ticks: &[u8]| decode(ticks).unwrap().ticks.fluids[0];
        let far = read(&[1, 0x3c, 0, 64, 4, 29, 0x7f]);
        assert_eq!((far.x, far.z, far.y), (3, 12, 64));
        assert_eq!((far.kind, far.delay, far.priority), (4, 29, 3));
        assert_eq!(read(&[1, 0, 0, 64, 4, 29, 0x80]).priority, -3);
        for ticks in [
            &[0xff, 0xff, 0xff, 0xff, 0x0f][..],
            &[1, 0, 0, 64, 5, 29, 0],
            &[1, 0, 0, 64, 0xff, 0xff, 0xff, 0xff, 0x0f, 29, 0],
            &[1, 0, 1, 64, 4, 29, 0],
            &[1, 0, 0xff, 0xbf, 4, 29, 0],
            &[0, 0],
        ] {
            assert!(
                matches!(decode(ticks), Err(ChunkFileError::Corrupt(_))),
                "{ticks:02x?}"
            );
        }
        for ticks in [&[][..], &[1], &[2, 0, 0, 64, 4, 29, 0]] {
            assert_eq!(decode(ticks), Err(ChunkFileError::Truncated));
        }
    }

    #[test]
    fn components_survive_the_disk_byte_for_byte() {
        let barrel = block_states_of_name("minecraft:barrel").unwrap().start as u16;
        let stone = item_id_of_name("minecraft:stone").unwrap();
        let mut column = ChunkColumn::empty(4);
        column.sections[0].states[block_index(1, 0, 1)] = barrel;
        let mut entity = BlockEntity::empty(26);
        let named = ItemComponents::EMPTY
            .with(6, vec![0x08, 0x00, 0x03, b'B', b'o', b'b'])
            .unwrap()
            .with(3, vec![12])
            .unwrap()
            .excluding(10)
            .unwrap();
        let stack = ItemStack::with_components(stone, 5, named);
        assert!(entity.set_slot(7, stack.clone()));
        column.insert_block_entity(1, -64, 1, entity);
        let decoded = decode_chunk(&encode_chunk(&column)).unwrap();
        assert_eq!(decoded.block_entity(1, -64, 1).unwrap().slot(7), stack);
        assert_eq!(decoded, column);
    }

    #[test]
    fn malformed_components_are_corrupt_or_truncated() {
        let decode = |patch: &[u8]| {
            let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x01, 0x00, 0x01, 0x01];
            tail.extend_from_slice(patch);
            decode_tail(COMPONENTS_FORMAT_VERSION, &tail)
        };
        assert!(decode(&[1, 0, 3, 1, 12]).is_ok());
        for patch in [
            &[1, 0, 1, 1, 100][..],
            &[1, 0, 3, 2, 12, 0],
            &[1, 0, 122, 0],
            &[0, 1, 122],
            &[0xFF, 0xFF, 0xFF, 0xFF, 0x0F, 0],
        ] {
            assert!(
                matches!(decode(patch), Err(ChunkFileError::Corrupt(_))),
                "{patch:02x?}"
            );
        }
        for patch in [&[][..], &[1], &[1, 0, 3, 5, 12], &[2, 0, 3, 1, 12]] {
            assert_eq!(
                decode(patch),
                Err(ChunkFileError::Truncated),
                "{patch:02x?}"
            );
        }
    }

    #[test]
    fn a_text_that_clients_refuse_never_costs_the_chunk() {
        let value = b"\x0a\x03\x00\x04text\x00\x00\x00\x05\x00";
        let refused = [&[1, 0, 6, value.len() as u8][..], value].concat();
        let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x01, 0x00, 0x01, 0x01];
        tail.extend_from_slice(&refused);
        let read = decode_tail(COMPONENTS_FORMAT_VERSION, &tail).unwrap();
        let entity = read.block_entity(0, MIN_Y, 0).unwrap();
        assert_eq!(entity.slot(0), ItemStack::new(1, 1));
        let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x00, 0x00, 0x00, 0x00];
        tail.extend_from_slice(&[1, 0x00, 0xff, 0xc0]);
        tail.extend_from_slice(&refused);
        let read = decode_tail(CREATURES_FORMAT_VERSION, &tail).unwrap();
        let entity = read.block_entity(0, MIN_Y, 0).unwrap();
        assert!(entity.carried().is_empty());
    }

    fn inhabited_column() -> ChunkColumn {
        let mut column = sample_column();
        column.creatures = vec![vec![7; 300], Vec::new(), vec![1, 2, 3]];
        column
    }

    fn settled_column() -> ChunkColumn {
        let mut column = dressed_column();
        column.sections[7].states[block_index(4, 5, 6)] = 1;
        column.ticks = SavedTicks {
            blocks: vec![tick(5, 63, 200, 34, 0), tick(1, -64, 1, -7, -3)],
            fluids: vec![tick(3, 319, 4, 29, 3)],
        };
        column.creatures = vec![vec![7; 300], Vec::new(), vec![1, 2, 3]];
        column
    }

    #[test]
    fn a_version_seven_chunk_is_read_whole() {
        let stored = include_bytes!("../../../tests-data/chunk-v7.bin");
        assert_eq!(stored[5], 7);
        let read = read_chunk(stored).unwrap();
        assert_eq!(read.lost_creatures, None);
        assert_eq!(read.column, settled_column());
        let rewritten = encode_chunk(&read.column);
        assert_eq!(read_chunk(&rewritten).unwrap(), read);
    }

    #[test]
    fn inhabited_time_round_trips_and_is_never_negative() {
        let mut column = settled_column();
        for (stored, read) in [(1, 1), (3_600_000_000, 3_600_000_000), (-5, 0)] {
            column.inhabited = stored;
            let back = decode_chunk(&encode_chunk(&column)).unwrap();
            assert_eq!(back.inhabited, read);
        }
    }

    #[test]
    fn creatures_round_trip_after_the_blocks() {
        let column = inhabited_column();
        let read = read_chunk(&encode_chunk(&column)).unwrap();
        assert_eq!(read.lost_creatures, None);
        assert_eq!(read.column, column);
    }

    #[test]
    fn an_older_chunk_has_no_creatures() {
        let encoded = encode_chunk(&inhabited_column());
        let zone = deflate(&creature_list(&inhabited_column().creatures));
        let body = inflate_body(&encoded);
        for (version, added) in [(LEGACY_FORMAT_VERSION, 0), (CARRIED_FORMAT_VERSION, 8)] {
            let mut older = wrap_body(version, &body[..body.len() - added]);
            older.extend_from_slice(&zone);
            let read = read_chunk(&older).unwrap();
            assert_eq!(read.lost_creatures, None);
            assert_eq!(read.column, sample_column());
        }
    }

    #[test]
    fn a_damaged_creature_zone_never_costs_the_blocks() {
        let encoded = encode_chunk(&inhabited_column());
        let zone = deflate(&creature_list(&inhabited_column().creatures)).len();
        let blocks = encoded.len() - zone;
        let mut damaged: Vec<Vec<u8>> = (blocks..encoded.len())
            .map(|end| encoded[..end].to_vec())
            .collect();
        for at in blocks..encoded.len() {
            let mut flipped = encoded.clone();
            flipped[at] ^= 0x10;
            damaged.push(flipped);
        }
        let mut one_more = creature_list(&inhabited_column().creatures);
        one_more.push(0);
        for list in [one_more, vec![0xff, 0xff, 0xff, 0xff, 0x0f], vec![2, 1, 9]] {
            damaged.push([&encoded[..blocks], &deflate(&list)].concat());
        }
        let (total, mut lost) = (damaged.len(), 0);
        for bytes in damaged {
            let read = read_chunk(&bytes).unwrap();
            if read.lost_creatures.is_some() {
                lost += 1;
                assert_eq!(read.column, sample_column());
            } else {
                assert_eq!(read.column, inhabited_column());
            }
        }
        assert!(lost + 1 >= total, "{lost} / {total}");
    }

    #[test]
    fn u9_rejects_every_malformed_block_entity() {
        reject_malformed_block_entities(PLAIN_STACKS_FORMAT_VERSION, &[]);
        reject_malformed_block_entities(COMPONENTS_FORMAT_VERSION, &[0, 0]);
    }

    fn reject_malformed_block_entities(version: u16, patch: &[u8]) {
        let decode_tail = |tail: &[u8]| decode_tail(version, tail);
        let stone = item_id_of_name("minecraft:stone").unwrap();

        let case = |slot: u8, item: i32, count: i32| {
            let mut bytes = vec![slot];
            write_var_int(item, &mut bytes);
            write_var_int(count, &mut bytes);
            bytes.extend_from_slice(patch);
            bytes
        };

        let mut valid = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x01];
        valid.extend(case(0, stone, 64));
        assert!(decode_tail(&valid).is_ok());

        let corrupt = |tail: Vec<u8>| matches!(decode_tail(&tail), Err(ChunkFileError::Corrupt(_)));

        assert!(corrupt(vec![0xff, 0xff, 0xff, 0xff, 0x0f]));
        assert!(corrupt(vec![0x01, 0x00, 0xff, 0xc0, 0x00, 0x00]));
        assert!(corrupt(vec![0x01, 0x00, 0xff, 0xc0, 0x63, 0x00]));
        assert!(corrupt(vec![0x01, 0x00, 0xff, 0xc0, 0x1a, 0x00]));
        assert!(corrupt(vec![0x01, 0x00, 0x01, 0x40, 0x01, 0x00]));
        assert!(corrupt(vec![0x01, 0x00, 0x7f, 0xff, 0x01, 0x00]));
        assert!(corrupt(vec![0x01, 0x10, 0xff, 0xc0, 0x01, 0x00]));
        assert!(corrupt(vec![
            0x02, 0x00, 0xff, 0xc0, 0x01, 0x00, 0x00, 0xff, 0xc0, 0x01, 0x00
        ]));
        assert!(corrupt(vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x1c]));
        assert!(corrupt(vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x01, 0x1b]));
        {
            let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x02];
            tail.extend(case(0, stone, 1));
            tail.extend(case(0, stone, 1));
            assert!(corrupt(tail));
        }
        {
            let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x01];
            tail.extend(case(0, stone, 0));
            assert!(corrupt(tail));
        }
        {
            let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x01];
            tail.extend(case(0, stone, 100));
            assert!(corrupt(tail));
        }
        {
            let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x01];
            tail.extend(case(0, 0, 1));
            assert!(corrupt(tail));
        }
        {
            let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x01];
            tail.extend(case(0, 1658, 1));
            assert!(corrupt(tail));
        }
        {
            let mut tail = valid.clone();
            tail.push(0xff);
            assert!(corrupt(tail));
        }
        match decode_tail(&[0x01, 0x00, 0xff]) {
            Err(ChunkFileError::Truncated) | Err(ChunkFileError::Corrupt(_)) => {}
            other => panic!("attendu Truncated/Corrupt, obtenu {other:?}"),
        }
    }

    fn generated_column() -> ChunkColumn {
        let mut column = ChunkColumn::empty(4);
        for (x, block) in [
            "chest",
            "spawner",
            "suspicious_sand",
            "suspicious_gravel",
            "barrel",
        ]
        .into_iter()
        .enumerate()
        {
            let states = block_states_of_name(&format!("minecraft:{block}")).unwrap();
            column.sections[0].states[block_index(x, 0, 3)] = states.start as u16;
            let mut entity = BlockEntity::empty(block_entity_type(states.start).unwrap());
            match block {
                "spawner" => {
                    let zombie = static_registry_id("minecraft:entity_type", "minecraft:zombie");
                    assert!(entity.set_creature(zombie.unwrap()));
                    assert!(!entity.set_loot(loot("minecraft:chests/simple_dungeon", 1)));
                }
                "suspicious_gravel" => {}
                _ => {
                    assert!(
                        entity.set_loot(loot("minecraft:chests/simple_dungeon", -7 - x as i64))
                    );
                    assert!(!entity.set_creature(1));
                }
            }
            column.insert_block_entity(x as u8, MIN_Y, 3, entity);
        }
        column
    }

    fn loot(table: &str, seed: i64) -> PendingLoot {
        PendingLoot {
            table: table.to_owned(),
            seed,
        }
    }

    #[test]
    fn pending_loot_and_creatures_round_trip() {
        let column = generated_column();
        let decoded = decode_chunk(&encode_chunk(&column)).unwrap();
        assert_eq!(decoded, column);
        let chest = decoded.block_entity(0, MIN_Y, 3).unwrap();
        assert_eq!(
            chest.loot(),
            Some(&loot("minecraft:chests/simple_dungeon", -7))
        );
        assert_eq!(decoded.block_entity(3, MIN_Y, 3).unwrap().loot(), None);
    }

    #[test]
    fn version_three_to_five_chunks_are_still_read() {
        let column = cooking_column();
        let mut body = inflate_body(&encode_chunk(&column));
        assert_eq!(body.split_off(body.len() - 9), [0; 9]);
        let read = decode_chunk(&wrap_body(GENERATED_FORMAT_VERSION, &body));
        assert_eq!(read.unwrap(), column);
        assert_eq!(body.pop(), Some(0));
        let read = decode_chunk(&wrap_body(TICKS_FORMAT_VERSION, &body));
        assert_eq!(read.unwrap(), column);
        assert_eq!(body.split_off(body.len() - 2), [0, 0]);
        let read = decode_chunk(&wrap_body(COMPONENTS_FORMAT_VERSION, &body));
        assert_eq!(read.unwrap(), column);
        body.extend([0]);
        let read = decode_chunk(&wrap_body(COMPONENTS_FORMAT_VERSION, &body));
        assert!(matches!(read, Err(ChunkFileError::Corrupt(_))));
    }

    #[test]
    fn malformed_generated_contents_are_corrupt_or_truncated() {
        let decode = |marks: &[u8]| {
            let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x00, 0x00, 0x00];
            tail.extend_from_slice(marks);
            decode_tail(GENERATED_FORMAT_VERSION, &tail)
        };
        let here = [0x00, 0xff, 0xc0];
        let mark = |kind: u8, rest: &[u8]| [&here[..], &[kind], rest].concat();
        let seed = [0, 0, 0, 0, 0, 0, 0, 9];
        let named = |len: u8, name: &[u8]| mark(LOOT_MARK, &[&[len], name, &seed].concat());
        let once = |mark: Vec<u8>| [vec![1], mark].concat();
        let read = decode(&once(named(1, b"a"))).unwrap();
        let entity = read.block_entity(0, MIN_Y, 0).unwrap();
        assert_eq!(entity.loot(), Some(&loot("a", 9)));
        assert!(decode(&[0]).is_ok());
        for marks in [
            vec![0xff, 0xff, 0xff, 0xff, 0x0f],
            once(vec![
                0x10, 0xff, 0xc0, LOOT_MARK, 1, b'a', 0, 0, 0, 0, 0, 0, 0, 9,
            ]),
            once(named(0, b"")),
            once(named(1, &[0xff])),
            once(mark(CREATURE_MARK, &[1])),
            once(mark(3, &[])),
            [vec![2], named(1, b"a"), named(1, b"a")].concat(),
            once(mark(LOOT_MARK, &[0xff, 0xff, 0xff, 0xff, 0x0f])),
            vec![0, 0],
        ] {
            assert!(
                matches!(decode(&marks), Err(ChunkFileError::Corrupt(_))),
                "{marks:02x?}"
            );
        }
        for marks in [
            vec![],
            vec![1],
            once(named(9, b"a")),
            once(mark(LOOT_MARK, &[1, b'a', 0])),
        ] {
            assert_eq!(
                decode(&marks),
                Err(ChunkFileError::Truncated),
                "{marks:02x?}"
            );
        }
    }

    fn component(name: &str) -> i32 {
        crate::component_shape::component_type_id(&format!("minecraft:{name}")).unwrap()
    }

    fn named(name: &str) -> ItemComponents {
        let value = [&[8, 0, name.len() as u8][..], name.as_bytes()].concat();
        ItemComponents::EMPTY
            .with(component("custom_name"), value)
            .unwrap()
    }

    fn dressed_column() -> ChunkColumn {
        let mut column = ChunkColumn::empty(4);
        let boxed = named("Boite")
            .with(component("container"), vec![2, 0, 1, 1, 9, 0, 0])
            .unwrap();
        for (x, block, item) in [
            (0, "white_banner", named("Banniere")),
            (1, "shulker_box", boxed),
            (2, "chest", ItemComponents::EMPTY),
            (3, "furnace", named("Four")),
        ] {
            let states = block_states_of_name(&format!("minecraft:{block}")).unwrap();
            column.sections[0].states[x] = states.start as u16;
            let mut entity = BlockEntity::empty(block_entity_type(states.start).unwrap());
            entity.dress(&item);
            column.insert_block_entity(x as u8, MIN_Y, 0, entity);
        }
        column
    }

    #[test]
    fn dressed_blocks_round_trip() {
        let column = dressed_column();
        let decoded = decode_chunk(&encode_chunk(&column)).unwrap();
        assert_eq!(decoded, column);
        let boxed = decoded.block_entity(1, MIN_Y, 0).unwrap();
        assert_eq!(boxed.slot(1), ItemStack::new(1, 9));
        assert_eq!(boxed.carried(), &named("Boite"));
        let banner = decoded.block_entity(0, MIN_Y, 0).unwrap();
        assert_eq!(banner.carried(), &named("Banniere"));
        let bare = decoded.block_entity(2, MIN_Y, 0).unwrap();
        assert!(bare.carried().is_empty());
    }

    #[test]
    fn malformed_dressed_blocks_are_corrupt_or_truncated() {
        let decode = |dressed: &[u8]| {
            let mut tail = vec![0x01, 0x00, 0xff, 0xc0, 0x01, 0x00, 0x00, 0x00, 0x00];
            tail.extend_from_slice(dressed);
            decode_tail(CREATURES_FORMAT_VERSION, &tail)
        };
        let here = [0x00, 0xff, 0xc0];
        let mark = |place: [u8; 3], components: &ItemComponents| {
            let mut out = place.to_vec();
            components.write_delimited(&mut out);
            out
        };
        let once = |mark: Vec<u8>| [vec![1], mark].concat();
        let read = decode(&once(mark(here, &named("Nom")))).unwrap();
        let entity = read.block_entity(0, MIN_Y, 0).unwrap();
        assert_eq!(entity.carried(), &named("Nom"));
        assert!(decode(&[0]).is_ok());
        let with = |name: &str, value: Vec<u8>| {
            let ty = component(name);
            mark(here, &ItemComponents::EMPTY.with(ty, value).unwrap())
        };
        let mut loot = Compound::new();
        loot.set("loot_table", Tag::text("minecraft:chests/igloo_chest"));
        let mut encoded = Vec::new();
        encode_network_nbt(&Tag::Compound(loot), 1, &mut encoded).unwrap();
        for dressed in [
            vec![0xff, 0xff, 0xff, 0xff, 0x0f],
            once(mark([0x10, 0xff, 0xc0], &named("Nom"))),
            once(mark(here, &ItemComponents::EMPTY)),
            once(mark(
                here,
                &named("Nom").excluding(component("lore")).unwrap(),
            )),
            once(with("container", vec![0])),
            once(with("container_loot", encoded)),
            once(with("block_state", vec![0])),
            [vec![2], mark(here, &named("a")), mark(here, &named("a"))].concat(),
            once([&here[..], &[1, 0, 122, 0]].concat()),
            vec![0, 0],
        ] {
            assert!(
                matches!(decode(&dressed), Err(ChunkFileError::Corrupt(_))),
                "{dressed:02x?}"
            );
        }
        for dressed in [vec![], vec![1], once(vec![0, 0xff]), once(here.to_vec())] {
            assert_eq!(
                decode(&dressed),
                Err(ChunkFileError::Truncated),
                "{dressed:02x?}"
            );
        }
    }

    fn cooking_column() -> ChunkColumn {
        let furnace = block_states_of_name("minecraft:furnace").unwrap().start as u16;
        let mut column = ChunkColumn::empty(4);
        column.sections[0].states[0] = furnace;
        let mut entity = BlockEntity::empty(0);
        for (slot, name, count) in [(0, "raw_iron", 3), (1, "coal", 7), (2, "iron_ingot", 2)] {
            let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
            assert!(entity.set_slot(slot, ItemStack::new(item, count)));
        }
        let state = entity.furnace_mut().unwrap();
        state.cooking = Cooking {
            lit_remaining: 1234,
            lit_total: 1600,
            cook_time: 42,
            cook_total: 200,
            speed: 1,
        };
        for (id, count) in [
            ("minecraft:charcoal", 300),
            ("minecraft:iron_ingot_from_smelting_raw_iron", 2),
        ] {
            let id = state.kind.recipe_id(id).unwrap();
            state.recipes_used.insert(id, count);
        }
        column.insert_block_entity(0, MIN_Y, 0, entity);
        column
    }

    #[test]
    fn a_burning_furnace_round_trips() {
        let column = cooking_column();
        assert_eq!(decode_chunk(&encode_chunk(&column)).unwrap(), column);
    }

    #[test]
    fn malformed_furnaces_are_corrupt_or_truncated() {
        let mut bare = cooking_column();
        bare.remove_block_entity(0, MIN_Y, 0);
        let mut prefix = inflate_body(&encode_chunk(&bare));
        assert_eq!(prefix.split_off(prefix.len() - 13), [0; 13]);
        let decode = |cases: &[u8], state: &[u8]| {
            let mut body = prefix.clone();
            body.extend([0x01, 0x00, 0xff, 0xc0, 0x00]);
            body.extend_from_slice(cases);
            body.extend_from_slice(state);
            decode_chunk(&wrap_body(COMPONENTS_FORMAT_VERSION, &body))
        };
        let used = |id: &str, count: u8| {
            let mut state = vec![0, 0, 0, 0, 1, 1, id.len() as u8];
            state.extend_from_slice(id.as_bytes());
            state.push(count);
            state
        };
        assert!(decode(&[0], &[0, 0, 0, 0, 1, 0]).is_ok());
        assert!(decode(&[0], &used("minecraft:charcoal", 1)).is_ok());
        assert!(decode(&[1, 2, 1, 1, 0, 0], &[0, 0, 0, 0, 1, 0]).is_ok());
        let negative = [0xff, 0xff, 0xff, 0xff, 0x0f];
        let twice = [
            &[0, 0, 0, 0, 1, 2][..],
            &used("minecraft:charcoal", 1)[6..],
            &used("minecraft:charcoal", 1)[6..],
        ]
        .concat();
        for (cases, state) in [
            (&[1, 3, 1, 1, 0, 0][..], &[0, 0, 0, 0, 1, 0][..]),
            (&[4], &[0, 0, 0, 0, 1, 0]),
            (&[0], &[0, 0, 0, 0, 0, 0]),
            (&[0], &[0, 0, 0, 0, 3, 0]),
            (&[0], &[0x80, 0x80, 0x02, 0, 0, 0, 1, 0]),
            (&[0], &[&negative[..], &[0, 0, 0, 1, 0]].concat()),
            (&[0], &[&[0, 0, 0, 0, 1][..], &negative].concat()),
            (&[0], &[&[0, 0, 0, 0, 1, 1][..], &negative].concat()),
            (&[0], &used("minecraft:charcoal", 0)),
            (&[0], &used("minecraft:inconnue", 1)),
            (&[0], &used("minecraft:cooked_beef_from_smoking", 1)),
            (&[0], &twice),
        ] {
            assert!(
                matches!(decode(cases, state), Err(ChunkFileError::Corrupt(_))),
                "{cases:02x?} {state:02x?}"
            );
        }
        for state in [&[][..], &[0, 0, 0, 0, 1], &[0, 0, 0, 0, 1, 1, 9, b'm']] {
            assert_eq!(decode(&[0], state), Err(ChunkFileError::Truncated));
        }
    }
}
