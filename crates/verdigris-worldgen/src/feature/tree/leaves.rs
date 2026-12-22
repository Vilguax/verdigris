use crate::feature::directions::Direction;
use crate::feature::error::FeatureError;
use crate::feature::placement::Pos;
use crate::feature::positions::PositionSet;
use crate::feature::region::Region;
use crate::feature::states::with_property;
use crate::feature::tree::growth::Growth;
use crate::feature::tree::kinds::FAR_FROM_LOGS;

#[derive(Debug)]
pub(crate) struct Outline {
    pub(crate) min: Pos,
    pub(crate) size: (i32, i32, i32),
    full: Vec<u64>,
}

impl Outline {
    fn around(sets: [&PositionSet; 4]) -> Option<Self> {
        let mut cells = sets.into_iter().flat_map(PositionSet::iter);
        let first = cells.next()?;
        let (min, max) = cells.fold((first, first), |(min, max), pos| {
            (
                (min.0.min(pos.0), min.1.min(pos.1), min.2.min(pos.2)),
                (max.0.max(pos.0), max.1.max(pos.1), max.2.max(pos.2)),
            )
        });
        let size = (max.0 - min.0 + 1, max.1 - min.1 + 1, max.2 - min.2 + 1);
        let cells = (size.0 * size.1 * size.2) as usize;
        Some(Self {
            min,
            size,
            full: vec![0; cells.div_ceil(64)],
        })
    }

    fn index(&self, (x, y, z): Pos) -> Option<usize> {
        let (x, y, z) = (x - self.min.0, y - self.min.1, z - self.min.2);
        let inside = (0..self.size.0).contains(&x)
            && (0..self.size.1).contains(&y)
            && (0..self.size.2).contains(&z);
        inside.then(|| ((x * self.size.2 + z) * self.size.1 + y) as usize)
    }

    fn fill(&mut self, pos: Pos) {
        if let Some(i) = self.index(pos) {
            self.full[i / 64] |= 1 << (i % 64);
        }
    }

    pub(crate) fn is_full(&self, pos: Pos) -> bool {
        self.index(pos)
            .is_some_and(|i| self.full[i / 64] >> (i % 64) & 1 != 0)
    }

    fn is_open(&self, pos: Pos) -> bool {
        self.index(pos)
            .is_some_and(|i| self.full[i / 64] >> (i % 64) & 1 == 0)
    }
}

pub(crate) fn measure<R: Region>(g: &mut Growth<R>) -> Result<Option<Outline>, FeatureError> {
    let Some(mut outline) = Outline::around([&g.roots, &g.logs, &g.leaves, &g.decorations]) else {
        return Ok(None);
    };
    for pos in g.decorations.iter().chain(g.roots.iter()) {
        outline.fill(pos);
    }
    let mut waiting: [PositionSet; FAR_FROM_LOGS as usize] = Default::default();
    for log in g.logs.iter() {
        waiting[0].insert(log);
    }
    let mut level = 0;
    while level < waiting.len() {
        let Some(pos) = waiting[level].pop_first() else {
            level += 1;
            continue;
        };
        if level > 0 {
            let here = g.read(pos)?;
            if let Some(state) = with_property(here, "distance", &level.to_string()) {
                g.put(pos, state)?;
            }
        }
        outline.fill(pos);
        for side in Direction::ALL {
            let next = side.from(pos);
            if !outline.is_open(next) {
                continue;
            }
            let Some(known) = g.kinds.leaf_distance(g.read(next)?) else {
                continue;
            };
            let reached = usize::from(known).min(level + 1);
            if reached < waiting.len() {
                waiting[reached].insert(next);
                level = level.min(reached);
            }
        }
    }
    Ok(Some(outline))
}
