use verdigris_protocol::damage::{DeathMessageType, TAG_IS_FALL, damage_type, has_damage_tag};
use verdigris_protocol::{Component, player_display_name};

use crate::fall::FallPlace;

const CREDIT_TICKS: i32 = 100;
const CALM_TICKS: i32 = 100;
const COMBAT_TICKS: i32 = 300;
const REVIEW_TICKS: i32 = 20;
const MAX_WOUNDS: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Foe {
    pub(crate) uuid: u128,
    pub(crate) title: Component,
    pub(crate) beast: Option<i32>,
}

impl Foe {
    pub(crate) fn player(uuid: u128, name: &str) -> Self {
        Foe {
            uuid,
            title: player_display_name(name, uuid),
            beast: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Wound {
    pub(crate) kind: i32,
    pub(crate) foe: Option<Foe>,
    pub(crate) fall: Option<(f64, FallPlace)>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Epitaph {
    pub(crate) key: String,
    pub(crate) killer: Option<Foe>,
    pub(crate) shows_weapon: bool,
}

impl Epitaph {
    fn plain(key: impl Into<String>) -> Self {
        Epitaph {
            key: key.into(),
            killer: None,
            shows_weapon: false,
        }
    }

    fn by(key: impl Into<String>, killer: &Foe) -> Self {
        Epitaph {
            key: key.into(),
            killer: Some(killer.clone()),
            shows_weapon: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Feud {
    now: i32,
    last: i32,
    begun: Option<i32>,
    wounds: Vec<Wound>,
    rival: Option<(Foe, i32)>,
    beast: Option<(Foe, i32)>,
}

impl Feud {
    pub(crate) fn blame(&mut self, foe: Foe) {
        let credit = match foe.beast {
            Some(_) => &mut self.beast,
            None => &mut self.rival,
        };
        *credit = Some((foe, CREDIT_TICKS));
    }

    pub(crate) fn record(&mut self, wound: Wound) -> bool {
        let enters = wound.foe.is_some() && self.begun.is_none();
        if enters {
            self.begun = Some(self.now);
        }
        self.last = self.now;
        if self.wounds.len() == MAX_WOUNDS {
            self.wounds.remove(0);
        }
        self.wounds.push(wound);
        enters
    }

    pub(crate) fn tick(&mut self) -> Option<i32> {
        self.now = self.now.wrapping_add(1);
        for credit in [&mut self.rival, &mut self.beast] {
            *credit = credit
                .take()
                .map(|(foe, left)| (foe, left - 1))
                .filter(|&(_, left)| left >= 0);
        }
        if self.now % REVIEW_TICKS != 0 {
            return None;
        }
        let patience = if self.begun.is_some() {
            COMBAT_TICKS
        } else {
            CALM_TICKS
        };
        let calm = self.now.wrapping_sub(self.last) > patience;
        if calm && !self.wounds.is_empty() {
            self.close()
        } else {
            None
        }
    }

    pub(crate) fn close(&mut self) -> Option<i32> {
        self.wounds.clear();
        let begun = self.begun.take()?;
        Some(self.now.wrapping_sub(begun))
    }

    fn origin_of_fall(&self) -> Option<&Wound> {
        let mut deepest = None;
        for (index, wound) in self.wounds.iter().enumerate() {
            if let Some((distance, _)) = wound.fall
                && deepest.is_none_or(|(_, known)| distance > known)
            {
                deepest = Some((index, distance));
            }
        }
        let (index, _) = deepest?;
        self.wounds.get(index.saturating_sub(1))
    }

    fn credited(&self, remains: impl Fn(&Foe) -> bool) -> Option<&Foe> {
        let known = [&self.rival, &self.beast].into_iter().flatten();
        known.map(|(foe, _)| foe).find(|foe| remains(foe))
    }

    pub(crate) fn epitaph(&self, remains: impl Fn(&Foe) -> bool) -> Epitaph {
        let last = self.wounds.last();
        let kind = last.and_then(|wound| damage_type(wound.kind));
        let Some((last, kind)) = last.zip(kind) else {
            return Epitaph::plain("death.attack.generic");
        };
        if kind.death_message_type == DeathMessageType::FallVariants
            && let Some(origin) = self.origin_of_fall()
        {
            return match (&origin.foe, origin.fall) {
                _ if has_damage_tag(origin.kind, TAG_IS_FALL) => {
                    let place = origin.fall.map_or(FallPlace::Generic, |(_, place)| place);
                    Epitaph::plain(place.death_message_key())
                }
                (Some(foe), _) => Epitaph::by("death.fell.assist", foe),
                (None, _) => Epitaph::plain("death.fell.killer"),
            };
        }
        let key = kind.death_message_key();
        match (&last.foe, self.credited(remains)) {
            (Some(foe), _) => Epitaph::by(key, foe),
            (None, Some(foe)) => Epitaph {
                shows_weapon: false,
                ..Epitaph::by(format!("{key}.player"), foe)
            },
            (None, None) => Epitaph::plain(key),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verdigris_protocol::damage::{FALL, LAVA, OUT_OF_WORLD, PLAYER_ATTACK};

    fn alice() -> Foe {
        Foe::player(1, "Alice")
    }

    fn zombie() -> Foe {
        Foe {
            uuid: 2,
            title: Component::translate("entity.minecraft.zombie"),
            beast: Some(9),
        }
    }

    fn blow() -> Wound {
        Wound {
            kind: PLAYER_ATTACK,
            foe: Some(alice()),
            fall: None,
        }
    }

    fn harm(kind: i32) -> Wound {
        Wound {
            kind,
            foe: None,
            fall: None,
        }
    }

    fn drop(distance: f64, place: FallPlace) -> Wound {
        Wound {
            fall: (distance > 5.0).then_some((distance, place)),
            ..harm(FALL)
        }
    }

    fn told(wounds: impl IntoIterator<Item = Wound>) -> (String, bool) {
        let mut feud = Feud::default();
        for wound in wounds {
            feud.record(wound);
        }
        let epitaph = feud.epitaph(|_| true);
        assert_eq!(epitaph.shows_weapon, epitaph.killer.is_some());
        (epitaph.key, epitaph.killer.is_some())
    }

    #[test]
    fn combat_ouvert_par_un_vivant_puis_ferme_au_calme() {
        let mut feud = Feud::default();
        assert!(!feud.record(harm(LAVA)), "le décor n'ouvre rien");
        assert!(feud.record(blow()));
        assert!(!feud.record(blow()), "une seule fois");
        assert!((0..319).all(|_| feud.tick().is_none()));
        assert_eq!(feud.tick(), Some(320), "revu tous les 20 ticks");
        assert_eq!(feud.tick(), None);
        assert!(feud.record(blow()), "un nouveau combat");
        assert_eq!(feud.close(), Some(0));
        assert_eq!(feud.close(), None);
    }

    #[test]
    fn chute_racontee_depuis_son_origine() {
        let generic = FallPlace::Generic;
        let ladder = FallPlace::Ladder;
        let accident = "death.fell.accident.generic".to_owned();
        assert_eq!(told([]), ("death.attack.generic".to_owned(), false));
        assert_eq!(
            told([drop(4.0, generic)]),
            ("death.attack.fall".to_owned(), false)
        );
        assert_eq!(told([drop(9.0, generic)]), (accident.clone(), false));
        assert_eq!(
            told([drop(9.0, ladder)]),
            ("death.fell.accident.ladder".to_owned(), false)
        );
        assert_eq!(
            told([blow(), drop(9.0, generic)]),
            ("death.fell.assist".to_owned(), true)
        );
        assert_eq!(
            told([harm(LAVA), drop(9.0, generic)]),
            ("death.fell.killer".to_owned(), false)
        );
        assert_eq!(
            told([drop(9.0, generic), blow(), drop(4.0, generic)]),
            (accident, false),
            "la plus longue chute compte"
        );
        assert_eq!(
            told([blow(), drop(9.0, generic), harm(OUT_OF_WORLD)]),
            ("death.attack.outOfWorld".to_owned(), false)
        );
    }

    #[test]
    fn blessures_oubliees_apres_le_calme() {
        for (first, kept) in [(harm(LAVA), 119), (blow(), 319)] {
            let mut feud = Feud::default();
            feud.record(first);
            for _ in 0..kept {
                feud.tick();
            }
            assert_eq!(feud.wounds.len(), 1);
            feud.tick();
            assert!(feud.wounds.is_empty());
        }
    }

    #[test]
    fn credit_du_dernier_joueur() {
        let mut feud = Feud::default();
        feud.blame(alice());
        feud.record(harm(LAVA));
        let epitaph = feud.epitaph(|_| true);
        assert_eq!(epitaph.key, "death.attack.lava.player");
        assert_eq!(
            (epitaph.killer, epitaph.shows_weapon),
            (Some(alice()), false)
        );
        feud.record(blow());
        assert_eq!(feud.epitaph(|_| true).key, "death.attack.player");
        for _ in 0..100 {
            feud.tick();
        }
        feud.record(harm(LAVA));
        assert_eq!(feud.epitaph(|_| true).key, "death.attack.lava.player");
        feud.tick();
        assert_eq!(feud.epitaph(|_| true).key, "death.attack.lava");
    }

    #[test]
    fn credit_du_joueur_avant_celui_de_la_creature() {
        let lava = |blamed: &[Foe], ticks: usize, remains: bool| {
            let mut feud = Feud::default();
            blamed.iter().cloned().for_each(|foe| feud.blame(foe));
            for _ in 0..ticks {
                feud.tick();
            }
            feud.record(harm(LAVA));
            feud.epitaph(|foe| foe.beast.is_none() || remains).killer
        };
        for order in [[alice(), zombie()], [zombie(), alice()]] {
            assert_eq!(lava(&order, 0, true), Some(alice()));
            assert_eq!(lava(&order, 0, false), Some(alice()));
        }
        assert_eq!(lava(&[zombie()], 100, true), Some(zombie()));
        assert_eq!(lava(&[zombie()], 101, true), None);
        assert_eq!(lava(&[zombie()], 0, false), None, "retiré du monde");
    }

    #[test]
    fn liste_bornee() {
        let mut feud = Feud::default();
        for _ in 0..2 * MAX_WOUNDS {
            feud.record(harm(LAVA));
        }
        assert_eq!(feud.wounds.len(), MAX_WOUNDS);
    }
}
