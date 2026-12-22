use crate::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolError {
    VarIntTooLong,
    VarIntOverflow,
    FrameLengthNegative,
    FrameLengthTooLarge,
    StringLengthNegative,
    StringTooLong,
    InvalidUtf8,
    UnexpectedEof,
    TrailingBytes,
    CompressedPacketLengthTooSmall,
    CompressedDataLengthBelowThreshold,
    CompressedDataLengthTooLarge,
    CompressedSizeMismatch,
    CompressedStreamInvalid,
    CompressedTrailingBytes,
    PrefixedArrayLengthNegative,
    PrefixedArrayTooLong,
    InvalidNbt,
    NbtTooLarge,
    NestingTooDeep,
    UnknownComponentType(i32),
    InvalidComponentValue,
    InvalidComponentContent,
    InvalidItemId(i32),
    InvalidRecipeBookType(i32),
    UnknownPacketId { state: State, id: i32 },
}

impl core::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ProtocolError::VarIntTooLong => write!(f, "varint too long"),
            ProtocolError::VarIntOverflow => write!(f, "varint overflow"),
            ProtocolError::FrameLengthNegative => write!(f, "frame length negative"),
            ProtocolError::FrameLengthTooLarge => write!(f, "frame length too large"),
            ProtocolError::StringLengthNegative => write!(f, "string length negative"),
            ProtocolError::StringTooLong => write!(f, "string too long"),
            ProtocolError::InvalidUtf8 => write!(f, "invalid utf8"),
            ProtocolError::UnexpectedEof => write!(f, "unexpected eof"),
            ProtocolError::TrailingBytes => write!(f, "trailing bytes"),
            ProtocolError::CompressedPacketLengthTooSmall => {
                write!(f, "compressed packet length too small")
            }
            ProtocolError::CompressedDataLengthBelowThreshold => {
                write!(f, "compressed data length below threshold")
            }
            ProtocolError::CompressedDataLengthTooLarge => {
                write!(f, "compressed data length too large")
            }
            ProtocolError::CompressedSizeMismatch => write!(f, "compressed size mismatch"),
            ProtocolError::CompressedStreamInvalid => write!(f, "compressed stream invalid"),
            ProtocolError::CompressedTrailingBytes => write!(f, "compressed trailing bytes"),
            ProtocolError::PrefixedArrayLengthNegative => {
                write!(f, "prefixed array length negative")
            }
            ProtocolError::PrefixedArrayTooLong => write!(f, "prefixed array too long"),
            ProtocolError::InvalidNbt => write!(f, "invalid nbt"),
            ProtocolError::NbtTooLarge => write!(f, "nbt too large"),
            ProtocolError::NestingTooDeep => write!(f, "nesting too deep"),
            ProtocolError::UnknownComponentType(id) => write!(f, "unknown component type {id}"),
            ProtocolError::InvalidComponentValue => write!(f, "invalid component value"),
            ProtocolError::InvalidComponentContent => write!(f, "invalid component content"),
            ProtocolError::InvalidItemId(id) => write!(f, "invalid item id {id}"),
            ProtocolError::InvalidRecipeBookType(ty) => write!(f, "invalid recipe book type {ty}"),
            ProtocolError::UnknownPacketId { state, id } => {
                write!(f, "unknown packet id {id} in state {state:?}")
            }
        }
    }
}

impl std::error::Error for ProtocolError {}
