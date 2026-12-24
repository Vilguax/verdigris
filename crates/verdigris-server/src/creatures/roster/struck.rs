use verdigris_protocol::collision::Aabb;
use verdigris_protocol::{ENTITY_TYPE_REGISTRY, static_registry_id};

use super::super::creature::Creature;
use super::super::health::{Hit, withstand};
use super::super::spoils::Toll;
use super::{Creatures, hand_over};
use crate::assault::Assault;
use crate::melee::Arms;
use crate::registry::PlayerRegistry;
use crate::rules::Rule;
use crate::smash::Wave;
use crate::target::{Prey, Target};

impl Creature {
    pub(crate) fn sighted(&self) -> Target {
        let build = self.build();
        let kind = static_registry_id(ENTITY_TYPE_REGISTRY, self.species.name);
        Target {
            prey: Prey::Creature(self.id),
            entity_type: kind.unwrap_or_default(),
            feet: self.pos,
            half: f64::from(build.width / 2.0),
            height: f64::from(build.height),
            on_ground: self.on_ground,
            drift: self.drift(),
            alive: self.is_alive(),
            spectator: false,
        }
    }
}

impl Creatures {
    pub(crate) fn target(&self, id: i32) -> Option<Target> {
        let store = self.lock();
        store.herd.get(store.slot_of(id)?).map(Creature::sighted)
    }

    pub(crate) fn within(&self, area: &Aabb) -> Vec<Target> {
        let store = self.lock();
        let mut slots = Vec::new();
        store.herd.around(area, &mut slots);
        let near = slots.iter().filter_map(|&slot| store.herd.get(slot));
        near.map(Creature::sighted).collect()
    }

    pub(crate) fn assault(
        &self,
        registry: &PlayerRegistry,
        id: i32,
        arms: &Arms,
        amount: f32,
        assault: &Assault,
    ) {
        let now = registry.time_snapshot().0;
        let mut guard = self.lock();
        let store = &mut *guard;
        let Some(slot) = store.slot_of(id) else {
            return;
        };
        let Some(victim) = store.herd.get_mut(slot) else {
            return;
        };
        victim.now = now;
        victim.difficulty = registry.difficulty().value;
        let hit = Hit::dealt(arms, amount, assault);
        let mut toll = Toll {
            notes: &mut store.notes,
            dice: &mut store.dice,
            sequences: &registry.sequences,
            yields: registry.rules.allows(Rule::MobDrops),
        };
        let verdict = withstand(victim, &hit, assault, &mut toll);
        let at = victim.pos;
        store.tell(slot, at);
        let gifts = std::mem::take(&mut store.gifts);
        drop(guard);
        for gift in gifts {
            hand_over(registry, gift);
        }
        assault.answer(verdict);
    }

    pub(crate) fn shove(&self, id: i32, wave: Wave) {
        let mut store = self.lock();
        let slot = store.slot_of(id);
        if let Some(creature) = slot.and_then(|slot| store.herd.get_mut(slot))
            && let Some([x, y, z]) = wave.push(creature.pos, 0.0)
        {
            creature.pushed(x, z);
            creature.velocity[1] += y;
        }
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::damage::{GENERIC, PLAYER_ATTACK};
    use verdigris_protocol::play::packet_ids::clientbound as play_cb;
    use verdigris_protocol::{ItemStack, World, item_id_of_name, item_name_of_id};

    use super::super::super::creature::Note;
    use super::super::super::health::hurt;
    use super::super::super::quarry::Quarry;
    use super::super::super::random::Random;
    use super::super::super::record;
    use super::*;
    use crate::assault::Manner;
    use crate::attributes::Attribute;
    use crate::difficulty::Difficulty;
    use crate::enchants::Enchants;
    use crate::melee::{brushed, deliver};
    use crate::presence::scene::{ids, packets, scene};
    use crate::simulation::TickingSections;
    use crate::vitals::{Attacker, DamageSource};

    fn run(registry: &PlayerRegistry, world: &World, ticks: usize) {
        for _ in 0..ticks {
            registry.tick_time();
            let sections = &mut TickingSections::default();
            registry.creatures.tick(registry, world, sections);
        }
    }

    fn strike(registry: &PlayerRegistry, id: i32, amount: f32) {
        let cause = Attacker {
            entity_id: 1,
            is_player: true,
        };
        let arms = Arms {
            source: DamageSource {
                kind: PLAYER_ATTACK,
                cause: Some(cause),
                direct: Some(1),
                position: None,
            },
            enchants: Enchants::default(),
            disables_shield: 0.0,
            grip: None,
        };
        let assault = Assault {
            author: Prey::Player(1),
            origin: [0.5, -60.0, 0.5],
            yaw: 0.0,
            manner: Manner::Strike { shove: 0.0 },
            breach: 0.0,
            disables_shield: 0.0,
            ignition: 0,
            reply: None,
            answered: Default::default(),
        };
        deliver(registry, &arms, Prey::Creature(id), amount, assault);
    }

    #[test]
    fn l_experience_demande_un_coup_de_joueur_de_moins_de_cent_ticks() {
        for (ticks, paid) in [(1, true), (99, true), (100, false)] {
            let (registry, world, _channels) = scene(1);
            let pos = [4.5, -60.0, 0.5];
            let cow = registry.spawn_creature("minecraft:cow", pos).unwrap();
            strike(&registry, cow, 1.0);
            run(&registry, &world, ticks);
            let mut store = registry.creatures.lock();
            let store = &mut *store;
            let mut toll = Toll {
                notes: &mut store.notes,
                dice: &mut store.dice,
                sequences: &registry.sequences,
                yields: true,
            };
            let victim = store.herd.get_mut(0).unwrap();
            assert_eq!(victim.flinch, (10 - ticks as i32).max(0));
            assert!(hurt(victim, &Hit::of(GENERIC, 50.0), &mut toll));
            let orbs = toll.notes.iter();
            let orbs = orbs.filter(|note| matches!(note, Note::Orb { .. }));
            assert_eq!(orbs.count() > 0, paid, "{ticks}");
        }
    }

    fn raise(registry: &PlayerRegistry, world: &World, name: &str, gesture: &str) -> i32 {
        let pos = [4.5, -60.0, 0.5];
        let id = registry.spawn_creature(name, pos).unwrap();
        let held = item_id_of_name(gesture).unwrap();
        assert!(
            registry
                .creatures
                .touch(registry, world, id, held)
                .is_some()
        );
        id
    }

    #[test]
    fn la_mort_tient_compte_des_gestes_recus() {
        for (name, gesture, fallen, spared) in [
            ("pig", "saddle", "saddle", "leather"),
            ("sheep", "blue_dye", "blue_wool", "white_wool"),
            ("sheep", "shears", "mutton", "white_wool"),
        ] {
            let [name, gesture] = [name, gesture].map(|name| format!("minecraft:{name}"));
            let (registry, world, _channels) = scene(1);
            let id = raise(&registry, &world, &name, &gesture);
            let seen = registry.creatures.target(id).unwrap().entity_type;
            assert_eq!(static_registry_id(ENTITY_TYPE_REGISTRY, &name), Some(seen));
            let before = registry.items.stacks().len();
            strike(&registry, id, 1.0);
            assert_eq!(registry.items.stacks().len(), before);
            strike(&registry, id, 50.0);
            assert!(!registry.creatures.target(id).unwrap().alive);
            let stacks = registry.items.stacks();
            let left: Vec<&str> = stacks[before..]
                .iter()
                .filter_map(|stack| match stack {
                    ItemStack::Item { item, .. } => item_name_of_id(*item),
                    ItemStack::Empty => None,
                })
                .collect();
            let falls = |name: &str| left.contains(&format!("minecraft:{name}").as_str());
            assert!(falls(fallen) && !falls(spared), "{gesture} : {left:?}");
            assert!(!registry.creatures.lock().herd.get(0).unwrap().is_saddled());
        }
    }

    #[test]
    fn un_petit_fige_et_garde_le_reste_apres_un_coup() {
        let (registry, world, _channels) = scene(1);
        let pos = [4.5, -60.0, 0.5];
        let cow = registry.spawn_creature("minecraft:cow", pos).unwrap();
        registry.creatures.lock().herd.get_mut(0).unwrap().age = -100;
        let dandelion = item_id_of_name("minecraft:golden_dandelion").unwrap();
        let touched = registry.creatures.touch(&registry, &world, cow, dandelion);
        assert!(touched.is_some());
        strike(&registry, cow, 1.0);
        run(&registry, &world, 5);
        let store = registry.creatures.lock();
        let calf = store.herd.get(0).unwrap();
        assert!(calf.health < calf.most_health() && calf.credit.is_some());
        let bytes = record::write(calf, None, &Default::default()).unwrap();
        let back = record::read(&bytes, Random::seeded(0)).unwrap().creature;
        for calf in [calf, &back] {
            assert!(calf.care.locked && calf.care.kept);
            assert_eq!((calf.age, calf.flinch), (-24_000, 5));
        }
        assert_eq!(back.credit, calf.credit);
    }

    #[test]
    fn un_renfort_appele_en_difficile_se_montre_et_vise_le_joueur() {
        for (difficulty, called) in [(Difficulty::Hard, 1), (Difficulty::Normal, 0)] {
            let (registry, world, mut channels) = scene(1);
            registry.set_overworld_time(18_000);
            registry.set_gamemode(1, 0);
            registry.update_difficulty(|state| {
                state.value = difficulty;
                true
            });
            let pos = [4.5, -60.0, 0.5];
            let id = registry.spawn_creature("minecraft:zombie", pos).unwrap();
            let odds = Attribute::SpawnReinforcements;
            let sure = |zombie: &mut Creature| zombie.attributes.set_base(odds, 1.0);
            {
                let mut store = registry.creatures.lock();
                (store.rng, store.dice) = (1, Random::seeded(1));
                let zombie = store.herd.get_mut(0).unwrap();
                sure(zombie);
                zombie.dice = Random::seeded(1);
            }
            run(&registry, &world, 1);
            packets(&mut channels[0]);
            for _ in 0..15 {
                strike(&registry, id, 1.0);
                run(&registry, &world, 11);
                if registry.creatures.lock().herd.len() > 1 {
                    break;
                }
            }
            let found = ids(&packets(&mut channels[0]));
            let count = |wanted: i32| found.iter().filter(|id| **id == wanted).count();
            assert_eq!(count(play_cb::ADD_ENTITY), called);
            let store = registry.creatures.lock();
            assert_eq!(
                (store.herd.len(), store.links.len()),
                (1 + called, 1 + called)
            );
            for slot in 0..=called {
                let zombie = store.herd.get(slot).unwrap();
                assert_eq!(zombie.id, store.links[slot].presence.id());
                assert_eq!(zombie.hunt.quarry, Some(Quarry::Player(1)));
            }
        }
    }

    #[test]
    fn une_bete_morte_ou_partie_ne_rend_rien_de_plus() {
        let (registry, _world, _channels) = scene(1);
        let pos = [4.5, -60.0, 0.5];
        let pig = registry.spawn_creature("minecraft:pig", pos).unwrap();
        strike(&registry, pig, 50.0);
        let left: Vec<ItemStack> = registry.items.stacks();
        let points = registry.orbs.points();
        assert_eq!(left.len(), 1);
        assert!((1..=3).contains(&points));
        assert!(!registry.creatures.target(pig).unwrap().alive);
        strike(&registry, pig, 50.0);
        registry.creatures.lock().links[0].gone = true;
        strike(&registry, pig, 50.0);
        assert_eq!(registry.items.stacks(), left);
        assert_eq!(registry.orbs.points(), points);
    }

    #[test]
    #[ignore = "mesure de cout, a lancer en release avec --ignored --nocapture"]
    fn cout_d_un_coup() {
        let (registry, _world, _channels) = scene(2);
        let spawn = |index: usize| {
            let kind = ["cow", "pig", "sheep", "chicken"][index % 4];
            let side = |rank: usize| rank as f64 * 1.5 - 24.0;
            let pos = [side(index % 32), -60.0, side(index / 32)];
            let name = format!("minecraft:{kind}");
            registry.spawn_creature(&name, pos).unwrap()
        };
        let herd: Vec<i32> = (0..1000).map(spawn).collect();
        for (label, amount) in [("blessure", 1.0), ("mort", 50.0), ("déjà morte", 1.0)] {
            let start = std::time::Instant::now();
            for id in &herd {
                strike(&registry, *id, amount);
            }
            let mean = start.elapsed().as_secs_f64() * 1.0e6 / herd.len() as f64;
            println!("{label} : {mean:.1} us par coup");
        }
        let struck = registry.creatures.target(herd[500]).unwrap();
        let start = std::time::Instant::now();
        let near = (0..herd.len()).map(|_| brushed(&registry, 1, struck.feet, &struck).len());
        let found = near.sum::<usize>() / herd.len();
        let mean = start.elapsed().as_secs_f64() * 1.0e6 / herd.len() as f64;
        println!("balayage, {found} cibles : {mean:.1} us par recherche");
    }
}
