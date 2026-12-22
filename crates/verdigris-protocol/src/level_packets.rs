use crate::play::BlockPos;
use crate::primitives::{write_f32, write_f64, write_i32, write_i64};
use crate::varint::{write_var_int, write_var_long};

pub const BLOCK_ENTITY_DATA_ID: i32 = 0x06;
pub const ADD_TRANSIENT_BLOCK_ID: i32 = 0x25;
pub const EXPLODE_ID: i32 = 0x24;
pub const LEVEL_EVENT_ID: i32 = 0x2F;
pub const SECTION_BLOCKS_UPDATE_ID: i32 = 0x56;

pub fn level_event_payload(kind: i32, pos: BlockPos, data: i32) -> Vec<u8> {
    let mut payload = Vec::new();
    write_i32(kind, &mut payload);
    write_i64(pos.to_long(), &mut payload);
    write_i32(data, &mut payload);
    payload.push(0);
    payload
}

pub fn block_entity_data_payload(pos: BlockPos, kind: i32, tag: &[u8]) -> Vec<u8> {
    let mut payload = Vec::new();
    write_i64(pos.to_long(), &mut payload);
    write_var_int(kind, &mut payload);
    payload.extend_from_slice(tag);
    payload
}

const EXPLOSION_PARTICLE: i32 = 30;
const CRATER_PARTICLE: i32 = 29;
const POOF: i32 = 0x45;
const SMOKE: i32 = 0x48;
const EXPLODE_SOUND: i32 = 703;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Explosion {
    pub center: [f64; 3],
    pub power: f32,
    pub cells: i32,
    pub crater: bool,
}

pub fn explode_payload(explosion: &Explosion, push: Option<[f64; 3]>) -> Vec<u8> {
    let mut payload = Vec::new();
    for part in explosion.center {
        write_f64(part, &mut payload);
    }
    write_f32(explosion.power, &mut payload);
    write_i32(explosion.cells, &mut payload);
    payload.push(u8::from(push.is_some()));
    for part in push.into_iter().flatten() {
        write_f64(part, &mut payload);
    }
    let particle = if explosion.crater {
        CRATER_PARTICLE
    } else {
        EXPLOSION_PARTICLE
    };
    write_var_int(particle, &mut payload);
    write_var_int(EXPLODE_SOUND + 1, &mut payload);
    let puffs = [(POOF, 0.5), (SMOKE, 1.0)];
    write_var_int(puffs.len() as i32, &mut payload);
    for (puff, scale) in puffs {
        write_var_int(puff, &mut payload);
        write_f32(scale, &mut payload);
        write_f32(1.0, &mut payload);
        write_var_int(1, &mut payload);
    }
    payload.push(1);
    payload
}

pub fn section_blocks_update_payload(section: (i32, i32, i32), blocks: &[(u16, u16)]) -> Vec<u8> {
    let (x, y, z) = section;
    let packed = (i64::from(x) & 0x3F_FFFF) << 42
        | (i64::from(z) & 0x3F_FFFF) << 20
        | (i64::from(y) & 0xF_FFFF);
    let mut payload = Vec::new();
    write_i64(packed, &mut payload);
    write_var_int(blocks.len() as i32, &mut payload);
    for &(local, state) in blocks {
        write_var_long(i64::from(state) << 12 | i64::from(local), &mut payload);
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::default_state_of_name;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn solidified_lava_matches_the_official_bytes() {
        let pos = BlockPos { x: 8, y: 64, z: 9 };
        assert_eq!(
            hex(&level_event_payload(1501, pos, 0)),
            "000005dd00000200000090400000000000"
        );
    }

    #[test]
    fn a_section_of_changes_matches_the_official_bytes() {
        let state = |name| default_state_of_name(name).unwrap() as u16;
        let blocks = [
            (0x572, state("minecraft:sand")),
            (0x570, state("minecraft:torch")),
        ];
        assert_eq!(
            hex(&section_blocks_update_payload((0, 4, 0), &blocks)),
            "000000000000000402f2aa1ef0cacf09"
        );
    }

    #[test]
    fn an_explosion_matches_the_official_bytes() {
        let explosion = Explosion {
            center: [0x40210146b4d1687a, 0x405003eb85200000, 0x402129ac76d5a189]
                .map(f64::from_bits),
            power: 4.0,
            cells: 557,
            crater: true,
        };
        assert_eq!(
            hex(&explode_payload(&explosion, None)),
            "40210146b4d1687a405003eb85200000402129ac76d5a189408000000000022d001dc00502\
             453f0000003f80000001483f8000003f8000000101"
        );
        let pushed = explode_payload(&explosion, Some([1.0, 0.0, -2.0]));
        assert_eq!(pushed.len(), explode_payload(&explosion, None).len() + 24);
        assert_eq!(pushed[32], 1);
    }

    #[test]
    fn negative_sections_keep_their_sign_bits() {
        let payload = section_blocks_update_payload((-1, -4, -2), &[]);
        assert_eq!(
            hex(&payload),
            format!("{:016x}00", -1i64 << 42 | 0x3F_FFFE << 20 | 0xF_FFFC)
        );
    }
}
