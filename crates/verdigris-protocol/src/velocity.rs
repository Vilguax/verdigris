use crate::varint::{read_var_int, write_var_int};

const QUANT_MAX: f64 = 32766.0;
const COMPONENT_MASK: u64 = 0x7FFF;
const VELOCITY_LIMIT: f64 = 1.717_986_918_3E10;
const VELOCITY_EPSILON: f64 = 3.051_944_088_384_301E-5;

fn sanitize(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-VELOCITY_LIMIT, VELOCITY_LIMIT)
    }
}

fn pack(value: f64) -> u64 {
    ((value * 0.5 + 0.5) * QUANT_MAX).round() as u64
}

fn unpack(bits: u64) -> f64 {
    ((bits & COMPONENT_MASK) as f64).min(QUANT_MAX) * 2.0 / QUANT_MAX - 1.0
}

pub fn write_velocity(velocity: [f64; 3], out: &mut Vec<u8>) {
    let [x, y, z] = velocity.map(sanitize);
    let largest = x.abs().max(y.abs()).max(z.abs());
    if largest < VELOCITY_EPSILON {
        out.push(0);
        return;
    }
    let scale = largest.ceil() as u64;
    let continued = scale > 3;
    let divisor = scale as f64;
    let word = (scale & 3)
        | u64::from(continued) << 2
        | pack(x / divisor) << 3
        | pack(y / divisor) << 18
        | pack(z / divisor) << 33;
    out.push(word as u8);
    out.push((word >> 8) as u8);
    out.extend_from_slice(&((word >> 16) as u32).to_be_bytes());
    if continued {
        write_var_int((scale >> 2) as u32 as i32, out);
    }
}

pub fn read_velocity(buf: &[u8]) -> Option<([f64; 3], usize)> {
    let &first = buf.first()?;
    if first == 0 {
        return Some(([0.0; 3], 1));
    }
    let &second = buf.get(1)?;
    let high = u32::from_be_bytes(buf.get(2..6)?.try_into().ok()?);
    let word = u64::from(high) << 16 | u64::from(second) << 8 | u64::from(first);
    let mut scale = word & 3;
    let mut used = 6;
    if word & 4 != 0 {
        let (rest, read) = read_var_int(buf.get(6..)?).ok()??;
        scale |= u64::from(rest as u32) << 2;
        used += read;
    }
    let scale = scale as f64;
    Some((
        [
            unpack(word >> 3) * scale,
            unpack(word >> 18) * scale,
            unpack(word >> 33) * scale,
        ],
        used,
    ))
}

pub fn quantize_velocity(velocity: [f64; 3]) -> [f64; 3] {
    let mut encoded = Vec::with_capacity(11);
    write_velocity(velocity, &mut encoded);
    read_velocity(&encoded).map_or([0.0; 3], |(decoded, _)| decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(velocity: [f64; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        write_velocity(velocity, &mut out);
        out
    }

    #[test]
    fn zero_is_a_single_byte() {
        assert_eq!(encoded([0.0; 3]), vec![0]);
        assert_eq!(encoded([1e-6, -1e-6, 0.0]), vec![0]);
        assert_eq!(encoded([f64::NAN; 3]), vec![0]);
        assert_eq!(read_velocity(&[0, 9]), Some(([0.0; 3], 1)));
    }

    #[test]
    fn captured_vectors_round_trip() {
        for (bytes, expected) in [
            (
                [0x61, 0xfa, 0xa5, 0xa5, 0x21, 0x35],
                [-0.0109, 0.1298, 0.2941],
            ),
            (
                [0x69, 0x06, 0xa5, 0x4b, 0x1c, 0x9e],
                [0.01257, 0.11182, 0.29140],
            ),
            (
                [0x51, 0xfc, 0xa4, 0xc1, 0x0a, 0x2d],
                [-0.00714, 0.03980, 0.28719],
            ),
        ] {
            let (velocity, used) = read_velocity(&bytes).unwrap();
            assert_eq!(used, 6);
            for axis in 0..3 {
                assert!(
                    (velocity[axis] - expected[axis]).abs() < 1e-4,
                    "{velocity:?}"
                );
            }
            assert_eq!(encoded(velocity), bytes);
        }
    }

    #[test]
    fn large_velocities_use_the_continuation() {
        let bytes = encoded([10.0, -3.0, 0.5]);
        assert!(bytes.len() > 6);
        let (velocity, used) = read_velocity(&bytes).unwrap();
        assert_eq!(used, bytes.len());
        for (got, want) in velocity.iter().zip([10.0, -3.0, 0.5]) {
            assert!((got - want).abs() < 1e-3);
        }
    }

    #[test]
    fn quantization_is_stable() {
        let once = quantize_velocity([0.013, 0.11, -0.29]);
        assert_eq!(quantize_velocity(once), once);
    }

    #[test]
    fn truncated_input_is_refused() {
        let bytes = encoded([10.0, -3.0, 0.5]);
        for length in 0..bytes.len() {
            assert_eq!(read_velocity(&bytes[..length]), None);
        }
    }
}
