use std::sync::atomic::{AtomicI32, Ordering};

use verdigris_protocol::COMPRESSION_THRESHOLD;

static THRESHOLD: AtomicI32 = AtomicI32::new(COMPRESSION_THRESHOLD);

pub fn configure(threshold: i32) {
    let effective = if threshold < 0 { i32::MAX } else { threshold };
    THRESHOLD.store(effective, Ordering::Relaxed);
}

pub fn announced() -> i32 {
    THRESHOLD.load(Ordering::Relaxed)
}

pub fn threshold() -> usize {
    usize::try_from(announced()).unwrap_or(usize::MAX)
}
