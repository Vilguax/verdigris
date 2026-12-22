use crate::error::ProtocolError;
use crate::play::take_u8;

pub const NBT_QUOTA: usize = 2 * 1024 * 1024;
pub const NBT_MAX_DEPTH: usize = 512;

pub const TAG_END: u8 = 0;
pub const TAG_STRING: u8 = 8;
pub const TAG_LIST: u8 = 9;
pub const TAG_COMPOUND: u8 = 10;

struct Budget {
    left: usize,
}

impl Budget {
    fn spend(&mut self, bytes: usize) -> Result<(), ProtocolError> {
        self.left = self
            .left
            .checked_sub(bytes)
            .ok_or(ProtocolError::NbtTooLarge)?;
        Ok(())
    }
}

fn take<'a>(cursor: &mut &'a [u8], count: usize) -> Result<&'a [u8], ProtocolError> {
    if cursor.len() < count {
        return Err(ProtocolError::UnexpectedEof);
    }
    let (head, rest) = cursor.split_at(count);
    *cursor = rest;
    Ok(head)
}

fn take_len(cursor: &mut &[u8]) -> Result<usize, ProtocolError> {
    let bytes = take(cursor, 4)?;
    let len = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    usize::try_from(len).map_err(|_| ProtocolError::PrefixedArrayLengthNegative)
}

fn modified_utf8_units(bytes: &[u8]) -> Result<usize, ProtocolError> {
    let continuation = |index: usize| {
        bytes
            .get(index)
            .is_some_and(|&byte| byte & 0xC0 == 0x80)
            .then_some(())
            .ok_or(ProtocolError::InvalidUtf8)
    };
    let mut index = 0;
    let mut units = 0;
    while let Some(&byte) = bytes.get(index) {
        index += match byte >> 4 {
            0..=7 => 1,
            12 | 13 => {
                continuation(index + 1)?;
                2
            }
            14 => {
                continuation(index + 1)?;
                continuation(index + 2)?;
                3
            }
            _ => return Err(ProtocolError::InvalidUtf8),
        };
        units += 1;
    }
    Ok(units)
}

fn skip_text(cursor: &mut &[u8], header: usize, budget: &mut Budget) -> Result<(), ProtocolError> {
    let len = take(cursor, 2)?;
    let bytes = take(cursor, u16::from_be_bytes([len[0], len[1]]) as usize)?;
    budget.spend(header + 2 * modified_utf8_units(bytes)?)
}

fn skip_array(cursor: &mut &[u8], width: usize, budget: &mut Budget) -> Result<(), ProtocolError> {
    let len = take_len(cursor)?;
    let size = len
        .checked_mul(width)
        .ok_or(ProtocolError::PrefixedArrayTooLong)?;
    budget.spend(24usize.saturating_add(size))?;
    take(cursor, size)?;
    Ok(())
}

fn skip_payload(
    cursor: &mut &[u8],
    tag: u8,
    depth: usize,
    budget: &mut Budget,
) -> Result<(), ProtocolError> {
    let (width, cost) = match tag {
        1 => (1, 9),
        2 => (2, 10),
        3 | 5 => (4, 12),
        4 | 6 => (8, 16),
        7 => return skip_array(cursor, 1, budget),
        TAG_STRING => return skip_text(cursor, 36, budget),
        TAG_LIST => return skip_list(cursor, depth + 1, budget),
        TAG_COMPOUND => return skip_compound(cursor, depth + 1, budget),
        11 => return skip_array(cursor, 4, budget),
        12 => return skip_array(cursor, 8, budget),
        _ => return Err(ProtocolError::InvalidNbt),
    };
    budget.spend(cost)?;
    take(cursor, width)?;
    Ok(())
}

fn skip_list(cursor: &mut &[u8], depth: usize, budget: &mut Budget) -> Result<(), ProtocolError> {
    if depth > NBT_MAX_DEPTH {
        return Err(ProtocolError::NestingTooDeep);
    }
    let element = take_u8(cursor)?;
    let len = take_len(cursor)?;
    budget.spend(36usize.saturating_add(len.saturating_mul(4)))?;
    for _ in 0..len {
        skip_payload(cursor, element, depth, budget)?;
    }
    Ok(())
}

fn skip_compound(
    cursor: &mut &[u8],
    depth: usize,
    budget: &mut Budget,
) -> Result<(), ProtocolError> {
    if depth > NBT_MAX_DEPTH {
        return Err(ProtocolError::NestingTooDeep);
    }
    budget.spend(48)?;
    loop {
        let tag = take_u8(cursor)?;
        if tag == TAG_END {
            return Ok(());
        }
        skip_text(cursor, 28 + 36, budget)?;
        skip_payload(cursor, tag, depth, budget)?;
    }
}

pub fn skip_network_nbt(cursor: &mut &[u8]) -> Result<u8, ProtocolError> {
    let tag = take_u8(cursor)?;
    let mut budget = Budget { left: NBT_QUOTA };
    skip_payload(cursor, tag, 0, &mut budget)?;
    Ok(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(bytes: &[u8]) -> Result<(u8, usize), ProtocolError> {
        let mut cursor = bytes;
        skip_network_nbt(&mut cursor).map(|tag| (tag, bytes.len() - cursor.len()))
    }

    fn list_of_empty_compounds(count: i32) -> Vec<u8> {
        let mut out = vec![TAG_COMPOUND, TAG_LIST, 0, 1, b'a', TAG_COMPOUND];
        out.extend_from_slice(&count.to_be_bytes());
        out.extend(std::iter::repeat_n(0, count as usize));
        out.push(0);
        out
    }

    fn nested_compounds(depth: usize) -> Vec<u8> {
        let mut out = vec![TAG_COMPOUND];
        for _ in 1..depth {
            out.extend_from_slice(&[TAG_COMPOUND, 0, 1, b'a']);
        }
        out.extend(std::iter::repeat_n(0, depth));
        out
    }

    #[test]
    fn scalar_and_nested_payloads_report_their_length() {
        assert_eq!(scan(&[1, 5, 0xAA]), Ok((1, 2)));
        assert_eq!(scan(&[8, 0, 3, b'B', b'o', b'b', 0xAA]), Ok((8, 6)));
        assert_eq!(scan(&[10, 0, 0xAA]), Ok((10, 2)));
        assert_eq!(scan(&[9, 0, 0, 0, 0, 0, 0xAA]), Ok((9, 6)));
        assert_eq!(scan(&[11, 0, 0, 0, 1, 1, 2, 3, 4, 0xAA]), Ok((11, 9)));
    }

    #[test]
    fn malformed_payloads_are_refused() {
        assert_eq!(scan(&[]), Err(ProtocolError::UnexpectedEof));
        assert_eq!(scan(&[0]), Err(ProtocolError::InvalidNbt));
        assert_eq!(scan(&[13]), Err(ProtocolError::InvalidNbt));
        assert_eq!(scan(&[9, 0, 0, 0, 0, 1]), Err(ProtocolError::InvalidNbt));
        assert_eq!(
            scan(&[7, 0xFF, 0xFF, 0xFF, 0xFF]),
            Err(ProtocolError::PrefixedArrayLengthNegative)
        );
        assert_eq!(scan(&[8, 0, 1, 0x80]), Err(ProtocolError::InvalidUtf8));
        assert_eq!(scan(&[8, 0, 1, 0xC3]), Err(ProtocolError::InvalidUtf8));
        assert_eq!(scan(&[10, 1, 0, 1]), Err(ProtocolError::UnexpectedEof));
    }

    #[test]
    fn announced_lengths_never_exceed_the_quota() {
        assert_eq!(
            scan(&[7, 0x7F, 0xFF, 0xFF, 0xFF]),
            Err(ProtocolError::NbtTooLarge)
        );
        assert_eq!(
            scan(&[9, 10, 0x7F, 0xFF, 0xFF, 0xFF]),
            Err(ProtocolError::NbtTooLarge)
        );
        assert!(scan(&list_of_empty_compounds(39_000)).is_ok());
        assert_eq!(
            scan(&list_of_empty_compounds(40_330)),
            Err(ProtocolError::NbtTooLarge)
        );
    }

    #[test]
    fn nesting_stops_at_the_vanilla_depth() {
        assert!(scan(&nested_compounds(NBT_MAX_DEPTH)).is_ok());
        assert_eq!(
            scan(&nested_compounds(NBT_MAX_DEPTH + 1)),
            Err(ProtocolError::NestingTooDeep)
        );
    }
}
