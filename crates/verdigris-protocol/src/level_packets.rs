use crate::play::BlockPos;
use crate::primitives::{write_i32, write_i64};
use crate::varint::{write_var_int, write_var_long};

pub const BLOCK_ENTITY_DATA_ID: i32 = 0x06;
pub const ADD_TRANSIENT_BLOCK_ID: i32 = 0x25;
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
    fn negative_sections_keep_their_sign_bits() {
        let payload = section_blocks_update_payload((-1, -4, -2), &[]);
        assert_eq!(
            hex(&payload),
            format!("{:016x}00", -1i64 << 42 | 0x3F_FFFE << 20 | 0xF_FFFC)
        );
    }
}
