use crate::df::eval::{Mode, eval_in};
use crate::df::node::Cached;
use crate::df::volume::Volume;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Place {
    x: i32,
    y: i32,
    z: i32,
    mode: Mode,
    footprint: bool,
}

#[derive(Default)]
pub struct Memo {
    slots: Vec<Option<(Place, f32)>>,
    footprint: Option<Volume>,
    forgetful: bool,
}

impl Memo {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn over(footprint: Volume) -> Self {
        Memo {
            footprint: Some(footprint),
            ..Self::default()
        }
    }

    pub(crate) fn forgetful() -> Self {
        Memo {
            forgetful: true,
            ..Self::default()
        }
    }

    pub(crate) fn read(&mut self, cached: &Cached, x: i32, y: i32, z: i32, mode: Mode) -> f32 {
        let stored = mode == Mode::Point
            && self
                .footprint
                .is_some_and(|footprint| footprint.point_index(x, y, z).is_some());
        let mode = if stored { Mode::Volume } else { mode };
        let place = Place {
            x,
            y: if cached.flat { 0 } else { y },
            z,
            mode,
            footprint: self.footprint.is_some() && !stored,
        };
        if let Some(Some((known, value))) = self.slots.get(cached.slot)
            && *known == place
        {
            return *value;
        }
        let value = if stored {
            self.without_footprint(|memo| eval_in(memo, &cached.input, x, y, z, mode))
        } else {
            eval_in(self, &cached.input, x, y, z, mode)
        };
        if !self.forgetful {
            if self.slots.len() <= cached.slot {
                self.slots.resize(cached.slot + 1, None);
            }
            self.slots[cached.slot] = Some((place, value));
        }
        value
    }

    pub(crate) fn without_footprint<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let footprint = self.footprint.take();
        let value = run(self);
        self.footprint = footprint;
        value
    }
}
