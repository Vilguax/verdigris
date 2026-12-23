use verdigris_protocol::collision::Aabb;
use verdigris_protocol::combat_tables::Operation;

use super::arrival::{Band, join};
use super::creature::Creature;
use super::health::{Hit, hurt};
use super::quarry::Quarry;
use super::random::Random;
use super::scene::Scene;
use super::terrain::{Terrain, is_clear, traits};
use crate::attributes::{Attribute, Modifier};
use crate::difficulty::Difficulty;
use crate::presence::{distance_squared, unit};
use crate::teleport::next_rand;

const TRIES: usize = 50;
const NEAREST: i32 = 7;
const SPREAD: i32 = 34;
const SIDES: i32 = 3;
const TOO_CLOSE: f64 = 7.0;
const CALLER: &str = "minecraft:reinforcement_caller_charge";
const CALLED: &str = "minecraft:reinforcement_callee_charge";
const COST: f64 = -0.05;
const CALLED_COST: f64 = -0.05_f32 as f64;

fn is_dry(terrain: &impl Terrain, bounds: &Aabb) -> bool {
    let low = bounds.min.map(|side| side.floor() as i32);
    let high = bounds.max.map(|side| side.ceil() as i32);
    (low[0]..high[0]).all(|x| {
        (low[1]..high[1])
            .all(|y| (low[2]..high[2]).all(|z| traits(terrain.state([x, y, z])).fluid.is_none()))
    })
}

impl Creature {
    pub(crate) fn call_allies(&mut self, by: Option<Quarry>) {
        if !self.species.habits.rallies || self.difficulty != Difficulty::Hard {
            return;
        }
        let Some(quarry) = self.hunt.quarry.or(by) else {
            return;
        };
        let odds = self.attributes.value(Attribute::SpawnReinforcements);
        if f64::from(self.dice.float()) < odds {
            self.hunt.call = Some(quarry);
        }
    }

    fn charge(&mut self, id: &str, cost: f64) {
        let attribute = Attribute::SpawnReinforcements;
        let earlier = self.attributes.lasting().find(|given| given.id == id);
        let spent = earlier.map_or(0.0, |given| given.amount);
        self.attributes.bestow(Modifier {
            attribute,
            id: id.to_owned(),
            amount: spent + cost,
            operation: Operation::AddValue,
        });
    }
}

impl<T: Terrain> Scene<'_, T> {
    pub(crate) fn hurt(&mut self, creature: &mut Creature, hit: &Hit<'_>) -> bool {
        let accepted = hurt(creature, hit, &mut self.toll());
        self.rally(creature);
        accepted
    }

    pub(crate) fn rally(&mut self, creature: &mut Creature) {
        let Some(quarry) = creature.hunt.call.take() else {
            return;
        };
        let here = creature.feet();
        for _ in 0..TRIES {
            let at = here.map(|side| {
                let away = creature.dice.bounded(SPREAD) + NEAREST;
                side + away * (creature.dice.bounded(SIDES) - 1)
            });
            if self.terrain.haunts(self.moment, at, self.dice)
                && let Some(ally) = self.ally(creature, at)
            {
                self.enlist(creature, ally, quarry);
                return;
            }
        }
    }

    fn ally(&mut self, creature: &Creature, at: [i32; 3]) -> Option<Creature> {
        let pos = at.map(f64::from);
        let mut players = self.players.iter().filter(|player| player.alive);
        if players.any(|player| distance_squared(player.pos, pos) < TOO_CLOSE * TOO_CLOSE) {
            return None;
        }
        let yaw = (unit(self.seeds) * std::f64::consts::TAU) as f32;
        let dice = Random::seeded(next_rand(self.seeds) as i64);
        let ally = Creature::new(creature.species, pos, yaw, dice);
        let bounds = ally.bounds();
        self.herd.around(&bounds, &mut self.scratch.neighbors);
        let free = self.scratch.neighbors.is_empty()
            && !creature.bounds().intersects(&bounds)
            && !self
                .players
                .iter()
                .any(|player| player.bounds().intersects(&bounds))
            && is_clear(self.terrain, &bounds)
            && is_dry(self.terrain, &bounds);
        free.then_some(ally)
    }

    fn enlist(&mut self, creature: &mut Creature, mut ally: Creature, quarry: Quarry) {
        ally.hunt.quarry = Some(quarry);
        let setting = self.terrain.setting(self.moment, ally.feet());
        let band = &mut Band::default();
        let mount = join(&mut ally, band, &setting, self.seeds, self.dice);
        creature.charge(CALLER, COST);
        ally.charge(CALLED, CALLED_COST);
        self.herd.add(ally);
        if let Some(mount) = mount {
            self.herd.add(mount);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::creatures::replay::Life;
    use crate::creatures::stage::Stage;

    #[test]
    fn un_renfort_ne_nait_ni_dans_l_eau_ni_dans_un_mur_ni_pres_d_un_joueur() {
        let at = [10, 64, 10];
        for (blocks, player, comes) in [
            (json!({}), [0.5, 64.0, 0.5], true),
            (json!({"water": "9 64 10"}), [0.5, 64.0, 0.5], false),
            (json!({"stone": "9 65 9"}), [0.5, 64.0, 0.5], false),
            (json!({}), [10.0, 64.0, 3.1], false),
            (json!({}), [10.0, 64.0, 2.9], true),
        ] {
            let mut life = Life::bare("zombie", [0.5, 64.0, 0.5]);
            life.terrain = Stage::new("stone", &blocks);
            let mut one = super::super::quarry::tests::visitor(0, 0.0);
            one.pos = player;
            life.players = vec![one];
            let ally = life.on_scene(|caller, scene| scene.ally(caller, at));
            assert_eq!(ally.is_some(), comes, "{blocks} {player:?}");
        }
    }
}
