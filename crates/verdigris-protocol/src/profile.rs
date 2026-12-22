use crate::primitives::write_string;
use crate::varint::write_var_int;

pub const MAX_PROFILE_PROPERTIES: usize = 16;
const MAX_PROPERTY_NAME_LEN: usize = 64;
const MAX_PROPERTY_VALUE_LEN: usize = 32767;
const MAX_PROPERTY_SIGNATURE_LEN: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileProperty {
    pub name: String,
    pub value: String,
    pub signature: Option<String>,
}

fn fits(text: &str, limit: usize) -> bool {
    text.encode_utf16().count() <= limit
}

impl ProfileProperty {
    pub fn is_sendable(&self) -> bool {
        fits(&self.name, MAX_PROPERTY_NAME_LEN)
            && fits(&self.value, MAX_PROPERTY_VALUE_LEN)
            && self
                .signature
                .as_ref()
                .is_none_or(|signature| fits(signature, MAX_PROPERTY_SIGNATURE_LEN))
    }
}

pub fn write_profile_properties(properties: &[ProfileProperty], out: &mut Vec<u8>) {
    write_var_int(properties.len() as i32, out);
    for property in properties {
        write_string(&property.name, out);
        write_string(&property.value, out);
        out.push(u8::from(property.signature.is_some()));
        if let Some(signature) = &property.signature {
            write_string(signature, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(name: usize, value: usize, signature: Option<usize>) -> ProfileProperty {
        ProfileProperty {
            name: "n".repeat(name),
            value: "v".repeat(value),
            signature: signature.map(|len| "s".repeat(len)),
        }
    }

    #[test]
    fn properties_are_written_with_their_optional_signature() {
        let mut out = Vec::new();
        write_profile_properties(&[property(1, 2, Some(1)), property(1, 0, None)], &mut out);
        assert_eq!(out, b"\x02\x01n\x02vv\x01\x01s\x01n\x00\x00");
        out.clear();
        write_profile_properties(&[], &mut out);
        assert_eq!(out, [0]);
    }

    #[test]
    fn vanilla_limits_apply_to_each_field() {
        assert!(property(64, 32767, Some(1024)).is_sendable());
        assert!(!property(65, 1, None).is_sendable());
        assert!(!property(1, 32768, None).is_sendable());
        assert!(!property(1, 1, Some(1025)).is_sendable());
    }
}
