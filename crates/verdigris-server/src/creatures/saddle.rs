use verdigris_protocol::collision::Aabb;
use verdigris_protocol::mth::{cos_wide, sin_wide};

use super::creature::Creature;
use super::herd::Herd;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Saddle {
    pub(crate) mount: Option<usize>,
    pub(crate) rider: Option<usize>,
    pub(crate) steed: Option<&'static str>,
}

pub(crate) enum Partner {
    Near(&'static str, [f64; 3]),
    Mount(Box<Creature>),
    Rider(Box<Creature>),
}

struct Perch {
    kind: &'static str,
    back: [Option<[f64; 2]>; 2],
    seat: [f64; 2],
    twists: bool,
    yields: bool,
}

const PLAIN: Perch = Perch {
    kind: "",
    back: [None; 2],
    seat: [0.0; 2],
    twists: false,
    yields: false,
};

const LEGS: f64 = 0.7_f32 as f64;

static PERCHES: [Perch; 7] = [
    Perch {
        kind: "minecraft:cow",
        back: [Some([1.368_749_976_158_142, 0.0]), Some([0.75, 0.0])],
        ..PLAIN
    },
    Perch {
        kind: "minecraft:pig",
        back: [Some([0.868_749_976_158_142_1, 0.0]), Some([0.5, 0.0])],
        ..PLAIN
    },
    Perch {
        kind: "minecraft:sheep",
        back: [Some([1.237_499_952_316_284_2, 0.0]), Some([0.5625, 0.0])],
        ..PLAIN
    },
    Perch {
        kind: "minecraft:chicken",
        back: [Some([0.7, -0.1]), Some([0.375, 0.0])],
        twists: true,
        ..PLAIN
    },
    Perch {
        kind: "minecraft:zombie",
        back: [Some([2.012_500_047_683_716, 0.0]), None],
        seat: [LEGS, 0.1875],
        ..PLAIN
    },
    Perch {
        kind: "minecraft:skeleton",
        seat: [LEGS; 2],
        yields: true,
        ..PLAIN
    },
    Perch {
        kind: "minecraft:spider",
        back: [Some([0.764_999_985_694_885_3, 0.0]); 2],
        seat: [0.3125; 2],
        ..PLAIN
    },
];

fn perch(creature: &Creature) -> &'static Perch {
    let kind = creature.species.name;
    let mut known = PERCHES.iter();
    known.find(|perch| perch.kind == kind).unwrap_or(&PLAIN)
}

impl Saddle {
    pub(crate) fn follow(&mut self, moved: &[Option<usize>]) {
        self.mount = self.mount.and_then(|slot| moved[slot]);
        self.rider = self.rider.and_then(|slot| moved[slot]);
        self.steed = self.steed.filter(|_| self.mount.is_some());
    }
}

impl Creature {
    fn back(&self) -> [f64; 3] {
        let own = perch(self).back[usize::from(self.is_young())];
        let [height, behind] = own.unwrap_or([f64::from(self.build().height), 0.0]);
        let radians = f64::from(-self.yaw * (std::f64::consts::PI / 180.0) as f32);
        let (sine, cosine) = (f64::from(sin_wide(radians)), f64::from(cos_wide(radians)));
        let [x, y, z] = self.pos;
        [x + behind * sine, y + height, z + behind * cosine]
    }

    pub(crate) fn sit_on(&mut self, mount: &Creature) {
        let [x, y, z] = mount.back();
        let own = perch(self);
        self.pos = [x, y - own.seat[usize::from(self.is_young())], z];
        if own.yields || perch(mount).twists {
            self.trunk = mount.trunk;
        }
    }
}

impl Herd {
    pub(crate) fn enter(&mut self, creature: Creature, partner: Option<Partner>) -> usize {
        let mount = match partner {
            Some(Partner::Rider(rider)) => {
                let slot = self.add(creature);
                let rider = self.add(*rider);
                self.seat(rider, slot);
                return slot;
            }
            Some(Partner::Mount(mount)) => Some(self.add(*mount)),
            Some(Partner::Near(kind, reach)) => self.free(kind, &creature.bounds().inflate(reach)),
            None => None,
        };
        if let Some(mount) = mount.and_then(|slot| self.get_mut(slot)) {
            mount.lasting = false;
        }
        let slot = self.add(creature);
        if let Some(mount) = mount {
            self.seat(slot, mount);
        }
        slot
    }

    fn free(&self, kind: &str, area: &Aabb) -> Option<usize> {
        let mut found = Vec::new();
        self.around(area, &mut found);
        found.into_iter().find(|&slot| {
            self.get(slot).is_some_and(|one| {
                one.species.name == kind && one.is_alive() && one.saddle.rider.is_none()
            })
        })
    }

    pub(crate) fn seat(&mut self, rider: usize, mount: usize) {
        let Some(under) = self.get_mut(mount) else {
            return;
        };
        under.saddle.rider = Some(rider);
        let steed = Some(under.species.name);
        if let Some(rider) = self.get_mut(rider) {
            (rider.saddle.mount, rider.saddle.steed) = (Some(mount), steed);
        }
    }

    pub(crate) fn unseat(&mut self, slot: usize) {
        let Some(Saddle { mount, rider, .. }) = self
            .get_mut(slot)
            .map(|creature| std::mem::take(&mut creature.saddle))
        else {
            return;
        };
        if let Some(mount) = mount.and_then(|slot| self.get_mut(slot)) {
            mount.saddle.rider = None;
        }
        if let Some(rider) = rider.and_then(|slot| self.get_mut(slot)) {
            (rider.saddle.mount, rider.saddle.steed) = (None, None);
        }
    }

    pub(crate) fn bond(&self, creature: &Creature) -> Option<(i32, i32)> {
        let other = |slot: Option<usize>| slot.and_then(|slot| self.get(slot));
        let Saddle { mount, rider, .. } = creature.saddle;
        let over = other(rider).map(|rider| (creature.id, rider.id));
        over.or_else(|| other(mount).map(|mount| (mount.id, creature.id)))
    }

    pub(crate) fn root_of(&self, slot: usize) -> usize {
        let mut root = slot;
        while let Some(under) = self.get(root).and_then(|creature| creature.saddle.mount) {
            root = under;
        }
        root
    }

    pub(crate) fn girth_of(&self, creature: &Creature) -> Aabb {
        let mut own = creature.bounds();
        let mount = creature.saddle.mount.and_then(|slot| self.get(slot));
        if let Some(under) = mount.map(Creature::bounds) {
            for axis in [0, 2] {
                own.min[axis] = own.min[axis].min(under.min[axis]);
                own.max[axis] = own.max[axis].max(under.max[axis]);
            }
        }
        own
    }

    pub(crate) fn steed_of(&self, creature: &Creature) -> Option<usize> {
        creature.saddle.mount.map(|slot| self.root_of(slot))
    }

    pub(crate) fn legs_of<'a>(&'a self, creature: &'a Creature) -> &'a Creature {
        let steed = self.steed_of(creature);
        steed.and_then(|slot| self.get(slot)).unwrap_or(creature)
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::damage::{CRAMMING, PLAYER_ATTACK};
    use verdigris_protocol::item_name_of_id;

    use super::super::carried::{Gait, turn};
    use super::super::creature::Note;
    use super::super::health::{Hit, hurt};
    use super::super::quarry::Quarry;
    use super::super::random::Random;
    use super::super::replay::Life;
    use super::super::species::{CHICKEN, ZOMBIE};
    use super::super::spoils::Toll;
    use super::super::stage::{numbers, read};
    use super::super::strangers::anyone;
    use super::*;
    use crate::sequences::Sequences;

    const SEATS: &str = include_str!("../../../../tests-data/mount-seats.json");
    const REACH: [f64; 3] = [5.0, 3.0, 5.0];
    const HERE: [f64; 3] = [0.5, 64.0, 0.5];

    fn one(kind: &str, pos: [f64; 3]) -> Creature {
        let young = kind
            .strip_prefix("petit")
            .map(|kind| kind.trim_start_matches('_'));
        let kind = young.map_or(kind, |kind| if kind.is_empty() { "zombie" } else { kind });
        let mut one = Creature::new(anyone(kind), pos, 0.0, Random::seeded(0));
        if young.is_some() {
            one.age = -24_000;
            one.set_small(true);
        }
        one
    }

    #[test]
    fn les_216_sieges_releves_sont_retrouves() {
        let rows: Vec<String> = serde_json::from_str(SEATS).unwrap();
        for row in &rows {
            let words: Vec<&str> = row.splitn(4, ' ').collect();
            let [x, y, z, trunk] = numbers::<f64, 4>(words[3]);
            let mut mount = one(words[0], [3.7, 64.0, -5.2]);
            mount.yaw = read(words[2]);
            mount.trunk = mount.yaw + 40.0;
            let mut rider = one(words[1], [0.0; 3]);
            (rider.yaw, rider.trunk) = (120.0, 100.0);
            rider.sit_on(&mount);
            assert_eq!(rider.pos, [x, y, z], "{row}");
            assert_eq!((rider.trunk, rider.yaw), (trunk as f32, 120.0), "{row}");
        }
        assert_eq!(rows.len(), 216);
    }

    fn small() -> Creature {
        one("petit_zombie", HERE)
    }

    #[test]
    fn seule_une_poule_libre_vivante_et_proche_est_montee() {
        let chicken = |x: f64, y: f64| Creature::new(&CHICKEN, [x, y, 0.5], 0.0, Random::seeded(0));
        let near = |herd: &mut Herd| {
            let slot = herd.enter(small(), Some(Partner::Near(CHICKEN.name, REACH)));
            herd.get(slot).unwrap().saddle.mount
        };
        for (x, y, taken) in [
            (5.92, 64.0, true),
            (6.05, 64.0, false),
            (0.5, 67.9, true),
            (0.5, 68.02, false),
        ] {
            let mut herd = Herd::default();
            herd.add(chicken(x, y));
            assert_eq!(near(&mut herd).is_some(), taken, "{x} {y}");
            assert_eq!(herd.get(0).unwrap().lasting, !taken);
        }
        let mut herd = Herd::default();
        herd.add(one("cow", HERE));
        let dead = herd.add(chicken(0.5, 64.0));
        herd.get_mut(dead).unwrap().health = 0.0;
        let mut chick = chicken(1.5, 64.0);
        chick.age = -24_000;
        let chick = herd.add(chick);
        let grown = herd.add(chicken(1.0, 64.0));
        assert_eq!(near(&mut herd), Some(chick));
        assert_eq!(near(&mut herd), Some(grown));
        assert_eq!(near(&mut herd), None);
    }

    #[test]
    fn le_lien_suit_les_places_et_se_rompt_des_deux_cotes() {
        let mut herd = Herd::default();
        herd.add(one("cow", HERE));
        let rider = herd.enter(
            small(),
            Some(Partner::Mount(Box::new(one("chicken", HERE)))),
        );
        herd.retain(|slot| slot != 0);
        let links = |herd: &Herd, slot: usize| {
            let saddle = herd.get(slot).unwrap().saddle;
            (saddle.mount, saddle.rider, saddle.steed)
        };
        assert_eq!(rider, 2);
        assert_eq!(links(&herd, 0), (None, Some(1), None));
        assert_eq!(links(&herd, 1), (Some(0), None, Some(CHICKEN.name)));
        assert_eq!((herd.root_of(1), herd.root_of(0)), (0, 0));
        for slot in [0, 1] {
            let mut herd = Herd::default();
            herd.enter(
                small(),
                Some(Partner::Mount(Box::new(one("chicken", HERE)))),
            );
            herd.unseat(slot);
            assert_eq!([links(&herd, 0), links(&herd, 1)], [(None, None, None); 2]);
        }
        herd.retain(|slot| slot != 0);
        assert_eq!(links(&herd, 0), (None, None, None));
    }

    #[test]
    fn les_passagers_ne_comptent_pas_dans_l_etouffement() {
        let crowded = |alone: usize, pairs: usize| {
            let mut life = Life::bare("zombie", HERE);
            for _ in 0..alone {
                life.herd.add(one("cow", HERE));
            }
            for _ in 0..pairs {
                let steed = Some(Partner::Mount(Box::new(one("chicken", HERE))));
                life.herd.enter(small(), steed);
            }
            life
        };
        let crammed = |alone: usize, pairs: usize| {
            let mut life = crowded(alone, pairs);
            (0..40).any(|_| {
                life.creature.pos = HERE;
                life.pass();
                std::mem::take(&mut life.notes)
                    .iter()
                    .any(|note| matches!(note, Note::Hurt(source) if source.kind == CRAMMING))
            })
        };
        assert!(crammed(24, 0) && crammed(0, 24));
        assert!(!crammed(23, 0) && !crammed(0, 23) && !crammed(11, 12));
        assert!(crammed(12, 12));
        let drawn = |alone: usize, pairs: usize| {
            let mut life = crowded(alone, pairs);
            life.pass();
            life.creature.dice.state()
        };
        assert_eq!(drawn(22, 0), drawn(23, 0));
        assert_ne!(drawn(23, 0), drawn(11, 12));
    }

    #[test]
    fn le_disque_de_la_poule_demande_un_petit_monte_et_un_joueur() {
        let disc = |small: bool, mounted: bool, player: bool| {
            let mut life = Life::bare("zombie", HERE);
            life.creature.set_small(small);
            if mounted {
                life.creature.saddle.steed = Some(CHICKEN.name);
            }
            let by = player.then_some(Quarry::Player(0));
            let mut notes = Vec::new();
            let mut toll = Toll {
                notes: &mut notes,
                dice: &mut Random::seeded(0),
                sequences: &Sequences::default(),
                yields: true,
            };
            let hit = Hit {
                by,
                ..Hit::of(PLAYER_ATTACK, 1000.0)
            };
            assert!(hurt(&mut life.creature, &hit, &mut toll));
            notes.iter().any(|note| {
                let Note::Drop { stack, .. } = note else {
                    return false;
                };
                crate::item_slot::slot_of(stack.clone())
                    .and_then(|slot| item_name_of_id(slot.item))
                    .is_some_and(|name| name == "minecraft:music_disc_lava_chicken")
            })
        };
        assert!(disc(true, true, true));
        assert!(!disc(false, true, true) && !disc(true, false, true) && !disc(true, true, false));
    }

    #[test]
    fn un_cavalier_a_l_ecart_ne_perd_que_son_repos() {
        let mut life = Life::bare("zombie", HERE);
        let mount = life.herd.add(one("chicken", HERE));
        let rider = life.herd.add(small());
        life.herd.seat(rider, mount);
        assert_eq!(life.herd.gait(mount), Gait::Walks);
        assert_eq!(life.herd.gait(rider), Gait::Waits);
        assert_eq!(
            life.herd.after(mount, Gait::Walks),
            Some((rider, Gait::Rides))
        );
        assert_eq!(life.herd.after(rider, Gait::Rides), None);
        assert_eq!(life.herd.after(rider, Gait::Waits), None);
        for slot in [mount, rider] {
            let moving = life.herd.take(slot).unwrap();
            assert!(life.herd.shares_mount(&moving, mount + rider - slot));
            life.herd.put_back(slot, moving);
        }
        life.creature.saddle.mount = Some(mount);
        life.creature.idle = 400;
        let before = (life.creature.pos, life.creature.lived);
        life.on_scene(|creature, scene| turn(creature, Gait::Waits, scene));
        assert_eq!((life.creature.pos, life.creature.lived), before);
        assert_eq!(*life.creature.species, ZOMBIE);
    }
}
