const FEWEST: usize = 16;

fn spread(key: &str) -> usize {
    let hash = key.encode_utf16().fold(0u32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(u32::from(unit))
    });
    (hash ^ (hash >> 16)) as usize
}

pub(crate) fn shelved<T>(mut entries: Vec<T>, key: impl Fn(&T) -> String) -> Vec<T> {
    let mut shelves = FEWEST;
    while entries.len() * 4 > shelves * 3 {
        shelves *= 2;
    }
    entries.sort_by_key(|entry| spread(&key(entry)) & (shelves - 1));
    entries
}
