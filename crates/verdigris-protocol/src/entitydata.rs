use crate::play::{BlockPos, ItemStack, write_item_stack};
use crate::primitives::write_i64;
use crate::varint::write_var_int;

pub const ENTITY_DATA_TERMINATOR: u8 = 0xFF;

pub const SERIALIZER_BYTE: u8 = 0;
pub const SERIALIZER_INT: u8 = 1;
pub const SERIALIZER_FLOAT: u8 = 3;
pub const SERIALIZER_ITEM_STACK: u8 = 7;
pub const SERIALIZER_BOOLEAN: u8 = 8;
pub const SERIALIZER_BLOCK_POS: u8 = 10;
pub const SERIALIZER_POSE: u8 = 20;
pub const SERIALIZER_COW_VARIANT: u8 = 23;
pub const SERIALIZER_COW_SOUND_VARIANT: u8 = 24;
pub const SERIALIZER_PIG_VARIANT: u8 = 28;
pub const SERIALIZER_PIG_SOUND_VARIANT: u8 = 29;
pub const SERIALIZER_CHICKEN_VARIANT: u8 = 30;
pub const SERIALIZER_CHICKEN_SOUND_VARIANT: u8 = 31;
pub const SERIALIZER_HUMANOID_ARM: u8 = 42;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Pose {
    Standing = 0,
    Crouching = 5,
    Dying = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HumanoidArm {
    Left = 0,
    Right = 1,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntityDataValue {
    Byte(i8),
    VarInt(i32),
    Float(f32),
    Bool(bool),
    Pose(Pose),
    HumanoidArm(HumanoidArm),
    BlockPos(BlockPos),
    Registered { serializer: u8, id: i32 },
}

impl EntityDataValue {
    pub fn serializer_id(&self) -> u8 {
        match self {
            EntityDataValue::Byte(_) => SERIALIZER_BYTE,
            EntityDataValue::VarInt(_) => SERIALIZER_INT,
            EntityDataValue::Float(_) => SERIALIZER_FLOAT,
            EntityDataValue::Bool(_) => SERIALIZER_BOOLEAN,
            EntityDataValue::Pose(_) => SERIALIZER_POSE,
            EntityDataValue::HumanoidArm(_) => SERIALIZER_HUMANOID_ARM,
            EntityDataValue::BlockPos(_) => SERIALIZER_BLOCK_POS,
            EntityDataValue::Registered { serializer, .. } => *serializer,
        }
    }

    pub fn write_value(&self, buf: &mut Vec<u8>) {
        match self {
            EntityDataValue::Byte(value) => buf.push(*value as u8),
            EntityDataValue::VarInt(value) => write_var_int(*value, buf),
            EntityDataValue::Float(value) => buf.extend_from_slice(&value.to_be_bytes()),
            EntityDataValue::Bool(value) => buf.push(u8::from(*value)),
            EntityDataValue::Pose(pose) => write_var_int(*pose as i32, buf),
            EntityDataValue::HumanoidArm(arm) => write_var_int(*arm as i32, buf),
            EntityDataValue::BlockPos(pos) => write_i64(pos.to_long(), buf),
            EntityDataValue::Registered { id, .. } => write_var_int(*id, buf),
        }
    }
}

pub fn append_entity_data_entries(buf: &mut Vec<u8>, entries: &[(u8, EntityDataValue)]) {
    for (index, value) in entries {
        buf.push(*index);
        buf.push(value.serializer_id());
        value.write_value(buf);
    }
}

pub fn write_set_entity_data(buf: &mut Vec<u8>, entity_id: i32, entries: &[(u8, EntityDataValue)]) {
    write_var_int(entity_id, buf);
    append_entity_data_entries(buf, entries);
    buf.push(ENTITY_DATA_TERMINATOR);
}

pub fn set_entity_data_payload(entity_id: i32, entries: &[(u8, EntityDataValue)]) -> Vec<u8> {
    let mut payload = Vec::new();
    write_set_entity_data(&mut payload, entity_id, entries);
    payload
}

pub const ITEM_ENTITY_STACK_INDEX: u8 = 8;

pub fn item_entity_data_payload(entity_id: i32, stack: &ItemStack) -> Vec<u8> {
    let mut payload = Vec::new();
    write_var_int(entity_id, &mut payload);
    payload.push(ITEM_ENTITY_STACK_INDEX);
    payload.push(SERIALIZER_ITEM_STACK);
    write_item_stack(stack, &mut payload);
    payload.push(ENTITY_DATA_TERMINATOR);
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::ItemComponents;

    fn value_bytes(value: EntityDataValue) -> Vec<u8> {
        let mut buf = Vec::new();
        value.write_value(&mut buf);
        buf
    }

    #[test]
    fn serializer_ids_match_report() {
        assert_eq!(EntityDataValue::Byte(0).serializer_id(), 0);
        assert_eq!(EntityDataValue::VarInt(0).serializer_id(), 1);
        assert_eq!(EntityDataValue::Float(0.0).serializer_id(), 3);
        assert_eq!(EntityDataValue::Bool(false).serializer_id(), 8);
        assert_eq!(EntityDataValue::Pose(Pose::Standing).serializer_id(), 20);
        assert_eq!(
            EntityDataValue::HumanoidArm(HumanoidArm::Left).serializer_id(),
            42
        );
        let start = BlockPos { x: 5, y: 67, z: 5 };
        assert_eq!(EntityDataValue::BlockPos(start).serializer_id(), 10);
    }

    #[test]
    fn byte_value_is_single_octet() {
        assert_eq!(value_bytes(EntityDataValue::Byte(0x7F)), vec![0x7F]);
        assert_eq!(value_bytes(EntityDataValue::Byte(0x02)), vec![0x02]);
        assert_eq!(value_bytes(EntityDataValue::Byte(-1)), vec![0xFF]);
    }

    #[test]
    fn var_int_value_round_trips() {
        assert_eq!(value_bytes(EntityDataValue::VarInt(300)), vec![0xAC, 0x02]);
    }

    #[test]
    fn float_value_is_big_endian() {
        assert_eq!(
            value_bytes(EntityDataValue::Float(20.0)),
            vec![0x41, 0xA0, 0x00, 0x00]
        );
    }

    #[test]
    fn bool_value_is_single_octet() {
        assert_eq!(value_bytes(EntityDataValue::Bool(true)), vec![0x01]);
        assert_eq!(value_bytes(EntityDataValue::Bool(false)), vec![0x00]);
    }

    #[test]
    fn pose_value_is_var_int_of_ordinal() {
        assert_eq!(
            value_bytes(EntityDataValue::Pose(Pose::Crouching)),
            vec![0x05]
        );
        assert_eq!(
            value_bytes(EntityDataValue::Pose(Pose::Standing)),
            vec![0x00]
        );
    }

    #[test]
    fn humanoid_arm_value_is_var_int_of_ordinal() {
        assert_eq!(
            value_bytes(EntityDataValue::HumanoidArm(HumanoidArm::Left)),
            vec![0x00]
        );
        assert_eq!(
            value_bytes(EntityDataValue::HumanoidArm(HumanoidArm::Right)),
            vec![0x01]
        );
    }

    #[test]
    fn flags_and_pose_entries_with_terminator() {
        let mut buf = Vec::new();
        append_entity_data_entries(
            &mut buf,
            &[
                (0, EntityDataValue::Byte(0x02)),
                (6, EntityDataValue::Pose(Pose::Crouching)),
            ],
        );
        buf.push(ENTITY_DATA_TERMINATOR);
        assert_eq!(buf, vec![0x00, 0x00, 0x02, 0x06, 0x14, 0x05, 0xFF]);
    }

    #[test]
    fn health_entry_bytes() {
        let mut buf = Vec::new();
        append_entity_data_entries(&mut buf, &[(9, EntityDataValue::Float(20.0))]);
        assert_eq!(buf, vec![0x09, 0x03, 0x41, 0xA0, 0x00, 0x00]);
    }

    #[test]
    fn skin_entry_bytes() {
        let mut buf = Vec::new();
        append_entity_data_entries(&mut buf, &[(16, EntityDataValue::Byte(0x7F))]);
        assert_eq!(buf, vec![0x10, 0x00, 0x7F]);
    }

    #[test]
    fn left_arm_entry_bytes() {
        let mut buf = Vec::new();
        append_entity_data_entries(
            &mut buf,
            &[(15, EntityDataValue::HumanoidArm(HumanoidArm::Left))],
        );
        assert_eq!(buf, vec![0x0F, 0x2A, 0x00]);
    }

    #[test]
    fn set_entity_data_payload_prefixes_id_and_terminates() {
        let payload = set_entity_data_payload(5, &[(9, EntityDataValue::Float(20.0))]);
        assert_eq!(
            payload,
            vec![0x05, 0x09, 0x03, 0x41, 0xA0, 0x00, 0x00, 0xFF]
        );
    }

    #[test]
    fn item_entity_data_matches_capture() {
        assert_eq!(
            item_entity_data_payload(0x7D, &ItemStack::new(1, 1)),
            vec![0x7D, 0x08, 0x07, 0x01, 0x01, 0x00, 0x00, 0xFF]
        );
    }

    #[test]
    fn item_entity_data_carries_components() {
        let worn = ItemStack::with_components(1, 1, ItemComponents::EMPTY.with_damage(5));
        assert_eq!(
            item_entity_data_payload(0x7D, &worn),
            vec![0x7D, 0x08, 0x07, 0x01, 0x01, 0x01, 0x00, 0x03, 0x05, 0xFF]
        );
    }
}
