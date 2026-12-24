pub fn alloc(next: &mut i32, awaiting: Option<i32>) -> i32 {
    let mut id = *next;
    if Some(id) == awaiting {
        id = id.wrapping_add(1) & 0x7fff_ffff;
    }
    *next = id.wrapping_add(1) & 0x7fff_ffff;
    id
}

pub fn next_rand(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

pub fn seed_rng() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seed = nanos ^ 0x9e37_79b9_7f4a_7c15;
    if seed == 0 {
        0x1234_5678_9abc_def0
    } else {
        seed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_nominal_sequence() {
        let mut next = 2;
        assert_eq!(alloc(&mut next, None), 2);
        assert_eq!(alloc(&mut next, None), 3);
        assert_eq!(alloc(&mut next, None), 4);
        assert_eq!(next, 5);
    }

    #[test]
    fn alloc_wraps_past_max() {
        let mut next = i32::MAX;
        assert_eq!(alloc(&mut next, None), i32::MAX);
        assert_eq!(next, 0);
    }

    #[test]
    fn alloc_skips_awaiting_id() {
        let mut next = 2;
        assert_eq!(alloc(&mut next, Some(2)), 3);
        assert_eq!(next, 4);
    }
}
