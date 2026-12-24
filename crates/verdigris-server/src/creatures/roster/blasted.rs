use verdigris_protocol::{ItemStack, item_id_of_name};

use super::super::creature::{Creature, Note};
use super::super::health::{Hit, hurt};
use super::super::quarry::Quarry;
use super::super::species::Species;
use super::super::spoils::Toll;
use super::{Creatures, Store, hand_over};
use crate::attributes::Attribute;
use crate::registry::PlayerRegistry;
use crate::rules::Rule;
use crate::simulation::explosion::{Blast, Shock, Target, Who};
use crate::target::Prey;

const HEADS: [(&str, &str); 5] = [
    ("minecraft:creeper", "minecraft:creeper_head"),
    ("minecraft:piglin", "minecraft:piglin_head"),
    ("minecraft:skeleton", "minecraft:skeleton_skull"),
    (
        "minecraft:wither_skeleton",
        "minecraft:wither_skeleton_skull",
    ),
    ("minecraft:zombie", "minecraft:zombie_head"),
];

fn head_of(species: &Species) -> Option<ItemStack> {
    let known = HEADS.iter().find(|(owner, _)| *owner == species.name);
    let item = item_id_of_name(known?.1)?;
    Some(ItemStack::new(item, 1))
}

fn exposed(creature: &Creature) -> Target {
    let [x, y, z] = creature.pos;
    Target {
        who: Who::Creature(creature.id),
        feet: creature.pos,
        aim: [x, y + f64::from(creature.build().eye), z],
        bounds: creature.bounds(),
    }
}

impl Creatures {
    pub(crate) fn exposed(&self) -> Vec<Target> {
        let store = self.lock();
        let order = store.herd.in_order();
        let herd = order.iter().filter_map(|&slot| store.herd.get(slot));
        herd.map(exposed).collect()
    }

    pub(crate) fn batter(&self, registry: &PlayerRegistry, shock: &Shock) {
        let struck = shock
            .hits
            .iter()
            .any(|blow| matches!(blow.who, Who::Creature(_)));
        if !struck {
            return;
        }
        let by = shock.source.cause.and_then(|author| {
            if author.is_player {
                let foe = registry.foe(author.entity_id)?;
                return Some(Quarry::Player(foe.uuid));
            }
            Some(Prey::Creature(author.entity_id).into())
        });
        let now = registry.time_snapshot().0;
        let difficulty = registry.difficulty().value;
        let yields = registry.rules.allows(Rule::MobDrops);
        let mut beheads = shock.beheads && yields;
        let mut guard = self.lock();
        let store = &mut *guard;
        for blow in &shock.hits {
            let Who::Creature(id) = blow.who else {
                continue;
            };
            let Some(slot) = store.slot_of(id) else {
                continue;
            };
            let Some(victim) = store.herd.get_mut(slot) else {
                continue;
            };
            victim.now = now;
            victim.difficulty = difficulty;
            let hit = Hit {
                source: shock.source,
                amount: blow.amount,
                origin: Some(shock.center),
                by,
                weapon: None,
                slayer: None,
            };
            let mut toll = Toll {
                notes: &mut store.notes,
                dice: &mut store.dice,
                sequences: &registry.sequences,
                yields,
            };
            let slain = hurt(victim, &hit, &mut toll) && !victim.is_alive();
            if slain
                && beheads
                && let Some(stack) = head_of(victim.species)
            {
                beheads = false;
                let at = victim.pos;
                store.notes.insert(0, Note::Drop { at, stack });
            }
            let yielded = 1.0 - victim.attributes.value(Attribute::BlastResistance);
            for (speed, push) in victim.velocity.iter_mut().zip(blow.push) {
                *speed += push * yielded;
            }
            victim.shoved = true;
            let at = victim.pos;
            store.tell(slot, at);
        }
        let gifts = std::mem::take(&mut store.gifts);
        drop(guard);
        for gift in gifts {
            hand_over(registry, gift);
        }
    }

    pub(crate) fn detonate(&self, id: i32, charged: bool) -> Option<Blast> {
        let mut store = self.lock();
        let slot = store.slot_of(id)?;
        store.herd.get_mut(slot)?.fuse.charged = charged;
        let blast = store.burst(slot);
        let link = &mut store.links[slot];
        link.presence.broadcast(link.presence.removal_frame());
        link.gone = true;
        store.sweep();
        blast
    }
}

impl Store {
    pub(super) fn burst(&mut self, slot: usize) -> Option<Blast> {
        let id = self.links.get(slot)?.presence.id();
        self.keep_name_of(id);
        let Creature { pos, fuse, .. } = self.herd.get(slot)?;
        Some(Blast::of_creature(id, *pos, fuse.power(), fuse.charged))
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::World;
    use verdigris_protocol::damage::PLAYER_EXPLOSION;

    use super::super::super::gear::{PLACES, Piece};
    use super::*;
    use crate::difficulty::Difficulty;
    use crate::enchants::tests::enchanted;
    use crate::presence::scene::scene;
    use crate::simulation::explosion::Hit as Blow;
    use crate::vitals::{Attacker, DamageSource};

    const HERE: [f64; 3] = [4.5, -60.0, 0.5];
    const PUSH: [f64; 3] = [0.5, 0.25, -0.125];
    const ZOMBIE_EYE: f64 = 1.74_f32 as f64;

    fn shock(id: i32, amount: f32) -> Shock {
        Shock {
            center: [2.5, -60.0, 0.5],
            power: 3.0,
            cells: 0,
            crater: false,
            source: DamageSource::environment(PLAYER_EXPLOSION),
            beheads: false,
            hits: vec![Blow {
                who: Who::Creature(id),
                amount,
                push: PUSH,
            }],
        }
    }

    fn zombie(prepare: impl FnOnce(&mut Creature)) -> (PlayerRegistry, World, i32) {
        let (registry, world, _channels) = scene(0);
        let id = registry.spawn_creature("minecraft:zombie", HERE).unwrap();
        prepare(registry.creatures.lock().herd.get_mut(0).unwrap());
        (registry, world, id)
    }

    fn after(registry: &PlayerRegistry) -> (f32, [f64; 3]) {
        let store = registry.creatures.lock();
        let zombie = store.herd.get(0).unwrap();
        (zombie.health, zombie.velocity)
    }

    #[test]
    fn le_souffle_pousse_meme_sans_blesser_et_selon_la_resistance() {
        let (registry, _world, id) = zombie(|zombie| {
            zombie.guard = 20;
            zombie.last_blow = 100.0;
        });
        registry.creatures.batter(&registry, &shock(id, 8.0));
        assert_eq!(after(&registry), (20.0, PUSH));
        assert!(registry.creatures.lock().herd.get(0).unwrap().shoved);

        let (registry, _world, id) = zombie(|zombie| {
            zombie.attributes.set_base(Attribute::BlastResistance, 0.5);
        });
        registry.creatures.batter(&registry, &shock(id, 1.0));
        assert_eq!(after(&registry).1, PUSH.map(|side| side * 0.5));
    }

    #[test]
    fn l_auteur_du_souffle_devient_l_ennemi_et_fait_appeler_du_renfort() {
        for (entity_id, foe) in [
            (1, Quarry::Player(1)),
            (77, Quarry::from(Prey::Creature(77))),
        ] {
            let (registry, _world, _channels) = scene(1);
            registry.update_difficulty(|state| {
                state.value = Difficulty::Hard;
                true
            });
            let id = registry.spawn_creature("minecraft:zombie", HERE).unwrap();
            let odds = Attribute::SpawnReinforcements;
            let sure = |zombie: &mut Creature| zombie.attributes.set_base(odds, 1.0);
            sure(registry.creatures.lock().herd.get_mut(0).unwrap());
            let mut shock = shock(id, 1.0);
            shock.source.cause = Some(Attacker {
                entity_id,
                is_player: entity_id == 1,
            });
            registry.creatures.batter(&registry, &shock);
            let store = registry.creatures.lock();
            let hunt = &store.herd.get(0).unwrap().hunt;
            assert_eq!((hunt.foe, hunt.call), (Some(foe), Some(foe)));
        }
    }

    #[test]
    fn le_souffle_vise_les_yeux() {
        let (registry, _world, id) = zombie(|_| {});
        let [target] = registry.creatures.exposed().try_into().unwrap();
        let [x, y, z] = HERE;
        assert_eq!((target.who, target.feet), (Who::Creature(id), HERE));
        assert_eq!(target.aim, [x, y + ZOMBIE_EYE, z]);
    }

    #[test]
    fn la_tete_vient_du_coup_mortel_seulement() {
        let heads = |amounts: &[f32], drops: i32| {
            let (registry, _world, id) = zombie(|_| {});
            registry.rules.set(Rule::MobDrops, drops);
            for amount in amounts {
                let mut shock = shock(id, *amount);
                shock.beheads = true;
                registry.creatures.batter(&registry, &shock);
            }
            let head = ItemStack::new(item_id_of_name("minecraft:zombie_head").unwrap(), 1);
            let stacks = registry.items.stacks();
            stacks.iter().filter(|stack| **stack == head).count()
        };
        assert_eq!(
            [heads(&[1.0], 1), heads(&[50.0], 1), heads(&[50.0, 60.0], 1)],
            [0, 1, 1]
        );
        assert_eq!(heads(&[50.0], 0), 0);
    }

    #[test]
    fn la_protection_contre_les_explosions_compte() {
        let left = |level: i32| {
            let (registry, _world, id) = zombie(|zombie| {
                let item = item_id_of_name("minecraft:leather_chestplate").unwrap();
                let worn = [("blast_protection", level)];
                let worn = enchanted(item, if level > 0 { &worn } else { &[] });
                let chest = PLACES.iter().position(|place| *place == "chest").unwrap();
                zombie.wear(chest, Some(Piece::usual(worn)));
            });
            registry.creatures.batter(&registry, &shock(id, 15.0));
            20.0 - after(&registry).0
        };
        let (bare, covered) = (left(0), left(4));
        assert!(
            (covered / bare - (1.0 - 8.0 / 25.0)).abs() < 1.0e-5,
            "{bare} {covered}"
        );
    }

    #[test]
    fn une_creature_qui_explose_part_aussitot_et_garde_son_nom() {
        let (registry, _world, id) = zombie(|_| {});
        let name = registry.creatures.foe(id);
        assert!(name.is_some());
        assert!(!registry.detonate(id + 1, false));
        assert!(registry.detonate(id, true));
        assert!(registry.creatures.target(id).is_none());
        assert_eq!(registry.creatures.lock().herd.len(), 0);
        assert_eq!(registry.creatures.foe(id), name);
        let blast = registry.blasts.lock().unwrap().pop().unwrap();
        assert_eq!((blast.center, blast.power, blast.by), (HERE, 6.0, Some(id)));
        assert!(!registry.detonate(id, true), "une seule fois");
        for _ in 0..2 * 64 {
            let id = registry.spawn_creature("minecraft:cow", HERE).unwrap();
            registry.detonate(id, false);
        }
        assert_eq!(registry.creatures.foe(id), None, "mémoire bornée");
        assert_eq!(registry.creatures.lock().departed.len(), 64);
    }
}
