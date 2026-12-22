use std::collections::HashMap;

use verdigris_protocol::chunk::{SECTION_COUNT, Section};
use verdigris_protocol::physics_tables::{light_emission, ticks_randomly};
use verdigris_protocol::{AIR_STATE, BlockPos, ChunkColumn, MIN_Y};

const WALK_STEP: i32 = 1_013_904_223;

#[derive(Debug, Clone, Copy, Default)]
struct Tally {
    ticking: u16,
    glowing: u16,
    filled: u16,
}

impl Tally {
    fn of(state: u16, times: u16) -> Tally {
        let counted = |counts: bool| if counts { times } else { 0 };
        Tally {
            ticking: counted(ticks_randomly(i32::from(state))),
            glowing: counted(light_emission(i32::from(state)) > 0),
            filled: counted(state != AIR_STATE),
        }
    }

    fn with(self, more: Tally) -> Tally {
        Tally {
            ticking: self.ticking + more.ticking,
            glowing: self.glowing + more.glowing,
            filled: self.filled + more.filled,
        }
    }

    fn without(self, less: Tally) -> Tally {
        Tally {
            ticking: self.ticking.saturating_sub(less.ticking),
            glowing: self.glowing.saturating_sub(less.glowing),
            filled: self.filled.saturating_sub(less.filled),
        }
    }
}

type Counts = [Tally; SECTION_COUNT];

#[derive(Default)]
pub(crate) struct TickingSections {
    chunks: HashMap<(i32, i32), Counts>,
}

fn count(section: &Section) -> Tally {
    let states = &section.states[..];
    if states[1..] == states[..states.len() - 1] {
        return Tally::of(states[0], states.len() as u16);
    }
    states
        .chunk_by(|a, b| a == b)
        .map(|run| Tally::of(run[0], run.len() as u16))
        .fold(Tally::default(), Tally::with)
}

impl TickingSections {
    pub(crate) fn knows(&self, chunk: (i32, i32)) -> bool {
        self.chunks.contains_key(&chunk)
    }

    pub(crate) fn survey(&mut self, chunk: (i32, i32), column: &ChunkColumn) {
        let mut counts = [Tally::default(); SECTION_COUNT];
        for (known, section) in counts.iter_mut().zip(&column.sections) {
            *known = count(section);
        }
        self.chunks.insert(chunk, counts);
    }

    pub(crate) fn count(&self, chunk: (i32, i32), section: usize) -> u16 {
        self.chunks
            .get(&chunk)
            .map_or(0, |counts| counts[section].ticking)
    }

    pub(crate) fn may_glow(&self, chunk: (i32, i32), section: usize) -> bool {
        self.chunks
            .get(&chunk)
            .is_none_or(|counts| counts[section].glowing > 0)
    }

    pub(crate) fn top(&self, chunk: (i32, i32)) -> i32 {
        let filled = self.chunks.get(&chunk).map_or(SECTION_COUNT, |counts| {
            let last = counts.iter().rposition(|tally| tally.filled > 0);
            last.map_or(0, |section| section + 1)
        });
        MIN_Y + filled as i32 * 16
    }

    pub(crate) fn replace(&mut self, pos: BlockPos, before: u16, after: u16) {
        let chunk = (pos.x.div_euclid(16), pos.z.div_euclid(16));
        if let Some(counts) = self.chunks.get_mut(&chunk) {
            let known = &mut counts[((pos.y - MIN_Y) / 16) as usize];
            *known = known
                .without(Tally::of(before, 1))
                .with(Tally::of(after, 1));
        }
    }
}

pub(crate) struct Walk(pub(crate) i32);

impl Walk {
    pub(crate) fn next(&mut self, chunk: (i32, i32), section: usize) -> BlockPos {
        self.0 = self.0.wrapping_mul(3).wrapping_add(WALK_STEP);
        let drawn = self.0 >> 2;
        BlockPos {
            x: chunk.0 * 16 + (drawn & 15),
            y: MIN_Y + section as i32 * 16 + (drawn >> 16 & 15),
            z: chunk.1 * 16 + (drawn >> 8 & 15),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_matches_the_official_positions() {
        let mut walk = Walk(12_345);
        let positions: Vec<(i32, i32, i32)> = (0..6)
            .map(|_| walk.next((0, 0), 8))
            .map(|pos| (pos.x, pos.y, pos.z))
            .collect();
        assert_eq!(
            positions,
            [
                (2, 75, 1),
                (15, 79, 15),
                (5, 73, 12),
                (8, 73, 2),
                (0, 71, 3),
                (9, 66, 7)
            ]
        );
        assert_eq!(walk.0, -297_050_779);
    }

    #[test]
    fn the_count_follows_every_change() {
        let state = |name| verdigris_protocol::default_state_of_name(name).unwrap() as u16;
        let (grass, lava, stone) = (
            state("minecraft:grass_block"),
            state("minecraft:lava"),
            state("minecraft:stone"),
        );
        let mut column = ChunkColumn::empty(0);
        column.sections[1].states[0..5].fill(grass);
        let mut sections = TickingSections::default();
        let pos = BlockPos {
            x: -16,
            y: -48,
            z: 0,
        };
        sections.replace(pos, stone, lava);
        assert!(!sections.knows((-1, 0)));
        sections.survey((-1, 0), &column);
        assert_eq!(sections.count((-1, 0), 1), 5);
        sections.replace(pos, grass, stone);
        sections.replace(pos, stone, lava);
        sections.replace(pos, lava, grass);
        assert_eq!(sections.count((-1, 0), 1), 5);
        sections.replace(pos, grass, stone);
        assert_eq!(sections.count((-1, 0), 1), 4);
        assert_eq!(sections.count((-1, 0), 0), 0);
        assert_eq!(sections.count((3, 3), 1), 0);
        assert_eq!(sections.top((-1, 0)), -32);
        assert!(!sections.may_glow((-1, 0), 1));
        sections.replace(pos, stone, lava);
        assert!(sections.may_glow((-1, 0), 1));
        assert!(sections.may_glow((3, 3), 1));
        assert_eq!(sections.top((3, 3)), 320);
    }
}
