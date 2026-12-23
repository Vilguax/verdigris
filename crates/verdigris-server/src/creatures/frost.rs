use std::sync::LazyLock;

use verdigris_protocol::damage::FREEZE;
use verdigris_protocol::{is_air, tag_ids};

use super::creature::Creature;
use super::gear::{FEET, HEAD};
use super::health::Hit;
use super::scene::Scene;
use super::terrain::Terrain;

pub(crate) const FROZEN: i32 = 140;
const THAW: i32 = 2;
const BITE_PERIOD: i32 = 40;
const BITE: f32 = 1.0;
const NUMBNESS: f32 = -0.05;
const DEPTH: f32 = 0.2;
const WARM_WEAR: &str = "minecraft:freeze_immune_wearables";

static WARM: LazyLock<&'static [i32]> =
    LazyLock::new(|| tag_ids("minecraft:item", WARM_WEAR).unwrap_or_default());

impl Creature {
    fn can_freeze(&self) -> bool {
        let warm = |place: usize| {
            let worn = self.gear.at(place);
            worn.is_some_and(|piece| WARM.contains(&piece.item.item))
        };
        !self.species.habits.freezes && !(FEET..=HEAD).any(warm)
    }

    pub(crate) fn frosted(&mut self) {
        if self.can_freeze() {
            self.frost = (self.frost + 1).min(FROZEN);
        }
    }

    pub(crate) fn chill<T: Terrain>(&mut self, scene: &mut Scene<'_, T>) {
        let freezes = self.can_freeze();
        if !self.powdered || !freezes {
            self.frost = (self.frost - THAW).max(0);
        }
        let numb = self.frost > 0 && !is_air(scene.state(self.beneath(DEPTH, scene.terrain)));
        let share = self.frost.min(FROZEN) as f32 / FROZEN as f32;
        let slowness = if numb { NUMBNESS * share } else { 0.0 };
        self.attributes.numb(f64::from(slowness));
        if freezes && self.frost >= FROZEN && self.lived % BITE_PERIOD == 0 {
            scene.hurt(self, &Hit::of(FREEZE, BITE));
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::creature::Note;
    use super::super::replay::Life;
    use super::super::stage::{Stage, state_of};
    use crate::simulation::BREAK_EVENT;

    const EXTINGUISHED: &str = "minecraft:entity.generic.extinguish_fire";

    fn signals(block: &str, burning: i32, frost: i32) -> (Vec<String>, i32, i32) {
        let mut life = Life::bare("cow", [0.5, 64.0, 0.5]);
        life.terrain = Stage::new("stone", &json!({block: "0 64 0 0 65 0"}));
        (life.creature.burning, life.creature.frost) = (burning, frost);
        life.creature.on_ground = true;
        life.pass();
        let told = life.notes.iter().filter_map(|note| match note {
            Note::Event { kind, at, data } if *kind == BREAK_EVENT => {
                assert_eq!(*data, state_of("powder_snow"));
                Some(format!("bloc {at:?}"))
            }
            Note::Sound {
                name,
                volume,
                pitch,
            } if *name == EXTINGUISHED => {
                assert!(*volume == 0.7 && (1.2..=2.0).contains(pitch));
                Some("extinction".to_owned())
            }
            _ => None,
        });
        (told.collect(), life.creature.burning, life.creature.frost)
    }

    #[test]
    fn le_feu_fond_la_neige_et_chasse_le_gel_avec_les_signaux_du_jar() {
        let melted = ["bloc [0, 64, 0]", "bloc [0, 65, 0]", "extinction"].map(str::to_owned);
        assert_eq!(signals("powder_snow", 100, 0), (melted.to_vec(), 0, 1));
        let thawed = vec!["extinction".to_owned()];
        assert_eq!(signals("fire", 0, 100), (thawed, 160, 0));
        assert_eq!(signals("powder_snow", 0, 100), (Vec::new(), 0, 101));
    }
}
