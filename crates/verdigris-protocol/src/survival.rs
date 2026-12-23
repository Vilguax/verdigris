use crate::error::ProtocolError;
use crate::play::{
    BlockPos, DEFAULT_SEA_LEVEL, PlayError, ensure_consumed, overworld_dimension_type_id,
    take_bool, take_var_int,
};
use crate::primitives::{write_f32, write_f64, write_i32, write_i64, write_string};
use crate::text::{Component, write_nbt};
use crate::varint::write_var_int;

pub mod packet_ids {
    pub mod clientbound {
        pub const CHANGE_DIFFICULTY: i32 = 0x0A;
        pub const DAMAGE_EVENT: i32 = 0x19;
        pub const ENTITY_EVENT: i32 = 0x22;
        pub const PLAYER_COMBAT_KILL: i32 = 0x45;
        pub const RESPAWN: i32 = 0x54;
        pub const SET_DEFAULT_SPAWN_POSITION: i32 = 0x63;
        pub const SET_EXPERIENCE: i32 = 0x69;
        pub const SET_HEALTH: i32 = 0x6A;
        pub const SOUND: i32 = 0x77;
        pub const SOUND_ENTITY: i32 = 0x76;
    }

    pub mod serverbound {
        pub const CHANGE_DIFFICULTY: i32 = 0x04;
        pub const CLIENT_COMMAND: i32 = 0x0C;
        pub const CLIENT_TICK_END: i32 = 0x0D;
        pub const LOCK_DIFFICULTY: i32 = 0x1D;
    }
}

pub const OVERWORLD: &str = "minecraft:overworld";

pub const DATA_INDEX_SHARED_FLAGS: u8 = 0;
pub const DATA_INDEX_AIR: u8 = 1;
pub const DATA_INDEX_LIVING_FLAGS: u8 = 8;
pub const DATA_INDEX_HEALTH: u8 = 9;
pub const DATA_INDEX_ABSORPTION: u8 = 17;

pub const SHARED_FLAG_ON_FIRE: u8 = 0x01;
pub const LIVING_FLAG_USING_ITEM: u8 = 0x01;
pub const LIVING_FLAG_OFF_HAND: u8 = 0x02;

pub const ENTITY_EVENT_DEATH: i8 = 3;
pub const ENTITY_EVENT_USE_ITEM_COMPLETE: i8 = 9;
pub const ENTITY_EVENT_GRAZE: i8 = 10;
pub const ENTITY_EVENT_LOVE_HEARTS: i8 = 18;
pub const ENTITY_EVENT_POOF: i8 = 60;
pub const ENTITY_EVENT_DROWN_PARTICLES: i8 = 67;

pub const RELEASE_USE_ITEM: i32 = 6;

pub const CLIENT_COMMAND_PERFORM_RESPAWN: i32 = 0;

pub const RESPAWN_KEEP_NOTHING: i8 = 0;

pub const SOUND_SOURCE_BLOCKS: i32 = 4;
pub const SOUND_SOURCE_HOSTILE: i32 = 5;
pub const SOUND_SOURCE_NEUTRAL: i32 = 6;
pub const SOUND_SOURCE_PLAYERS: i32 = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeathLocation {
    pub dimension: String,
    pub pos: BlockPos,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnInfo {
    pub dimension_type: i32,
    pub dimension: String,
    pub hashed_seed: i64,
    pub game_type: i32,
    pub previous_game_type: Option<i32>,
    pub is_debug: bool,
    pub is_flat: bool,
    pub last_death: Option<DeathLocation>,
    pub portal_cooldown: i32,
    pub sea_level: i32,
}

impl SpawnInfo {
    pub fn overworld(game_type: i32) -> Result<SpawnInfo, PlayError> {
        Ok(SpawnInfo {
            dimension_type: overworld_dimension_type_id()?,
            dimension: OVERWORLD.to_owned(),
            hashed_seed: 0,
            game_type,
            previous_game_type: None,
            is_debug: false,
            is_flat: false,
            last_death: None,
            portal_cooldown: 0,
            sea_level: DEFAULT_SEA_LEVEL,
        })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        write_var_int(self.dimension_type, out);
        write_string(&self.dimension, out);
        write_i64(self.hashed_seed, out);
        write_var_int(self.game_type, out);
        write_var_int(self.previous_game_type.map_or(0, |mode| mode + 1), out);
        out.push(u8::from(self.is_debug));
        out.push(u8::from(self.is_flat));
        out.push(u8::from(self.last_death.is_some()));
        if let Some(death) = &self.last_death {
            write_string(&death.dimension, out);
            write_i64(death.pos.to_long(), out);
        }
        write_var_int(self.portal_cooldown, out);
        write_var_int(self.sea_level, out);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundAt {
    pub event_id: i32,
    pub source: i32,
    pub pos: [f64; 3],
    pub volume: f32,
    pub pitch: f32,
    pub seed: i64,
}

pub fn change_difficulty_payload(difficulty: i32, locked: bool) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(difficulty, &mut payload);
    payload.push(u8::from(locked));
    payload
}

pub fn damage_event_payload(
    entity_id: i32,
    damage_type: i32,
    cause: Option<i32>,
    direct: Option<i32>,
    pos: Option<[f64; 3]>,
) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(entity_id, &mut payload);
    write_var_int(damage_type, &mut payload);
    write_var_int(cause.map_or(0, |id| id.wrapping_add(1)), &mut payload);
    write_var_int(direct.map_or(0, |id| id.wrapping_add(1)), &mut payload);
    payload.push(u8::from(pos.is_some()));
    for value in pos.into_iter().flatten() {
        write_f64(value, &mut payload);
    }
    payload
}

pub fn entity_event_payload(entity_id: i32, event: i8) -> Vec<u8> {
    let mut payload = Vec::new();
    write_i32(entity_id, &mut payload);
    payload.push(event as u8);
    payload
}

pub fn player_combat_kill_payload(player_id: i32, message: &Component) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(player_id, &mut payload);
    write_nbt(&mut payload, message);
    payload
}

pub fn respawn_payload(info: &SpawnInfo, data_to_keep: i8) -> Vec<u8> {
    let mut payload = Vec::new();
    info.write(&mut payload);
    payload.push(data_to_keep as u8);
    payload
}

pub fn set_default_spawn_position_payload(
    dimension: &str,
    pos: BlockPos,
    yaw: f32,
    pitch: f32,
) -> Vec<u8> {
    let mut payload = Vec::new();
    write_string(dimension, &mut payload);
    write_i64(pos.to_long(), &mut payload);
    write_f32(yaw, &mut payload);
    write_f32(pitch, &mut payload);
    payload
}

pub fn set_experience_payload(progress: f32, level: i32, total: i32) -> Vec<u8> {
    let mut payload = Vec::new();
    write_f32(progress, &mut payload);
    write_var_int(level, &mut payload);
    write_var_int(total, &mut payload);
    payload
}

pub fn set_health_payload(health: f32, food: i32, saturation: f32) -> Vec<u8> {
    let mut payload = Vec::new();
    write_f32(health, &mut payload);
    write_var_int(food, &mut payload);
    write_f32(saturation, &mut payload);
    payload
}

pub fn sound_payload(sound: &SoundAt) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(sound.event_id.wrapping_add(1), &mut payload);
    write_var_int(sound.source, &mut payload);
    for value in sound.pos {
        write_i32((value * 8.0) as i32, &mut payload);
    }
    write_f32(sound.volume, &mut payload);
    write_f32(sound.pitch, &mut payload);
    write_i64(sound.seed, &mut payload);
    payload
}

pub fn sound_entity_payload(
    event_id: i32,
    source: i32,
    entity_id: i32,
    [volume, pitch]: [f32; 2],
    seed: i64,
) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(event_id.wrapping_add(1), &mut payload);
    write_var_int(source, &mut payload);
    write_var_int(entity_id, &mut payload);
    write_f32(volume, &mut payload);
    write_f32(pitch, &mut payload);
    write_i64(seed, &mut payload);
    payload
}

fn decode_single_var_int(body: &[u8]) -> Result<i32, ProtocolError> {
    let mut cursor = body;
    let value = take_var_int(&mut cursor)?;
    ensure_consumed(cursor)?;
    Ok(value)
}

pub fn decode_client_command(body: &[u8]) -> Result<i32, ProtocolError> {
    decode_single_var_int(body)
}

pub fn decode_change_difficulty(body: &[u8]) -> Result<i32, ProtocolError> {
    decode_single_var_int(body)
}

pub fn decode_lock_difficulty(body: &[u8]) -> Result<bool, ProtocolError> {
    let mut cursor = body;
    let locked = take_bool(&mut cursor)?;
    ensure_consumed(cursor)?;
    Ok(locked)
}

pub fn decode_client_tick_end(body: &[u8]) -> Result<(), ProtocolError> {
    ensure_consumed(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entitydata::{EntityDataValue, set_entity_data_payload};
    use crate::play::{decode_player_action, login_play_payload};
    use crate::static_registries::{SOUND_EVENT_REGISTRY, static_registry_id};
    use crate::text::{Arg, player_display_name};
    use std::collections::BTreeMap;

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[derive(Debug, PartialEq)]
    enum Nbt {
        Str(Vec<u8>),
        List(Vec<Nbt>),
        Compound(BTreeMap<Vec<u8>, Nbt>),
        IntArray(Vec<u8>),
    }

    fn split<'a>(cursor: &mut &'a [u8], len: usize) -> &'a [u8] {
        let (head, tail) = cursor.split_at(len);
        *cursor = tail;
        head
    }

    fn nbt_string(cursor: &mut &[u8]) -> Vec<u8> {
        let len = split(cursor, 2);
        let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
        split(cursor, len).to_vec()
    }

    fn nbt_len(cursor: &mut &[u8]) -> usize {
        u32::from_be_bytes(split(cursor, 4).try_into().unwrap()) as usize
    }

    fn nbt_value(tag: u8, cursor: &mut &[u8]) -> Nbt {
        match tag {
            0x08 => Nbt::Str(nbt_string(cursor)),
            0x09 => {
                let element = split(cursor, 1)[0];
                let len = nbt_len(cursor);
                Nbt::List((0..len).map(|_| nbt_value(element, cursor)).collect())
            }
            0x0A => {
                let mut entries = BTreeMap::new();
                loop {
                    let tag = split(cursor, 1)[0];
                    if tag == 0 {
                        return Nbt::Compound(entries);
                    }
                    let name = nbt_string(cursor);
                    let value = nbt_value(tag, cursor);
                    assert!(entries.insert(name, value).is_none());
                }
            }
            0x0B => {
                let len = nbt_len(cursor);
                Nbt::IntArray(split(cursor, len * 4).to_vec())
            }
            other => panic!("etiquette NBT {other} inattendue"),
        }
    }

    fn nbt_root(body: &[u8]) -> Nbt {
        let mut cursor = body;
        let tag = split(&mut cursor, 1)[0];
        let value = nbt_value(tag, &mut cursor);
        assert!(cursor.is_empty());
        value
    }

    const COMBAT_KILL: &str = "
        01 0a 09 0004 77697468 0a 00000001
        0a 000b 636c69636b5f6576656e74 08 0006 616374696f6e
        000f 737567676573745f636f6d6d616e64
        08 0007 636f6d6d616e64 000a 2f74656c6c2056696320 00
        08 0009 696e73657274696f6e 0003 566963
        08 0004 74657874 0003 566963
        0a 000b 686f7665725f6576656e74 08 0004 6e616d65 0003 566963
        08 0006 616374696f6e 000b 73686f775f656e74697479
        08 0002 6964 0010 6d696e6563726166743a706c61796572
        0b 0004 75756964 00000004 856459d0 b0613ea5 ad858308 e4425dac 00
        00
        08 0009 7472616e736c617465
        001b 64656174682e66656c6c2e6163636964656e742e67656e65726963
        00";

    #[test]
    fn ids_de_packets_json() {
        assert_eq!(packet_ids::clientbound::CHANGE_DIFFICULTY, 0x0A);
        assert_eq!(packet_ids::clientbound::DAMAGE_EVENT, 0x19);
        assert_eq!(packet_ids::clientbound::ENTITY_EVENT, 0x22);
        assert_eq!(packet_ids::clientbound::PLAYER_COMBAT_KILL, 0x45);
        assert_eq!(packet_ids::clientbound::RESPAWN, 0x54);
        assert_eq!(packet_ids::clientbound::SET_DEFAULT_SPAWN_POSITION, 0x63);
        assert_eq!(packet_ids::clientbound::SET_EXPERIENCE, 0x69);
        assert_eq!(packet_ids::clientbound::SET_HEALTH, 0x6A);
        assert_eq!(packet_ids::clientbound::SOUND, 0x77);
        assert_eq!(packet_ids::serverbound::CHANGE_DIFFICULTY, 0x04);
        assert_eq!(packet_ids::serverbound::CLIENT_COMMAND, 0x0C);
        assert_eq!(packet_ids::serverbound::CLIENT_TICK_END, 0x0D);
        assert_eq!(packet_ids::serverbound::LOCK_DIFFICULTY, 0x1D);
    }

    #[test]
    fn vecteurs_difficulte_sante_experience() {
        assert_eq!(change_difficulty_payload(1, false), hex("0100"));
        assert_eq!(change_difficulty_payload(2, false), hex("0200"));
        assert_eq!(change_difficulty_payload(3, false), hex("0300"));
        assert_eq!(
            set_health_payload(20.0, 20, 5.0),
            hex("41a00000 14 40a00000")
        );
        assert_eq!(
            set_health_payload(9.0, 20, 5.0),
            hex("41100000 14 40a00000")
        );
        assert_eq!(
            set_health_payload(0.0, 20, 5.0),
            hex("00000000 14 40a00000")
        );
        assert_eq!(
            set_health_payload(f32::from_bits(0x4138_0001), 9, 6.0),
            hex("41380001 09 40c00000")
        );
        assert_eq!(set_experience_payload(0.0, 0, 0), hex("00000000 00 00"));
        assert_eq!(set_experience_payload(0.5, 3, 34), hex("3f000000 03 22"));
    }

    #[test]
    fn vecteurs_degats_et_evenements() {
        for (damage_type, expected) in [
            (10, "01 0a 00 00 00"),
            (6, "01 06 00 00 00"),
            (24, "01 18 00 00 00"),
            (31, "01 1f 00 00 00"),
            (22, "01 16 00 00 00"),
            (32, "01 20 00 00 00"),
            (19, "01 13 00 00 00"),
        ] {
            assert_eq!(
                damage_event_payload(1, damage_type, None, None, None),
                hex(expected)
            );
        }
        assert_eq!(
            entity_event_payload(1, ENTITY_EVENT_DEATH),
            hex("0000000103")
        );
        assert_eq!(
            entity_event_payload(1, ENTITY_EVENT_DROWN_PARTICLES),
            hex("0000000143")
        );
        assert_eq!(
            entity_event_payload(1, ENTITY_EVENT_USE_ITEM_COMPLETE),
            hex("0000000109")
        );
        assert_eq!(
            entity_event_payload(1, ENTITY_EVENT_POOF),
            hex("000000013c")
        );
    }

    #[test]
    fn damage_event_porte_cause_et_position() {
        assert_eq!(
            damage_event_payload(1, 34, Some(4), Some(0), Some([1.0, 2.0, -1.0])),
            hex("01 22 05 01 01 3ff0000000000000 4000000000000000 bff0000000000000")
        );
    }

    #[test]
    fn vecteurs_donnees_entite() {
        let byte = |index: u8, value: i8| (index, EntityDataValue::Byte(value));
        let int = |index: u8, value: i32| (index, EntityDataValue::VarInt(value));
        let float = |index: u8, value: f32| (index, EntityDataValue::Float(value));
        for (entries, expected) in [
            (vec![float(DATA_INDEX_HEALTH, 20.0)], "01 09 03 41a00000 ff"),
            (vec![int(DATA_INDEX_AIR, 299)], "01 01 01 ab02 ff"),
            (vec![int(DATA_INDEX_AIR, -1)], "01 01 01 ffffffff0f ff"),
            (
                vec![int(DATA_INDEX_AIR, 0), float(DATA_INDEX_HEALTH, 18.0)],
                "01 01 01 00 09 03 41900000 ff",
            ),
            (
                vec![
                    byte(DATA_INDEX_SHARED_FLAGS, SHARED_FLAG_ON_FIRE as i8),
                    int(DATA_INDEX_AIR, 207),
                ],
                "01 00 00 01 01 01 cf01 ff",
            ),
            (
                vec![byte(DATA_INDEX_SHARED_FLAGS, 0), int(DATA_INDEX_AIR, 298)],
                "01 00 00 00 01 01 aa02 ff",
            ),
            (
                vec![float(DATA_INDEX_ABSORPTION, 1.0)],
                "01 11 03 3f800000 ff",
            ),
            (
                vec![byte(DATA_INDEX_LIVING_FLAGS, LIVING_FLAG_USING_ITEM as i8)],
                "01 08 00 01 ff",
            ),
            (
                vec![byte(
                    DATA_INDEX_LIVING_FLAGS,
                    (LIVING_FLAG_USING_ITEM | LIVING_FLAG_OFF_HAND) as i8,
                )],
                "01 08 00 03 ff",
            ),
        ] {
            assert_eq!(set_entity_data_payload(1, &entries), hex(expected));
        }
    }

    #[test]
    fn vecteur_son_de_blessure() {
        let event_id = static_registry_id(SOUND_EVENT_REGISTRY, "minecraft:entity.player.hurt");
        let sound = SoundAt {
            event_id: event_id.unwrap(),
            source: SOUND_SOURCE_PLAYERS,
            pos: [8.5, 11.0, 8.5],
            volume: 1.0,
            pitch: 1.0,
            seed: 0x0484_0E3A_39E8_569B,
        };
        assert_eq!(
            sound_payload(&sound),
            hex("a50a 07 00000044 00000058 00000044 3f800000 3f800000 04840e3a39e8569b")
        );
        let negative = SoundAt {
            pos: [-0.99, -0.1, -1.0],
            ..sound
        };
        assert_eq!(
            sound_payload(&negative)[3..15],
            hex("fffffff9 00000000 fffffff8")
        );
    }

    #[test]
    fn un_son_attache_a_une_entite() {
        let shear =
            static_registry_id(SOUND_EVENT_REGISTRY, "minecraft:entity.sheep.shear").unwrap();
        let seed = 0xdb25_49dc_c869_a7fd_u64 as i64;
        assert_eq!(
            sound_entity_payload(shear, SOUND_SOURCE_PLAYERS, 36, [1.0; 2], seed),
            hex("a60b 07 24 3f800000 3f800000 db2549dcc869a7fd")
        );
    }

    #[test]
    fn sons_de_survie_dans_le_registre() {
        for (name, id) in [
            ("minecraft:entity.player.hurt", 1316),
            ("minecraft:entity.player.hurt_drown", 1317),
            ("minecraft:entity.player.hurt_on_fire", 1319),
            ("minecraft:entity.player.death", 1315),
            ("minecraft:entity.player.small_fall", 1322),
            ("minecraft:entity.player.big_fall", 1312),
            ("minecraft:entity.player.burp", 1314),
            ("minecraft:entity.generic.eat", 702),
            ("minecraft:entity.generic.drink", 701),
            ("minecraft:entity.generic.burn", 699),
            ("minecraft:entity.generic.extinguish_fire", 704),
            ("minecraft:item.honey_bottle.drink", 844),
        ] {
            assert_eq!(static_registry_id(SOUND_EVENT_REGISTRY, name), Some(id));
        }
    }

    #[test]
    fn vecteur_ecran_de_mort() {
        let expected = hex(COMBAT_KILL);
        assert_eq!(expected.len(), 248);
        let uuid = 0x8564_59d0_b061_3ea5_ad85_8308_e442_5dac;
        let message = Component::translate("death.fell.accident.generic")
            .with(Arg::Comp(Box::new(player_display_name("Vic", uuid))));
        let payload = player_combat_kill_payload(1, &message);
        assert_eq!(payload.len(), expected.len());
        assert_eq!(payload[0], expected[0]);
        assert_eq!(nbt_root(&payload[1..]), nbt_root(&expected[1..]));
    }

    #[test]
    fn vecteur_reapparition() {
        let info = SpawnInfo {
            hashed_seed: 0x1d9f_54d2_9ccd_f9e7,
            is_flat: true,
            last_death: Some(DeathLocation {
                dimension: OVERWORLD.to_owned(),
                pos: BlockPos {
                    x: 8,
                    y: -200,
                    z: 8,
                },
            }),
            sea_level: -63,
            ..SpawnInfo::overworld(0).unwrap()
        };
        let payload = respawn_payload(&info, RESPAWN_KEEP_NOTHING);
        assert_eq!(payload.len(), 69);
        assert_eq!(
            payload,
            hex(
                "00 13 6d696e6563726166743a6f766572776f726c64 1d9f54d29ccdf9e7 00 00 00 01
                 01 13 6d696e6563726166743a6f766572776f726c64 0000020000008f38 00 c1ffffff0f 00"
            )
        );
    }

    #[test]
    fn mode_precedent_decale_de_un() {
        let previous = |mode: Option<i32>| {
            let info = SpawnInfo {
                previous_game_type: mode,
                ..SpawnInfo::overworld(1).unwrap()
            };
            respawn_payload(&info, 0)[30]
        };
        assert_eq!(previous(None), 0);
        assert_eq!(previous(Some(0)), 1);
        assert_eq!(previous(Some(3)), 4);
    }

    #[test]
    fn login_et_respawn_partagent_le_bloc() {
        let mut block = Vec::new();
        SpawnInfo::overworld(0).unwrap().write(&mut block);
        let login = login_play_payload(1, 8, 8, 0, 20).unwrap();
        let end = login.len() - 2;
        assert_eq!(login[end - block.len()..end], block);
        let respawn = respawn_payload(&SpawnInfo::overworld(0).unwrap(), 0);
        assert_eq!(respawn[..block.len()], block);
    }

    #[test]
    fn point_de_reapparition_du_monde() {
        let pos = BlockPos { x: 0, y: -60, z: 0 };
        let mut expected = hex("13 6d696e6563726166743a6f766572776f726c64");
        expected.extend_from_slice(&pos.to_long().to_be_bytes());
        expected.extend_from_slice(&hex("42b40000 00000000"));
        assert_eq!(
            set_default_spawn_position_payload(OVERWORLD, pos, 90.0, 0.0),
            expected
        );
    }

    #[test]
    fn decodage_des_paquets_client() {
        assert_eq!(decode_client_command(&hex("00")), Ok(0));
        assert_eq!(decode_change_difficulty(&hex("02")), Ok(2));
        assert_eq!(decode_lock_difficulty(&hex("01")), Ok(true));
        assert_eq!(decode_lock_difficulty(&hex("00")), Ok(false));
        assert_eq!(decode_client_tick_end(&[]), Ok(()));
        let action = decode_player_action(&hex("06 0000000000000000 00 00")).unwrap();
        assert_eq!(action.action, RELEASE_USE_ITEM);
    }

    #[test]
    fn octets_en_trop_et_corps_courts_refuses() {
        let trailing = Err(ProtocolError::TrailingBytes);
        assert_eq!(decode_client_command(&hex("0000")), trailing);
        assert_eq!(decode_change_difficulty(&hex("0200")), trailing);
        assert_eq!(
            decode_lock_difficulty(&hex("0100")),
            Err(ProtocolError::TrailingBytes)
        );
        assert_eq!(
            decode_client_tick_end(&hex("00")),
            Err(ProtocolError::TrailingBytes)
        );
        let short = Err(ProtocolError::UnexpectedEof);
        assert_eq!(decode_client_command(&[]), short);
        assert_eq!(decode_change_difficulty(&[0x80]), short);
        assert_eq!(
            decode_lock_difficulty(&[]),
            Err(ProtocolError::UnexpectedEof)
        );
    }
}
