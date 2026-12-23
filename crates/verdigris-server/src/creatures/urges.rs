use super::drives::{
    Avenge, Batter, Brawl, Court, Crave, Flee, Gape, Graze, Joust, Lurk, Panic, Pounce, Shelter,
    Stalk, Stomp, Stroll, Swell, Swim, Trail, Volley, Watch,
};
use super::mind::Being;
use super::terrain::Terrain;

pub(crate) const MOVE: usize = 0;
pub(crate) const LOOK: usize = 1;
pub(crate) const JUMP: usize = 2;
pub(crate) const TARGET: usize = 3;
const LOCKS: usize = 4;

pub(crate) trait Drive {
    const HOLDS: &'static [usize];
    const RESTLESS: bool = false;

    fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool;

    fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
        self.starts(being)
    }

    fn start<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {}

    fn stop<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {}

    fn act<T: Terrain>(&mut self, _being: &mut Being<'_, '_, T>) {}
}

macro_rules! urges {
    ($($name:ident),+) => {
        #[derive(Debug, Clone)]
        pub(crate) enum Urge {
            $($name($name)),+
        }

        $(impl From<$name> for Urge {
            fn from(drive: $name) -> Self {
                Urge::$name(drive)
            }
        })+

        impl Urge {
            fn holds(&self) -> &'static [usize] {
                match self {
                    $(Urge::$name(_) => <$name as Drive>::HOLDS),+
                }
            }

            fn is_restless(&self) -> bool {
                match self {
                    $(Urge::$name(_) => <$name as Drive>::RESTLESS),+
                }
            }

            fn starts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
                match self {
                    $(Urge::$name(drive) => drive.starts(being)),+
                }
            }

            fn lasts<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) -> bool {
                match self {
                    $(Urge::$name(drive) => drive.lasts(being)),+
                }
            }

            fn start<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
                match self {
                    $(Urge::$name(drive) => drive.start(being)),+
                }
            }

            fn stop<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
                match self {
                    $(Urge::$name(drive) => drive.stop(being)),+
                }
            }

            fn act<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
                match self {
                    $(Urge::$name(drive) => drive.act(being)),+
                }
            }
        }
    };
}

urges!(
    Swim, Panic, Court, Crave, Trail, Graze, Stroll, Watch, Gape, Stalk, Avenge, Brawl, Stomp,
    Batter, Joust, Flee, Pounce, Swell, Lurk, Shelter, Volley
);

#[derive(Debug, Clone)]
struct Wish {
    priority: i32,
    urge: Urge,
    active: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Urges {
    wishes: Vec<Wish>,
    holders: [Option<usize>; LOCKS],
    reined: bool,
}

impl Urges {
    pub(crate) fn new(wishes: Vec<(i32, Urge)>) -> Self {
        Urges {
            wishes: wishes
                .into_iter()
                .map(|(priority, urge)| Wish {
                    priority,
                    urge,
                    active: false,
                })
                .collect(),
            holders: [None; LOCKS],
            reined: false,
        }
    }

    pub(crate) fn rein(&mut self, reined: bool) {
        self.reined = reined;
    }

    fn is_barred(&self, rank: usize) -> bool {
        let holds = self.wishes[rank].urge.holds();
        self.reined && holds.iter().any(|&lock| lock != TARGET)
    }

    #[cfg(test)]
    pub(crate) fn active(&self) -> impl Iterator<Item = usize> + '_ {
        let ranked = self.wishes.iter().enumerate();
        ranked.filter(|(_, wish)| wish.active).map(|(rank, _)| rank)
    }

    fn is_free_for(&self, rank: usize) -> bool {
        let wish = &self.wishes[rank];
        wish.urge.holds().iter().all(|&lock| {
            self.holders[lock].is_none_or(|holder| self.wishes[holder].priority > wish.priority)
        })
    }

    fn stop<T: Terrain>(&mut self, rank: usize, being: &mut Being<'_, '_, T>) {
        let wish = &mut self.wishes[rank];
        if wish.active {
            wish.active = false;
            wish.urge.stop(being);
        }
    }

    pub(crate) fn disarm<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        for rank in 0..self.wishes.len() {
            if matches!(self.wishes[rank].urge, Urge::Volley(_) | Urge::Brawl(_)) {
                self.stop(rank, being);
            }
        }
    }

    pub(crate) fn cycle<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        for rank in 0..self.wishes.len() {
            let barred = self.is_barred(rank);
            let wish = &mut self.wishes[rank];
            if wish.active && (barred || !wish.urge.lasts(being)) {
                self.stop(rank, being);
            }
        }
        for holder in &mut self.holders {
            *holder = holder.filter(|&rank| self.wishes[rank].active);
        }
        for rank in 0..self.wishes.len() {
            if self.wishes[rank].active
                || self.is_barred(rank)
                || !self.is_free_for(rank)
                || !self.wishes[rank].urge.starts(being)
            {
                continue;
            }
            for &lock in self.wishes[rank].urge.holds() {
                if let Some(holder) = self.holders[lock].replace(rank) {
                    self.stop(holder, being);
                }
            }
            self.wishes[rank].active = true;
            self.wishes[rank].urge.start(being);
        }
        for wish in self.wishes.iter_mut().filter(|wish| wish.active) {
            wish.urge.act(being);
        }
    }

    pub(crate) fn prolong<T: Terrain>(&mut self, being: &mut Being<'_, '_, T>) {
        for wish in &mut self.wishes {
            if wish.active && wish.urge.is_restless() {
                wish.urge.act(being);
            }
        }
    }
}
