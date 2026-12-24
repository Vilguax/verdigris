use crate::error::ProtocolError;
use crate::play::decode_bounded_string;
use crate::primitives::{write_f64, write_i32, write_i64, write_string};
use crate::text::{Component, write_nbt};
use crate::varint::{read_var_int, write_var_int};

pub const DISGUISED_CHAT: i32 = 0x21;
pub const PLAYER_LOOK_AT: i32 = 0x48;
pub const PLAY_PING_REQUEST: i32 = 0x26;
pub const PLAY_PONG_RESPONSE: i32 = 0x3F;

pub const ENTITY_EVENT_PERMISSION_BASE: u8 = 24;
pub const MAX_PERMISSION_LEVEL: u8 = 4;

pub const CHAT_TYPE_EMOTE_HOLDER: i32 = 2;
pub const CHAT_TYPE_MSG_INCOMING_HOLDER: i32 = 3;
pub const CHAT_TYPE_MSG_OUTGOING_HOLDER: i32 = 4;
pub const CHAT_TYPE_SAY_HOLDER: i32 = 5;

pub const MAX_SUGGESTION_LEN_DEFAULT: usize = 256;
pub const MAX_SUGGESTION_LEN_OP: usize = 32500;

const FEET: i32 = 0;
const EYES: i32 = 1;

pub fn entity_event_permission_payload(entity_id: i32, level: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    write_i32(entity_id, &mut out);
    out.push(ENTITY_EVENT_PERMISSION_BASE + level.min(MAX_PERMISSION_LEVEL));
    out
}

pub fn decode_command_suggestion(body: &[u8]) -> Result<(i32, String), ProtocolError> {
    let (id, read) = read_var_int(body)?.ok_or(ProtocolError::UnexpectedEof)?;
    let (text, taken) = decode_bounded_string(&body[read..], crate::MAX_STRING_LEN)?;
    if read + taken != body.len() {
        return Err(ProtocolError::TrailingBytes);
    }
    Ok((id, text))
}

#[derive(Debug, Clone, Copy)]
pub struct Bound<'a> {
    pub chat_type: i32,
    pub name: &'a Component,
    pub target: Option<&'a Component>,
}

fn write_optional(out: &mut Vec<u8>, component: Option<&Component>) {
    out.push(u8::from(component.is_some()));
    if let Some(component) = component {
        write_nbt(out, component);
    }
}

impl Bound<'_> {
    fn write(&self, out: &mut Vec<u8>) {
        write_var_int(self.chat_type, out);
        write_nbt(out, self.name);
        write_optional(out, self.target);
    }
}

pub fn disguised_chat_payload(message: &Component, bound: &Bound) -> Vec<u8> {
    let mut out = Vec::new();
    write_nbt(&mut out, message);
    bound.write(&mut out);
    out
}

#[derive(Debug, Clone, Copy)]
pub struct Speech<'a> {
    pub sender: u128,
    pub typed: &'a str,
    pub shown: Option<&'a Component>,
    pub timestamp: i64,
    pub salt: i64,
}

impl Speech<'_> {
    pub fn write(&self, bound: &Bound, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.sender.to_be_bytes());
        write_var_int(0, out);
        out.push(0);
        write_string(self.typed, out);
        write_i64(self.timestamp, out);
        write_i64(self.salt, out);
        write_var_int(0, out);
        write_optional(out, self.shown);
        write_var_int(0, out);
        bound.write(out);
    }
}

pub fn look_at_payload(point: [f64; 3], entity: Option<(i32, bool)>) -> Vec<u8> {
    let mut out = Vec::new();
    write_var_int(FEET, &mut out);
    for value in point {
        write_f64(value, &mut out);
    }
    out.push(u8::from(entity.is_some()));
    if let Some((id, eyes)) = entity {
        write_var_int(id, &mut out);
        write_var_int(if eyes { EYES } else { FEET }, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_event_permission_bytes() {
        assert_eq!(
            entity_event_permission_payload(7, 0),
            vec![0x00, 0x00, 0x00, 0x07, 24]
        );
        assert_eq!(
            entity_event_permission_payload(7, 4),
            vec![0x00, 0x00, 0x00, 0x07, 28]
        );
    }

    #[test]
    fn decode_command_suggestion_reads_id_and_text() {
        let mut body = Vec::new();
        write_var_int(5, &mut body);
        write_string("gamemode ", &mut body);
        assert_eq!(
            decode_command_suggestion(&body).unwrap(),
            (5, "gamemode ".to_owned())
        );
        body.push(0);
        assert_eq!(
            decode_command_suggestion(&body),
            Err(ProtocolError::TrailingBytes)
        );
    }

    #[test]
    fn a_disguised_message_names_its_type_and_its_people() {
        let (name, target) = (Component::text("A"), Component::text("B"));
        let bound = Bound {
            chat_type: CHAT_TYPE_MSG_OUTGOING_HOLDER,
            name: &name,
            target: Some(&target),
        };
        let payload = disguised_chat_payload(&Component::text("yo"), &bound);
        assert_eq!(payload, b"\x08\0\x02yo\x04\x08\0\x01A\x01\x08\0\x01B");
    }

    #[test]
    fn a_look_at_an_entity_carries_its_anchor() {
        let place = look_at_payload([1.0, 0.0, 0.0], None);
        assert_eq!(place.len(), 26);
        assert_eq!((place[0], place[1], place[25]), (0, 0x3f, 0));
        let entity = look_at_payload([1.0, 0.0, 0.0], Some((3, false)));
        assert_eq!(entity[25..], [1, 3, 0]);
    }
}
