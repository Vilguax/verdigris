use crate::feature::palette::DIRECTIONS;
use crate::feature::placement::Pos;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

use Direction::{Down, East, North, South, Up, West};

impl Direction {
    pub(crate) const ALL: [Direction; 6] = [Down, Up, North, South, West, East];
    pub(crate) const HORIZONTAL: [Direction; 4] = [North, East, South, West];

    pub(crate) fn parse(name: &str) -> Option<Direction> {
        Self::ALL.into_iter().find(|d| d.name() == name)
    }

    pub(crate) fn name(self) -> &'static str {
        DIRECTIONS[self as usize]
    }

    pub(crate) fn axis(self) -> &'static str {
        match self {
            Down | Up => "y",
            North | South => "z",
            West | East => "x",
        }
    }

    pub(crate) fn opposite(self) -> Direction {
        Self::ALL[self as usize ^ 1]
    }

    pub(crate) fn clockwise(self) -> Direction {
        match self {
            North => East,
            East => South,
            South => West,
            West => North,
            vertical => vertical,
        }
    }

    pub(crate) fn step(self) -> Pos {
        match self {
            Down => (0, -1, 0),
            Up => (0, 1, 0),
            North => (0, 0, -1),
            South => (0, 0, 1),
            West => (-1, 0, 0),
            East => (1, 0, 0),
        }
    }

    pub(crate) fn from(self, pos: Pos) -> Pos {
        self.far_from(pos, 1)
    }

    pub(crate) fn far_from(self, pos: Pos, distance: i32) -> Pos {
        let (dx, dy, dz) = self.step();
        shifted(pos, (dx * distance, dy * distance, dz * distance))
    }
}

pub(crate) fn shifted(pos: Pos, by: Pos) -> Pos {
    (pos.0 + by.0, pos.1 + by.1, pos.2 + by.2)
}

pub(crate) fn below(pos: Pos) -> Pos {
    Down.from(pos)
}

pub(crate) fn above(pos: Pos) -> Pos {
    Up.from(pos)
}

pub(crate) fn walk(a: Pos, b: Pos) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() + (a.2 - b.2).abs()
}
