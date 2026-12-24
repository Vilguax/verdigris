use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use tracing::{error, info, warn};
use verdigris_protocol::component_nbt::{
    component_from_nbt, component_to_nbt, components_from_nbt, components_to_nbt,
};
use verdigris_protocol::nbtfile::{
    Compound, MAX_NBT_FILE_LEN, NbtError, Tag, TagList, decode_nbt_gzip, encode_nbt_gzip,
};
use verdigris_protocol::{
    GameMode, ItemComponents, component_type_id, item_id_of_name, item_name_of_id,
};

use crate::condition::Condition;
use crate::experience::Experience;
use crate::landing::Home;
use crate::player::{HOTBAR_SLOTS, INVENTORY_SLOTS, ItemSlot, PlayerState};
use crate::recipe_book::PlayerBook;
use crate::storage::{copy_aside, set_aside, stage_file};
use crate::survival::Survival;

pub const DATA_VERSION: i32 = 5023;
pub const PLAYERS_SUBDIR: &str = "players";
pub const PLAYER_DATA_SUBDIR: &str = "data";

const VERSION_SHIFT: u32 = 76;
const OFFLINE_VERSION: u128 = 3;
const OVERWORLD: &str = "minecraft:overworld";
const AIR: &str = "minecraft:air";
const MAX_STORED_COUNT: i32 = 99;
const MAX_HORIZONTAL: f64 = 30_000_000.0;
const MAX_VERTICAL: f64 = 20_000_000.0;
const ARMOR_KEYS: [&str; 4] = ["head", "chest", "legs", "feet"];
const OFFHAND_KEY: &str = "offhand";
const BOOK_KEY: &str = "recipeBook";
const CUSTOM_DATA: &str = "minecraft:custom_data";
const REMOVED_CUSTOM_DATA: &str = "!minecraft:custom_data";
const EXACT_COMPONENTS: &str = "verdigris:components";
const UNREAD_COMPONENTS: &str = "verdigris:components";

#[derive(Debug)]
pub enum PlayerDataError {
    Nbt(NbtError),
    Field(&'static str),
}

impl fmt::Display for PlayerDataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayerDataError::Nbt(err) => write!(f, "{err}"),
            PlayerDataError::Field(name) => write!(f, "champ {name} de type inattendu"),
        }
    }
}

impl std::error::Error for PlayerDataError {}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedPlayer {
    pub position: Option<(f64, f64, f64)>,
    pub yaw: f32,
    pub pitch: f32,
    pub mode: Option<GameMode>,
    pub flying: bool,
    pub selected: usize,
    pub inventory: [Option<ItemSlot>; INVENTORY_SLOTS],
    pub armor: [Option<ItemSlot>; 4],
    pub offhand: Option<ItemSlot>,
    pub condition: Condition,
    pub book: PlayerBook,
    pub experience: Experience,
    pub(crate) home: Home,
    pub altered: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Found,
    Absent,
    Rejected,
}

#[derive(Debug)]
pub struct LoadedPlayer {
    pub state: FileState,
    pub root: Compound,
    pub saved: Option<SavedPlayer>,
}

pub struct PlayerStore {
    dir: PathBuf,
}

pub fn dashed_uuid(uuid: u128) -> String {
    let hex = format!("{uuid:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

impl PlayerStore {
    pub fn new(world_dir: &Path) -> Self {
        PlayerStore {
            dir: world_dir.join(PLAYERS_SUBDIR).join(PLAYER_DATA_SUBDIR),
        }
    }

    pub fn offline_players(&self) -> usize {
        let entries = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        entries
            .filter(|entry| {
                let file = entry.file_name();
                let Some(name) = file.to_str().and_then(|file| file.strip_suffix(".dat")) else {
                    return false;
                };
                u128::from_str_radix(&name.replace('-', ""), 16).is_ok_and(|uuid| {
                    dashed_uuid(uuid) == name && (uuid >> VERSION_SHIFT) & 0xf == OFFLINE_VERSION
                })
            })
            .count()
    }

    pub fn path(&self, uuid: u128) -> PathBuf {
        self.dir.join(format!("{}.dat", dashed_uuid(uuid)))
    }

    pub fn old_path(&self, uuid: u128) -> PathBuf {
        self.dir.join(format!("{}.dat_old", dashed_uuid(uuid)))
    }

    pub fn load(&self, uuid: u128) -> io::Result<LoadedPlayer> {
        let mut state = FileState::Absent;
        for path in [self.path(uuid), self.old_path(uuid)] {
            let Some(bytes) = read_bounded(&path)? else {
                continue;
            };
            match decode_nbt_gzip(&bytes)
                .map_err(PlayerDataError::Nbt)
                .and_then(|root| read_player(&root).map(|saved| (root, saved)))
            {
                Ok((root, saved)) => {
                    if saved.altered > 0 {
                        let copy = copy_aside(&path)?;
                        warn!(
                            fichier = %path.display(),
                            copie = %copy.display(),
                            ecarts = saved.altered,
                            "fichier joueur repris en partie, original copié"
                        );
                    }
                    info!(fichier = %path.display(), "fichier joueur lu");
                    return Ok(LoadedPlayer {
                        state: FileState::Found,
                        root,
                        saved: Some(saved),
                    });
                }
                Err(err) => {
                    let moved = set_aside(&path)?;
                    error!(
                        fichier = %path.display(),
                        cause = %err,
                        conserve = %moved.display(),
                        "fichier joueur illisible, rejet"
                    );
                    state = FileState::Rejected;
                }
            }
        }
        info!(
            fichier = %self.path(uuid).display(),
            rejete = state == FileState::Rejected,
            "aucun fichier joueur utilisable, nouveau joueur"
        );
        Ok(LoadedPlayer {
            state,
            root: Compound::new(),
            saved: None,
        })
    }

    pub fn save(&self, uuid: u128, root: &Compound) -> io::Result<()> {
        let bytes = encode_nbt_gzip(root).map_err(io::Error::other)?;
        fs::create_dir_all(&self.dir)?;
        let current = self.path(uuid);
        let old = self.old_path(uuid);
        let staged = stage_file(&current, &bytes)?;
        let kept = match fs::rename(&current, &old) {
            Ok(()) => true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => {
                let _ = fs::remove_file(&staged);
                return Err(err);
            }
        };
        if let Err(err) = fs::rename(&staged, &current) {
            let _ = fs::remove_file(&staged);
            if kept {
                let _ = fs::rename(&old, &current);
            }
            return Err(err);
        }
        Ok(())
    }
}

pub(crate) fn read_bounded(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut bytes = Vec::new();
    file.take(MAX_NBT_FILE_LEN as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn read_number(root: &Compound, name: &'static str) -> Result<Option<i32>, PlayerDataError> {
    root.get(name)
        .map(|tag| tag.as_i32().ok_or(PlayerDataError::Field(name)))
        .transpose()
}

fn read_numbers<const N: usize>(
    root: &Compound,
    name: &'static str,
) -> Result<Option<[f64; N]>, PlayerDataError> {
    let Some(tag) = root.get(name) else {
        return Ok(None);
    };
    let values: Option<Vec<f64>> = tag
        .as_list()
        .and_then(|items| items.iter().map(Tag::as_f64).collect());
    values
        .and_then(|values| <[f64; N]>::try_from(values).ok())
        .map(Some)
        .ok_or(PlayerDataError::Field(name))
}

pub(crate) fn read_stack(tag: &Compound) -> Result<Option<ItemSlot>, ()> {
    let name = tag.get("id").and_then(Tag::as_text).ok_or(())?;
    if name == AIR {
        return Ok(None);
    }
    let count = match tag.get("count") {
        None => 1,
        Some(count) => count.as_i32().ok_or(())?,
    };
    let item = item_id_of_name(&name).ok_or(())?;
    if !(1..=MAX_STORED_COUNT).contains(&count) {
        return Err(());
    }
    let components = read_components(tag).ok_or(())?;
    Ok(Some(ItemSlot {
        item,
        count,
        components,
    }))
}

fn read_components(tag: &Compound) -> Option<ItemComponents> {
    let (mut components, mut unread) = match tag.get("components") {
        None => (ItemComponents::EMPTY, Compound::new()),
        Some(stored) => components_from_nbt(stored.as_compound()?),
    };
    if let Some(exact) = tag.get(EXACT_COMPONENTS) {
        for (ty, value) in read_exact(exact.as_compound()?)?.added() {
            components = components.with(ty, value.to_vec()).ok()?;
        }
    }
    if unread.is_empty() {
        return Some(components);
    }
    let ty = component_type_id(CUSTOM_DATA)?;
    if components.is_removed(ty) {
        unread.set(REMOVED_CUSTOM_DATA, Tag::Compound(Compound::new()));
    }
    let mut data = match components.get(ty) {
        None => Compound::new(),
        Some(value) => component_to_nbt(ty, value)?.as_compound()?.clone(),
    };
    data.set(UNREAD_COMPONENTS, Tag::Compound(unread));
    let value = component_from_nbt(ty, &Tag::Compound(data))?;
    components.with(ty, value).ok()
}

fn read_exact(exact: &Compound) -> Option<ItemComponents> {
    let version = exact.get("DataVersion")?.as_i32()?;
    let Some(Tag::ByteArray(bytes)) = exact.get("patch") else {
        return None;
    };
    let mut cursor = bytes.as_slice();
    let components = ItemComponents::read_stored(&mut cursor).ok()?.components;
    (version == DATA_VERSION && cursor.is_empty()).then_some(components)
}

fn take_unread(components: &ItemComponents) -> Option<(ItemComponents, Compound)> {
    let ty = component_type_id(CUSTOM_DATA)?;
    let mut data = component_to_nbt(ty, components.get(ty)?)?
        .as_compound()?
        .clone();
    let Some(Tag::Compound(unread)) = data.remove(UNREAD_COMPONENTS) else {
        return None;
    };
    let rest = if data.is_empty() {
        components.restored(ty)
    } else {
        let value = component_from_nbt(ty, &Tag::Compound(data))?;
        components.with(ty, value).ok()?
    };
    Some((rest, unread))
}

fn write_components(entry: &mut Compound, components: &ItemComponents) {
    let (components, unread) =
        take_unread(components).unwrap_or_else(|| (components.clone(), Compound::new()));
    let (mut stored, inexact) = components_to_nbt(&components);
    stored.fill_from(unread);
    if !stored.is_empty() {
        entry.set("components", Tag::Compound(stored));
    }
    if !inexact.is_empty() {
        let mut patch = Vec::new();
        inexact.write_delimited(&mut patch);
        let mut exact = Compound::new();
        exact.set("DataVersion", Tag::Int(DATA_VERSION));
        exact.set("patch", Tag::ByteArray(patch));
        entry.set(EXACT_COMPONENTS, Tag::Compound(exact));
    }
}

pub(crate) fn write_stack(mut entry: Compound, stack: &ItemSlot) -> Option<Compound> {
    let Some(name) = item_name_of_id(stack.item) else {
        error!(objet = stack.item, "objet sans nom, case non sauvegardée");
        return None;
    };
    entry.set("id", Tag::text(name));
    entry.set("count", Tag::Int(stack.count));
    write_components(&mut entry, &stack.components);
    Some(entry)
}

fn read_experience(root: &Compound) -> Result<(Experience, bool), PlayerDataError> {
    let level = read_number(root, "XpLevel")?.unwrap_or(0);
    let total = read_number(root, "XpTotal")?.unwrap_or(0);
    let progress = match root.get("XpP") {
        None => 0.0,
        Some(tag) => tag.as_f64().ok_or(PlayerDataError::Field("XpP"))? as f32,
    };
    let experience = Experience::restored(level, progress, total);
    let intact = experience.stored() == (level, progress, total);
    Ok((experience, intact))
}

pub fn write_experience(root: &mut Compound, experience: &Experience) {
    let (level, progress, total) = experience.stored();
    root.set("XpLevel", Tag::Int(level));
    root.set("XpP", Tag::Float(progress));
    root.set("XpTotal", Tag::Int(total));
}

pub fn read_player(root: &Compound) -> Result<SavedPlayer, PlayerDataError> {
    let mut altered = 0;
    let version = read_number(root, "DataVersion")?;
    if version != Some(DATA_VERSION) {
        warn!(
            version = version.unwrap_or(-1),
            attendue = DATA_VERSION,
            "fichier joueur d'une autre version du jeu, lu sans conversion"
        );
        altered += 1;
    }

    let dimension = match root.get("Dimension") {
        None => None,
        Some(tag) => Some(tag.as_text().ok_or(PlayerDataError::Field("Dimension"))?),
    };
    let elsewhere = dimension.as_deref().is_some_and(|name| name != OVERWORLD);
    if elsewhere {
        warn!(
            dimension = dimension.as_deref(),
            "dimension absente du serveur, retour au point d'apparition"
        );
        altered += 1;
    }
    let position = read_numbers::<3>(root, "Pos")?
        .filter(|pos| !elsewhere && pos.iter().all(|value| value.is_finite()))
        .map(|[x, y, z]| {
            (
                x.clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
                y.clamp(-MAX_VERTICAL, MAX_VERTICAL),
                z.clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
            )
        });
    let [yaw, pitch] = read_numbers::<2>(root, "Rotation")?
        .filter(|rotation| rotation.iter().all(|value| value.is_finite()))
        .unwrap_or([0.0; 2]);

    let mode = read_number(root, "playerGameType")?.and_then(GameMode::from_game_type);
    let flying = match root.get("abilities") {
        None => false,
        Some(tag) => tag
            .as_compound()
            .ok_or(PlayerDataError::Field("abilities"))?
            .get("flying")
            .and_then(Tag::as_i32)
            .is_some_and(|value| value != 0),
    };
    let selected = read_number(root, "SelectedItemSlot")?
        .and_then(|slot| usize::try_from(slot).ok())
        .filter(|slot| *slot < HOTBAR_SLOTS)
        .unwrap_or(0);

    let mut inventory = [const { None }; INVENTORY_SLOTS];
    if let Some(tag) = root.get("Inventory") {
        let entries = tag.as_list().ok_or(PlayerDataError::Field("Inventory"))?;
        for entry in entries {
            let stack = entry.as_compound().ok_or(()).and_then(|entry| {
                let slot = entry_slot(entry).ok_or(())?;
                Ok((slot, read_stack(entry)?))
            });
            match stack {
                Ok((slot, stack)) => inventory[slot] = stack,
                Err(()) => altered += 1,
            }
        }
    }

    let mut armor = [const { None }; 4];
    let mut offhand = None;
    if let Some(tag) = root.get("equipment") {
        let equipment = tag
            .as_compound()
            .ok_or(PlayerDataError::Field("equipment"))?;
        let cells = ARMOR_KEYS
            .into_iter()
            .zip(armor.iter_mut())
            .chain([(OFFHAND_KEY, &mut offhand)]);
        for (key, cell) in cells {
            let Some(entry) = equipment.get(key) else {
                continue;
            };
            match entry.as_compound().ok_or(()).and_then(read_stack) {
                Ok(stack) => *cell = stack,
                Err(()) => altered += 1,
            }
        }
    }

    let (condition, unreadable) = Condition::read(root);
    altered += unreadable;
    let book = match root.get(BOOK_KEY).map(Tag::as_compound) {
        None => PlayerBook::default(),
        Some(Some(stored)) => PlayerBook::read(stored),
        Some(None) => {
            warn!("livre de recettes illisible, remis à vide");
            altered += 1;
            PlayerBook::default()
        }
    };
    let (experience, intact) = read_experience(root)?;
    altered += usize::from(!intact);

    Ok(SavedPlayer {
        position,
        yaw: yaw as f32 % 360.0,
        pitch: pitch.clamp(-90.0, 90.0) as f32,
        mode,
        flying,
        selected,
        inventory,
        armor,
        offhand,
        condition,
        book,
        experience,
        home: Home::read(root),
        altered,
    })
}

fn entry_slot(entry: &Compound) -> Option<usize> {
    entry
        .get("Slot")
        .and_then(Tag::as_i32)
        .and_then(|slot| usize::try_from(slot).ok())
        .filter(|slot| *slot < INVENTORY_SLOTS)
}

pub fn restore_player(saved: &SavedPlayer, player: &mut PlayerState) {
    if let Some(mode) = saved.mode {
        player.mode = mode;
    }
    player.flying = match player.mode {
        GameMode::Spectator => true,
        mode => saved.flying && mode.can_fly(),
    };
    if let Some(position) = saved.position {
        player.pos = position;
    }
    player.yaw = saved.yaw;
    player.pitch = saved.pitch;
    player.inventory.slots = saved.inventory.clone();
    player.inventory.selected = saved.selected;
    player.menu.armor = saved.armor.clone();
    player.menu.offhand = saved.offhand.clone();
    player.survival = Survival::resume(&saved.condition);
    player.book = saved.book.clone();
    player.home = saved.home;
}

pub fn write_player(root: &mut Compound, uuid: u128, player: &PlayerState) {
    root.set("DataVersion", Tag::Int(DATA_VERSION));
    let halves = [96, 64, 32, 0].map(|shift| (uuid >> shift) as u32 as i32);
    root.set("UUID", Tag::IntArray(halves.to_vec()));
    let (x, y, z) = player.pos;
    root.set("Pos", Tag::List(TagList::doubles(&[x, y, z])));
    root.set(
        "Rotation",
        Tag::List(TagList::floats(&[player.yaw, player.pitch])),
    );
    root.set("Motion", Tag::List(TagList::doubles(&[0.0; 3])));
    root.set("Dimension", Tag::text(OVERWORLD));
    root.set("OnGround", Tag::Byte(i8::from(!player.flying)));
    root.set("playerGameType", Tag::Int(player.mode.game_type()));
    root.set(
        "SelectedItemSlot",
        Tag::Int(player.inventory.selected as i32),
    );
    write_abilities(root, player);
    write_inventory(root, player);
    write_equipment(root, player);
    player.survival.condition().write(root);
    player.home.write(root);
    let mut book = match root.remove(BOOK_KEY) {
        Some(Tag::Compound(book)) => book,
        _ => Compound::new(),
    };
    player.book.write(&mut book);
    root.set(BOOK_KEY, Tag::Compound(book));
}

fn write_abilities(root: &mut Compound, player: &PlayerState) {
    let mut abilities = match root.remove("abilities") {
        Some(Tag::Compound(abilities)) => abilities,
        _ => Compound::new(),
    };
    let creative = player.mode == GameMode::Creative;
    let spectator = player.mode == GameMode::Spectator;
    for (name, value) in [
        ("flying", player.flying),
        ("mayfly", creative || spectator),
        ("instabuild", creative),
        ("invulnerable", creative || spectator),
        (
            "mayBuild",
            !matches!(player.mode, GameMode::Adventure | GameMode::Spectator),
        ),
    ] {
        abilities.set(name, Tag::Byte(i8::from(value)));
    }
    for (name, value) in [("flySpeed", 0.05), ("walkSpeed", 0.1)] {
        if abilities.get(name).is_none() {
            abilities.set(name, Tag::Float(value));
        }
    }
    root.set("abilities", Tag::Compound(abilities));
}

fn write_inventory(root: &mut Compound, player: &PlayerState) {
    let written = player
        .inventory
        .slots
        .iter()
        .enumerate()
        .filter_map(|(index, slot)| {
            let mut entry = Compound::new();
            entry.set("Slot", Tag::Byte(index as i8));
            write_stack(entry, slot.as_ref()?)
        })
        .collect();
    root.set("Inventory", Tag::List(TagList::compounds(written)));
}

fn write_equipment(root: &mut Compound, player: &PlayerState) {
    let mut equipment = match root.remove("equipment") {
        Some(Tag::Compound(equipment)) => equipment,
        _ => Compound::new(),
    };
    let cells = ARMOR_KEYS
        .into_iter()
        .zip(&player.menu.armor)
        .chain([(OFFHAND_KEY, &player.menu.offhand)]);
    for (key, cell) in cells {
        equipment.remove(key);
        let written = cell
            .as_ref()
            .and_then(|stack| write_stack(Compound::new(), stack));
        if let Some(entry) = written {
            equipment.set(key, Tag::Compound(entry));
        }
    }
    if !equipment.is_empty() {
        root.set("equipment", Tag::Compound(equipment));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use verdigris_protocol::offline_uuid;

    static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempWorld(PathBuf);

    impl TempWorld {
        fn new() -> Self {
            let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("verdigris-joueurs-{}-{seq}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            TempWorld(dir)
        }

        fn store(&self) -> PlayerStore {
            PlayerStore::new(&self.0)
        }
    }

    impl Drop for TempWorld {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn item(name: &str, count: i32) -> Option<ItemSlot> {
        Some(ItemSlot::new(item_id_of_name(name).unwrap(), count))
    }

    fn entry(slot: Option<i8>, id: &str, count: i32) -> Compound {
        let mut entry = Compound::new();
        if let Some(slot) = slot {
            entry.set("Slot", Tag::Byte(slot));
        }
        entry.set("id", Tag::text(id));
        entry.set("count", Tag::Int(count));
        entry
    }

    fn list_of(entries: Vec<Compound>) -> Tag {
        Tag::List(TagList::compounds(entries))
    }

    fn enchanted(mut entry: Compound) -> Compound {
        let mut levels = Compound::new();
        levels.set("minecraft:sharpness", Tag::Int(5));
        let mut components = Compound::new();
        components.set("minecraft:enchantments", Tag::Compound(levels));
        entry.set("components", Tag::Compound(components));
        entry
    }

    fn player() -> PlayerState {
        let mut player = PlayerState::with_mode("Verdi", GameMode::Survival);
        player.pos = (8.5, 62.0, 10.5);
        player.yaw = 90.0;
        player.pitch = -10.0;
        player.inventory.selected = 3;
        player.inventory.slots[0] = item("minecraft:diamond_sword", 1);
        player.inventory.slots[9] = item("minecraft:cobblestone", 32);
        player
    }

    fn reloaded(store: &PlayerStore, uuid: u128) -> (LoadedPlayer, PlayerState) {
        let loaded = store.load(uuid).unwrap();
        let mut player = PlayerState::with_mode("Verdi", GameMode::Survival);
        restore_player(loaded.saved.as_ref().unwrap(), &mut player);
        (loaded, player)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_file_is_named_after_the_dashed_uuid() {
        let world = TempWorld::new();
        let uuid = 0xd23bae5a_87b5_33af_b008_ff3dacc1166f;
        assert_eq!(
            world.store().path(uuid),
            world
                .0
                .join("players")
                .join("data")
                .join("d23bae5a-87b5-33af-b008-ff3dacc1166f.dat")
        );
        assert_eq!(dashed_uuid(1), "00000000-0000-0000-0000-000000000001");
    }

    #[test]
    fn a_survival_player_survives_the_file() {
        let world = TempWorld::new();
        let store = world.store();
        let uuid = offline_uuid("Verdi");
        let first = store.load(uuid).unwrap();
        assert_eq!(first.state, FileState::Absent);
        assert_eq!(first.saved, None);
        let mut root = first.root;
        write_player(&mut root, uuid, &player());
        store.save(uuid, &root).unwrap();

        let (loaded, back) = reloaded(&store, uuid);
        assert_eq!(loaded.state, FileState::Found);
        assert_eq!(loaded.root, root);
        assert_eq!(back.pos, (8.5, 62.0, 10.5));
        assert_eq!((back.yaw, back.pitch), (90.0, -10.0));
        assert_eq!(back.mode, GameMode::Survival);
        assert_eq!(back.inventory, player().inventory);

        let bytes = uuid.to_be_bytes();
        let ints: Vec<i32> = bytes
            .chunks(4)
            .map(|part| i32::from_be_bytes(part.try_into().unwrap()))
            .collect();
        assert_eq!(root.get("DataVersion"), Some(&Tag::Int(5023)));
        assert_eq!(root.get("UUID"), Some(&Tag::IntArray(ints)));
        assert_eq!(
            root.get("Pos"),
            Some(&Tag::List(TagList::doubles(&[8.5, 62.0, 10.5])))
        );
        assert_eq!(
            root.get("Rotation"),
            Some(&Tag::List(TagList::floats(&[90.0, -10.0])))
        );
        assert_eq!(root.get("playerGameType"), Some(&Tag::Int(0)));
        assert_eq!(root.get("SelectedItemSlot"), Some(&Tag::Int(3)));
        assert_eq!(root.get("Health"), Some(&Tag::Float(20.0)));
        assert_eq!(root.get("foodLevel"), Some(&Tag::Int(20)));
        let inventory = root.get("Inventory").unwrap().as_list().unwrap();
        assert_eq!(inventory.len(), 2);
        let sword = inventory[0].as_compound().unwrap();
        assert_eq!(sword.get("Slot"), Some(&Tag::Byte(0)));
        assert_eq!(sword.get("id"), Some(&Tag::text("minecraft:diamond_sword")));
        assert_eq!(sword.get("count"), Some(&Tag::Int(1)));
        let stone = inventory[1].as_compound().unwrap();
        assert_eq!(stone.get("Slot"), Some(&Tag::Byte(9)));
        assert_eq!(stone.get("count"), Some(&Tag::Int(32)));
        let abilities = root.get("abilities").unwrap().as_compound().unwrap();
        assert_eq!(abilities.get("instabuild"), Some(&Tag::Byte(0)));
        assert_eq!(abilities.get("mayfly"), Some(&Tag::Byte(0)));
        assert_eq!(abilities.get("mayBuild"), Some(&Tag::Byte(1)));
        assert_eq!(abilities.get("walkSpeed"), Some(&Tag::Float(0.1)));
        assert_eq!(root.get("equipment"), None);
    }

    #[test]
    fn creative_flight_is_kept_and_survival_flight_is_not() {
        let mut flying = PlayerState::with_mode("Verdi", GameMode::Creative);
        flying.flying = true;
        let mut root = Compound::new();
        write_player(&mut root, 1, &flying);
        let abilities = root.get("abilities").unwrap().as_compound().unwrap();
        for name in ["flying", "mayfly", "instabuild", "invulnerable"] {
            assert_eq!(abilities.get(name), Some(&Tag::Byte(1)), "{name}");
        }
        let mut back = PlayerState::with_mode("Verdi", GameMode::Survival);
        restore_player(&read_player(&root).unwrap(), &mut back);
        assert_eq!(back.mode, GameMode::Creative);
        assert!(back.flying);

        root.set("playerGameType", Tag::Int(0));
        restore_player(&read_player(&root).unwrap(), &mut back);
        assert_eq!(back.mode, GameMode::Survival);
        assert!(!back.flying);
    }

    #[test]
    fn experience_is_kept_to_the_bit_and_damaged_values_are_repaired() {
        let mut given = Experience::default();
        given.give_points(107);
        let mut root = Compound::new();
        write_player(&mut root, 1, &player());
        write_experience(&mut root, &given);
        assert_eq!(root.get("XpLevel"), Some(&Tag::Int(7)));
        assert_eq!(
            root.get("XpP"),
            Some(&Tag::Float(f32::from_bits(0x3f43_0c31)))
        );
        assert_eq!(root.get("XpTotal"), Some(&Tag::Int(107)));
        let saved = read_player(&root).unwrap();
        assert_eq!(saved.experience.stored(), given.stored());
        assert_eq!(saved.altered, 0);

        root.set("XpLevel", Tag::Int(-3));
        root.set("XpP", Tag::Float(f32::NAN));
        let saved = read_player(&root).unwrap();
        assert_eq!(saved.experience.stored(), (0, 0.0, 107));
        assert_eq!(saved.altered, 1);
        root.set("XpP", Tag::text("plein"));
        assert!(read_player(&root).is_err());
    }

    #[test]
    fn fields_of_other_features_survive_a_rewrite() {
        let mut root = Compound::new();
        let foreign = [
            ("Health", Tag::Float(13.0)),
            ("foodLevel", Tag::Int(7)),
            ("XpLevel", Tag::Int(30)),
            (
                "EnderItems",
                list_of(vec![enchanted(entry(Some(2), "minecraft:bow", 1))]),
            ),
            ("Attributs futurs", Tag::LongArray(vec![1, 2, 3])),
        ];
        for (name, tag) in &foreign {
            root.set(name, tag.clone());
        }
        let mut equipment = Compound::new();
        let helmet = enchanted(entry(None, "minecraft:iron_helmet", 1));
        equipment.set("head", Tag::Compound(helmet.clone()));
        equipment.set("saddle", Tag::Compound(entry(None, "minecraft:saddle", 1)));
        root.set("equipment", Tag::Compound(equipment.clone()));
        let mut abilities = Compound::new();
        abilities.set("flySpeed", Tag::Float(0.2));
        root.set("abilities", Tag::Compound(abilities));

        let mut back = player();
        restore_player(&read_player(&root).unwrap(), &mut back);
        assert_eq!(
            back.menu.armor[0]
                .as_ref()
                .map(|slot| slot.components.clone()),
            sharp(1).map(|slot| slot.components)
        );
        write_player(&mut root, 1, &back);
        for (name, tag) in &foreign {
            assert_eq!(root.get(name), Some(tag), "{name}");
        }
        assert_eq!(
            root.get("equipment")
                .unwrap()
                .as_compound()
                .unwrap()
                .get("head"),
            Some(&Tag::Compound(helmet))
        );
        assert!(
            root.get("equipment")
                .unwrap()
                .as_compound()
                .unwrap()
                .get("saddle")
                .is_some()
        );
        assert_eq!(
            root.get("abilities")
                .unwrap()
                .as_compound()
                .unwrap()
                .get("flySpeed"),
            Some(&Tag::Float(0.2))
        );

        back.menu.armor[0] = None;
        write_player(&mut root, 1, &back);
        assert_eq!(
            root.get("equipment")
                .unwrap()
                .as_compound()
                .unwrap()
                .get("head"),
            None
        );
    }

    fn sharp(count: i32) -> Option<ItemSlot> {
        let ty = component_type_id("minecraft:enchantments").unwrap();
        let mut levels = Compound::new();
        levels.set("minecraft:sharpness", Tag::Int(5));
        let value = component_from_nbt(ty, &Tag::Compound(levels)).unwrap();
        item("minecraft:diamond_sword", count).map(|slot| ItemSlot {
            components: ItemComponents::EMPTY.with(ty, value).unwrap(),
            ..slot
        })
    }

    #[test]
    fn components_of_the_file_follow_the_stack() {
        let mut root = Compound::new();
        write_player(&mut root, 1, &player());
        let sword = enchanted(entry(Some(0), "minecraft:diamond_sword", 1));
        root.set("Inventory", list_of(vec![sword.clone()]));

        let mut back = player();
        restore_player(&read_player(&root).unwrap(), &mut back);
        assert_eq!(back.inventory.slots[0], sharp(1));
        write_player(&mut root, 1, &back);
        assert_eq!(root.get("Inventory"), Some(&list_of(vec![sword])));

        back.inventory.slots[7] = back.inventory.slots[0].take();
        back.inventory.slots[0] = item("minecraft:diamond_sword", 1);
        write_player(&mut root, 1, &back);
        let moved = enchanted(entry(None, "minecraft:diamond_sword", 1));
        let entries = root.get("Inventory").unwrap().as_list().unwrap();
        assert_eq!(entries[0].as_compound().unwrap().get("components"), None);
        assert_eq!(
            entries[1].as_compound().unwrap().get("components"),
            moved.get("components")
        );
    }

    #[test]
    fn fabricated_items_are_stored_as_vanilla_writes_them() {
        let mut motif = Compound::new();
        motif.set("pattern", Tag::text("minecraft:cross"));
        motif.set("color", Tag::text("red"));
        let mut book = Compound::new();
        let mut title = Compound::new();
        title.set("raw", Tag::text("Titre"));
        book.set("title", Tag::Compound(title));
        book.set("author", Tag::text("Verdi"));
        book.set("generation", Tag::Int(1));
        let sherds = ["brick", "angler_pottery_sherd", "brick", "brick"];
        let sherds = sherds.map(|name| format!("minecraft:{name}"));
        let mut entries = Vec::new();
        for (slot, id, component, value) in [
            (0, "leather_boots", "dyed_color", Tag::Int(11_546_150)),
            (
                1,
                "written_book",
                "written_book_content",
                Tag::Compound(book),
            ),
            (2, "shield", "base_color", Tag::text("white")),
            (3, "shield", "banner_patterns", list_of(vec![motif])),
            (
                4,
                "decorated_pot",
                "pot_decorations",
                Tag::List(TagList::texts(sherds.iter().map(String::as_str))),
            ),
            (5, "iron_pickaxe", "damage", Tag::Int(10)),
        ] {
            let mut entry = entry(Some(slot), &format!("minecraft:{id}"), 1);
            let mut components = Compound::new();
            components.set(&format!("minecraft:{component}"), value);
            entry.set("components", Tag::Compound(components));
            entries.push(entry);
        }
        let mut root = Compound::new();
        root.set("DataVersion", Tag::Int(DATA_VERSION));
        root.set("Inventory", list_of(entries.clone()));

        let mut back = player();
        let saved = read_player(&root).unwrap();
        assert_eq!(saved.altered, 0);
        restore_player(&saved, &mut back);
        for slot in &back.inventory.slots[..6] {
            assert_eq!(slot.as_ref().unwrap().components.added().count(), 1);
        }
        write_player(&mut root, 1, &back);
        assert_eq!(root.get("Inventory"), Some(&list_of(entries)));
    }

    #[test]
    fn the_recipe_book_follows_the_vanilla_keys() {
        let mut stored = Compound::new();
        let stick = || Tag::List(TagList::texts(["minecraft:stick"]));
        let ids = ["minecraft:stick", "minecraft:inconnue"];
        stored.set("recipes", Tag::List(TagList::texts(ids)));
        stored.set("toBeDisplayed", stick());
        stored.set("isGuiOpen", Tag::Byte(1));
        stored.set("autreChamp", Tag::Int(3));
        let mut root = Compound::new();
        root.set("DataVersion", Tag::Int(DATA_VERSION));
        root.set("recipeBook", Tag::Compound(stored));

        let saved = read_player(&root).unwrap();
        assert_eq!(saved.altered, 0);
        let mut back = player();
        restore_player(&saved, &mut back);
        write_player(&mut root, 1, &back);
        let stored = root.get("recipeBook").unwrap().as_compound().unwrap();
        assert_eq!(stored.get("recipes"), Some(&stick()));
        assert_eq!(stored.get("toBeDisplayed"), Some(&stick()));
        assert_eq!(stored.get("isGuiOpen"), Some(&Tag::Byte(1)));
        assert_eq!(stored.get("isFilteringCraftable"), Some(&Tag::Byte(0)));
        assert_eq!(stored.get("autreChamp"), Some(&Tag::Int(3)));
        assert_eq!(read_player(&root).unwrap().book, saved.book);

        root.set("recipeBook", Tag::Int(4));
        let broken = read_player(&root).unwrap();
        assert_eq!((broken.altered, broken.book), (1, PlayerBook::default()));
        root.remove("recipeBook");
        let absent = read_player(&root).unwrap();
        assert_eq!((absent.altered, absent.book), (0, PlayerBook::default()));
    }

    #[test]
    fn components_without_a_network_form_travel_with_the_stack() {
        let mut unknown = Compound::new();
        unknown.set("minecraft:futur", Tag::LongArray(vec![1, 2]));
        unknown.set("minecraft:profile", Tag::text("Verdi"));
        unknown.set("minecraft:damage", Tag::text("beaucoup"));
        for custom in [
            None,
            Some("minecraft:custom_data"),
            Some("!minecraft:custom_data"),
        ] {
            let mut stored = unknown.clone();
            if let Some(name) = custom {
                let mut data = Compound::new();
                if !name.starts_with('!') {
                    data.set("cle", Tag::Int(1));
                }
                stored.set(name, Tag::Compound(data));
            }
            stored.set("minecraft:max_damage", Tag::Int(12));
            let mut pick = entry(Some(0), "minecraft:diamond_pickaxe", 1);
            pick.set("components", Tag::Compound(stored.clone()));
            let mut root = Compound::new();
            root.set("DataVersion", Tag::Int(DATA_VERSION));
            root.set("Inventory", list_of(vec![pick]));
            let saved = read_player(&root).unwrap();
            assert_eq!(saved.altered, 0);
            let mut back = player();
            restore_player(&saved, &mut back);
            let pick = back.inventory.slots[0].take().unwrap();
            assert_eq!(pick.components.max_damage(pick.item), 12);
            back.menu.offhand = Some(pick);
            write_player(&mut root, 1, &back);
            let equipment = root.get("equipment").unwrap().as_compound().unwrap();
            let written = equipment.get("offhand").unwrap().as_compound().unwrap();
            assert_eq!(written.get(EXACT_COMPONENTS), None);
            let written = written.get("components").unwrap().as_compound().unwrap();
            assert_eq!(written.len(), stored.len());
            for (name, tag) in stored.iter() {
                assert_eq!(written.get(&name.to_text().unwrap()), Some(tag));
            }
        }
    }

    #[test]
    fn an_exact_patch_from_another_version_is_refused() {
        let glint = component_type_id("minecraft:creative_slot_lock").unwrap();
        let mut before = player();
        before.inventory.slots[0] = item("minecraft:stone", 1).map(|slot| ItemSlot {
            components: ItemComponents::EMPTY.with(glint, Vec::new()).unwrap(),
            ..slot
        });
        let mut root = Compound::new();
        write_player(&mut root, 1, &before);
        assert_eq!(read_player(&root).unwrap().altered, 0);
        let mut entry = root.get("Inventory").unwrap().as_list().unwrap()[0]
            .as_compound()
            .unwrap()
            .clone();
        let mut exact = entry
            .get(EXACT_COMPONENTS)
            .unwrap()
            .as_compound()
            .unwrap()
            .clone();
        exact.set("DataVersion", Tag::Int(DATA_VERSION + 1));
        entry.set(EXACT_COMPONENTS, Tag::Compound(exact));
        root.set("Inventory", list_of(vec![entry]));
        let saved = read_player(&root).unwrap();
        assert_eq!(saved.altered, 1);
        assert_eq!(saved.inventory[0], None);
    }

    #[test]
    fn components_held_in_memory_come_back_to_the_byte() {
        let damage = component_type_id("minecraft:damage").unwrap();
        let name = component_type_id("minecraft:custom_name").unwrap();
        let glint = component_type_id("minecraft:enchantment_glint_override").unwrap();
        let components = ItemComponents::EMPTY
            .with(damage, vec![0x87, 0x00])
            .and_then(|patch| patch.with(name, vec![8, 0, 2, b'V', b'G']))
            .and_then(|patch| patch.excluding(glint))
            .unwrap();
        let sword = |components| {
            Some(ItemSlot {
                item: item_id_of_name("minecraft:diamond_sword").unwrap(),
                count: 1,
                components,
            })
        };
        let mut before = player();
        before.inventory.slots[4] = sword(components.clone());
        before.menu.armor[1] = sword(components.clone());
        before.menu.offhand = sword(components);
        let mut root = Compound::new();
        write_player(&mut root, 1, &before);
        let root = decode_nbt_gzip(&encode_nbt_gzip(&root).unwrap()).unwrap();
        let mut back = player();
        restore_player(&read_player(&root).unwrap(), &mut back);
        assert_eq!(back.inventory, before.inventory);
        assert_eq!(back.menu.armor, before.menu.armor);
        assert_eq!(back.menu.offhand, before.menu.offhand);
    }

    #[test]
    fn unusable_entries_are_emptied_counted_and_copied() {
        let world = TempWorld::new();
        let store = world.store();
        let mut root = Compound::new();
        write_player(&mut root, 1, &player());
        root.set(
            "Inventory",
            list_of(vec![
                entry(Some(0), "minecraft:stone", 1),
                entry(Some(4), "minecraft:inexistant", 1),
                entry(Some(5), "minecraft:stone", 0),
                entry(Some(6), "minecraft:stone", 100),
                entry(Some(7), "minecraft:air", 1),
                entry(Some(100), "minecraft:stone", 1),
                entry(None, "minecraft:stone", 1),
                entry(Some(35), "minecraft:ender_pearl", 64),
            ]),
        );
        store.save(1, &root).unwrap();
        let original = fs::read(store.path(1)).unwrap();
        let (loaded, back) = reloaded(&store, 1);
        assert_eq!(loaded.saved.unwrap().altered, 5);
        assert_eq!(back.inventory.slots[0], item("minecraft:stone", 1));
        assert_eq!(
            back.inventory.slots[35],
            item("minecraft:ender_pearl", 64),
            "une pile trop haute est gardée telle quelle"
        );
        assert_eq!(back.inventory.slots.iter().flatten().count(), 2);
        let mut copy = store.path(1).into_os_string();
        copy.push(".rejete");
        assert_eq!(fs::read(copy).unwrap(), original);
        assert_eq!(fs::read(store.path(1)).unwrap(), original);
    }

    #[test]
    fn odd_values_fall_back_without_losing_the_rest() {
        let mut root = Compound::new();
        let empty = read_player(&root).unwrap();
        assert_eq!(empty.position, None);
        assert_eq!(empty.mode, None);
        assert_eq!(empty.altered, 1, "version absente");

        write_player(&mut root, 1, &player());
        root.set("Dimension", Tag::text("minecraft:the_nether"));
        let nether = read_player(&root).unwrap();
        assert_eq!(nether.position, None);
        assert_eq!(nether.inventory, player().inventory.slots);

        root.set("Dimension", Tag::text(OVERWORLD));
        root.set(
            "Pos",
            Tag::List(TagList::doubles(&[f64::NAN, 0.0, f64::INFINITY])),
        );
        root.set("SelectedItemSlot", Tag::Int(9));
        root.set("playerGameType", Tag::Int(12));
        let odd = read_player(&root).unwrap();
        assert_eq!(odd.position, None);
        assert_eq!(odd.selected, 0);
        assert_eq!(odd.mode, None);

        root.set("Pos", Tag::List(TagList::doubles(&[1e300, -1e300, 0.0])));
        let far = read_player(&root).unwrap();
        assert_eq!(far.position, Some((30_000_000.0, -20_000_000.0, 0.0)));
    }

    #[test]
    fn a_wrong_field_type_makes_the_file_unreadable() {
        for (name, tag) in [
            ("Pos", Tag::Int(1)),
            ("Pos", Tag::List(TagList::doubles(&[1.0, 2.0]))),
            ("Rotation", Tag::text("nord")),
            ("Dimension", Tag::Int(0)),
            ("playerGameType", Tag::text("creative")),
            ("SelectedItemSlot", Tag::text("3")),
            ("Inventory", Tag::Compound(Compound::new())),
            ("abilities", Tag::Int(1)),
            ("equipment", Tag::Int(1)),
        ] {
            let mut root = Compound::new();
            write_player(&mut root, 1, &player());
            root.set(name, tag);
            assert!(
                matches!(read_player(&root), Err(PlayerDataError::Field(field)) if field == name),
                "{name}"
            );
        }
    }

    #[test]
    fn the_previous_file_is_kept_and_used_when_the_current_one_is_broken() {
        let world = TempWorld::new();
        let store = world.store();
        let mut root = Compound::new();
        let mut state = player();
        write_player(&mut root, 1, &state);
        store.save(1, &root).unwrap();
        state.pos = (1.0, 2.0, 3.0);
        write_player(&mut root, 1, &state);
        store.save(1, &root).unwrap();
        assert_eq!(names(&store.dir).len(), 2, "{:?}", names(&store.dir));

        fs::write(store.path(1), b"octets quelconques").unwrap();
        let (_, back) = reloaded(&store, 1);
        assert_eq!(back.pos, (8.5, 62.0, 10.5));
        let mut rejected = store.path(1).into_os_string();
        rejected.push(".rejete");
        assert_eq!(fs::read(&rejected).unwrap(), b"octets quelconques");

        let (_, back) = reloaded(&store, 1);
        assert_eq!(back.pos, (8.5, 62.0, 10.5), "seul le .dat_old reste");
    }

    #[test]
    fn two_broken_files_give_a_new_player_and_stay_on_disk() {
        let world = TempWorld::new();
        let store = world.store();
        fs::create_dir_all(&store.dir).unwrap();
        for round in 0..3 {
            fs::write(store.path(1), format!("courant {round}")).unwrap();
            fs::write(store.old_path(1), format!("ancien {round}")).unwrap();
            let loaded = store.load(1).unwrap();
            assert_eq!(loaded.state, FileState::Rejected);
            assert_eq!(loaded.saved, None);
            store.save(1, &loaded.root).unwrap();
        }
        let rejected: Vec<String> = names(&store.dir)
            .into_iter()
            .filter(|name| name.contains(".rejete"))
            .collect();
        assert_eq!(rejected.len(), 6, "{rejected:?}");
    }

    #[test]
    fn a_path_that_cannot_be_read_is_an_error_not_a_new_player() {
        let world = TempWorld::new();
        let store = world.store();
        fs::create_dir_all(store.path(1)).unwrap();
        assert!(store.load(1).is_err());
        assert!(store.path(1).is_dir());
    }

    #[test]
    fn a_failed_write_leaves_the_current_file_in_place() {
        let world = TempWorld::new();
        let store = world.store();
        let mut root = Compound::new();
        write_player(&mut root, 1, &player());
        store.save(1, &root).unwrap();
        let before = fs::read(store.path(1)).unwrap();
        root.set("trop gros", Tag::ByteArray(vec![0; MAX_NBT_FILE_LEN]));
        assert!(store.save(1, &root).is_err());
        assert_eq!(fs::read(store.path(1)).unwrap(), before);
        assert_eq!(names(&store.dir).len(), 1, "aucun fichier temporaire");
    }
}
