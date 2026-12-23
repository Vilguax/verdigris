use crate::combat_tables::Operation;
use crate::error::ProtocolError;
use crate::play::{BlockPos, ensure_consumed, take_var_int};
use crate::primitives::{write_f32, write_f64, write_i32, write_i64, write_string};
use crate::varint::write_var_int;

pub mod packet_ids {
    pub mod clientbound {
        pub const ANIMATE: i32 = 0x02;
        pub const COOLDOWN: i32 = 0x16;
        pub const HURT_ANIMATION: i32 = 0x2B;
        pub const LEVEL_EVENT: i32 = 0x2F;
        pub const LEVEL_PARTICLES: i32 = 0x30;
        pub const PLAYER_COMBAT_END: i32 = 0x43;
        pub const PLAYER_COMBAT_ENTER: i32 = 0x44;
        pub const UPDATE_ATTRIBUTES: i32 = 0x86;
    }

    pub mod serverbound {
        pub const ATTACK: i32 = 0x01;
    }
}

pub const ANIMATE_CRITICAL: u8 = 1;
pub const ANIMATE_MAGIC_CRITICAL: u8 = 2;

pub const ENTITY_EVENT_KINETIC_HIT: i8 = 2;

pub const LEVEL_EVENT_SMASH: i32 = 2013;

pub const STAB: i32 = 8;

pub const PARTICLE_DAMAGE_INDICATOR: i32 = 14;
pub const PARTICLE_GROWTH: i32 = 53;
pub const PARTICLE_GROWTH_HALTED: i32 = 60;
pub const PARTICLE_GROWTH_RESUMED: i32 = 61;
pub const PARTICLE_SWEEP_ATTACK: i32 = 77;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleBurst {
    pub particle: i32,
    pub pos: [f64; 3],
    pub spread: [f32; 3],
    pub speed: f32,
    pub count: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttributeModifier {
    pub id: String,
    pub amount: f64,
    pub operation: Operation,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttributeSnapshot {
    pub attribute: i32,
    pub base: f64,
    pub modifiers: Vec<AttributeModifier>,
}

pub fn animate_payload(entity_id: i32, action: u8) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(entity_id, &mut payload);
    payload.push(action);
    payload
}

pub fn cooldown_payload(group: &str, ticks: i32) -> Vec<u8> {
    let mut payload = Vec::new();
    write_string(group, &mut payload);
    write_var_int(ticks, &mut payload);
    payload
}

pub fn hurt_animation_payload(entity_id: i32, yaw: f32) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(entity_id, &mut payload);
    write_f32(yaw, &mut payload);
    payload
}

pub fn level_event_payload(event: i32, pos: BlockPos, data: i32, global: bool) -> Vec<u8> {
    let mut payload = Vec::new();
    write_i32(event, &mut payload);
    write_i64(pos.to_long(), &mut payload);
    write_i32(data, &mut payload);
    payload.push(u8::from(global));
    payload
}

pub fn level_particles_payload(burst: &ParticleBurst) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(burst.particle, &mut payload);
    payload.extend([0, 0]);
    for value in burst.pos {
        write_f64(value, &mut payload);
    }
    for value in burst.spread {
        write_f32(value, &mut payload);
    }
    for _ in 0..3 {
        write_f32(burst.speed, &mut payload);
    }
    write_var_int(burst.count, &mut payload);
    write_var_int(0, &mut payload);
    payload
}

pub fn player_combat_end_payload(duration: i32) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(duration, &mut payload);
    payload
}

pub fn update_attributes_payload(entity_id: i32, attributes: &[AttributeSnapshot]) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(entity_id, &mut payload);
    write_var_int(attributes.len() as i32, &mut payload);
    for entry in attributes {
        write_var_int(entry.attribute, &mut payload);
        write_f64(entry.base, &mut payload);
        write_var_int(entry.modifiers.len() as i32, &mut payload);
        for modifier in &entry.modifiers {
            write_string(&modifier.id, &mut payload);
            write_f64(modifier.amount, &mut payload);
            write_var_int(modifier.operation.id(), &mut payload);
        }
    }
    payload
}

pub fn decode_attack(body: &[u8]) -> Result<i32, ProtocolError> {
    let mut cursor = body;
    let target = take_var_int(&mut cursor)?;
    ensure_consumed(cursor)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::static_registries::{ATTRIBUTE_REGISTRY, static_registry_id};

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

    #[test]
    fn paquets_courts() {
        assert_eq!(animate_payload(23205, ANIMATE_CRITICAL), hex("a5b501 01"));
        assert_eq!(
            cooldown_payload("minecraft:shield", 100),
            hex("10 6d696e6563726166743a736869656c64 64")
        );
        assert_eq!(
            hurt_animation_payload(22953, 90.00001),
            hex("a9b301 42b40001")
        );
        assert_eq!(player_combat_end_payload(300), hex("ac02"));
        assert_eq!(
            level_event_payload(
                LEVEL_EVENT_SMASH,
                BlockPos { x: 5, y: 64, z: 5 },
                750,
                false
            ),
            hex("000007dd 0000014000005040 000002ee 00")
        );
    }

    #[test]
    fn particules_du_coup() {
        assert_eq!(
            level_particles_payload(&ParticleBurst {
                particle: PARTICLE_DAMAGE_INDICATOR,
                pos: [0.5, 64.89999997615814, 2.5],
                spread: [0.1, 0.0, 0.1],
                speed: 0.2,
                count: 3,
            }),
            hex("0e 00 00 3fe0000000000000 4050399999800000 4004000000000000
                 3dcccccd 00000000 3dcccccd 3e4ccccd 3e4ccccd 3e4ccccd 03 00")
        );
        assert_eq!(
            level_particles_payload(&ParticleBurst {
                particle: PARTICLE_SWEEP_ATTACK,
                pos: [0.5, 64.0, 1.5],
                spread: [-0.0, 0.0, 1.0],
                speed: 0.0,
                count: 0,
            }),
            hex("4d 00 00 3fe0000000000000 4050000000000000 3ff8000000000000
                 80000000 00000000 3f800000 00000000 00000000 00000000 00 00")
        );
    }

    #[test]
    fn attributs_envoyes() {
        let attribute = static_registry_id(ATTRIBUTE_REGISTRY, "minecraft:movement_speed").unwrap();
        let snapshot = AttributeSnapshot {
            attribute,
            base: 0.10000000149011612,
            modifiers: vec![AttributeModifier {
                id: "minecraft:sprinting".to_owned(),
                amount: 0.30000001192092896,
                operation: Operation::AddMultipliedTotal,
            }],
        };
        let mut expected = hex("07 01");
        expected.push(attribute as u8);
        expected.extend(hex("3fb99999a0000000 01 13"));
        expected.extend(b"minecraft:sprinting");
        expected.extend(hex("3fd3333340000000 02"));
        assert_eq!(update_attributes_payload(7, &[snapshot]), expected);
    }

    #[test]
    fn attaque_recue() {
        assert_eq!(decode_attack(&[0xA9, 0xB3, 0x01]), Ok(22953));
        assert_eq!(
            decode_attack(&[0x05, 0x00]),
            Err(ProtocolError::TrailingBytes)
        );
        assert!(decode_attack(&[]).is_err());
    }
}
