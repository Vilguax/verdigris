use super::super::gear::MAIN_HAND;
use super::super::health::{Hit, hurt};
use super::super::quarry::Quarry;
use super::super::spoils::Toll;
use super::{Creatures, Store, hand_over};
use crate::arrows::{Ruling, SCORCH_TICKS, Strike};
use crate::attributes::Attribute;
use crate::player::ItemSlot;
use crate::registry::PlayerRegistry;
use crate::target::Prey;
use crate::vitals::DamageSource;

const ELUSIVE: &str = "minecraft:enderman";
const BELOW_EYE: f64 = 0.1_f32 as f64;

impl Store {
    fn kind_of(&self, by: Option<Prey>) -> Option<i32> {
        let Some(Prey::Creature(id)) = by else {
            return None;
        };
        Some(self.herd.get(self.slot_of(id)?)?.species.entity_type())
    }
}

impl Creatures {
    pub(crate) fn uuid_of(&self, id: i32) -> Option<u128> {
        let store = self.lock();
        let link = store.links.get(store.slot_of(id)?)?;
        Some(link.presence.uuid())
    }

    pub(crate) fn find(&self, uuid: u128) -> Option<i32> {
        let store = self.lock();
        let mut links = store.links.iter().filter(|link| !link.gone);
        let link = links.find(|link| link.presence.uuid() == uuid)?;
        Some(link.presence.id())
    }

    pub(crate) fn draw(&self, id: i32) -> Option<([f64; 3], Option<ItemSlot>)> {
        let store = self.lock();
        let archer = store.herd.get(store.slot_of(id)?)?;
        let [x, y, z] = archer.pos;
        let height = y + f64::from(archer.build().eye) - BELOW_EYE;
        let bow = archer.gear.at(MAIN_HAND).map(|piece| piece.item.clone());
        Some(([x, height, z], bow))
    }

    pub(crate) fn shoot(
        &self,
        registry: &PlayerRegistry,
        id: i32,
        strike: &Strike,
        source: DamageSource,
        by: Option<Prey>,
    ) -> Ruling {
        let now = registry.time_snapshot().0;
        let mut guard = self.lock();
        let store = &mut *guard;
        let Some(slot) = store.slot_of(id) else {
            return Ruling::Ignored;
        };
        let slayer = store.kind_of(by);
        let Some(victim) = store.herd.get_mut(slot) else {
            return Ruling::Ignored;
        };
        victim.now = now;
        victim.difficulty = registry.difficulty().value;
        let calm = victim.burning;
        if strike.burning {
            victim.burning = calm.max(SCORCH_TICKS);
        }
        if victim.species.name == ELUSIVE {
            return Ruling::Ignored;
        }
        let behind = std::array::from_fn(|axis| victim.pos[axis] - strike.course[axis]);
        let hit = Hit {
            slayer,
            source,
            amount: strike.amount,
            origin: Some(behind),
            by: by.map(Quarry::from),
            weapon: None,
        };
        let mut toll = Toll {
            notes: &mut store.notes,
            dice: &mut store.dice,
            sequences: &registry.sequences,
        };
        if !hurt(victim, &hit, &mut toll) {
            victim.burning = calm;
            return Ruling::Refused;
        }
        let held = victim.attributes.value(Attribute::KnockbackResistance);
        if let Some(shove) = strike.shove(held) {
            for (speed, push) in victim.velocity.iter_mut().zip(shove) {
                *speed += push;
            }
            victim.shoved = true;
        }
        let at = victim.pos;
        store.tell(slot, at);
        let gifts = std::mem::take(&mut store.gifts);
        drop(guard);
        for gift in gifts {
            hand_over(registry, gift);
        }
        Ruling::Accepted
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc::UnboundedReceiver;
    use verdigris_protocol::play::packet_ids::clientbound as play_cb;
    use verdigris_protocol::survival::packet_ids::clientbound as survival_cb;
    use verdigris_protocol::{ItemStack, World, item_id_of_name};

    use super::super::super::coat::Attire;
    use super::super::super::creature::Creature;
    use super::super::super::random::Random;
    use super::super::super::species::Species;
    use super::super::super::strangers::anyone;
    use super::*;
    use crate::arrows::Shot;
    use crate::difficulty::Difficulty;
    use crate::enchants::tests::enchanted;
    use crate::presence::scene::{ids, packets, scene};
    use crate::registry::Outbound;

    const HERE: [f64; 3] = [6.5, -60.0, 0.5];
    const BASE: f64 = 0.4_f32 as f64;

    struct Range {
        registry: PlayerRegistry,
        world: World,
        channels: Vec<UnboundedReceiver<Outbound>>,
    }

    impl Range {
        fn with(name: &str) -> (Self, i32) {
            let (registry, world, channels) = scene(1);
            let id = registry.spawn_creature(name, HERE).unwrap();
            let range = Range {
                registry,
                world,
                channels,
            };
            (range, id)
        }

        fn change<R>(&self, act: impl FnOnce(&mut Creature) -> R) -> R {
            act(self.registry.creatures.lock().herd.get_mut(0).unwrap())
        }

        fn shoot(&mut self, shooter: Option<Prey>, levels: &[(&str, i32)]) -> Vec<i32> {
            let bow = item_id_of_name("minecraft:bow").unwrap();
            let shot = Shot {
                shooter,
                weapon: Some(enchanted(bow, levels)),
                ..Shot::new([0.5, -59.2, 0.5], [1.0, 0.0, 0.0], 3.0, 0.0)
            };
            self.registry.arrows.launch(&self.registry, shot).unwrap();
            for _ in 0..2 {
                self.registry.arrows.tick(&self.registry, &self.world);
            }
            ids(&packets(&mut self.channels[0]))
        }
    }

    #[test]
    fn une_fleche_blesse_brule_et_pousse_puis_le_delai_la_renvoie() {
        let (mut range, _) = Range::with("minecraft:cow");
        let levels = [("power", 1), ("punch", 2), ("flame", 1)];
        let told = range.shoot(Some(Prey::Player(1)), &levels);
        let last = [survival_cb::SOUND, play_cb::REMOVE_ENTITIES];
        assert!(told.ends_with(&last), "{told:?}");
        assert!(!told.contains(&play_cb::GAME_EVENT));
        let velocity = range.change(|cow| {
            assert_eq!((cow.health, cow.burning), (1.0, SCORCH_TICKS));
            assert!(cow.shoved && cow.credit.is_some());
            cow.burning = 7;
            cow.velocity
        });
        let [x, _, z] = velocity;
        assert!((x - BASE - 1.2).abs() < 1.0e-9 && z == 0.0, "{velocity:?}");
        let told = range.shoot(Some(Prey::Player(1)), &[("flame", 1)]);
        assert!(!told.contains(&play_cb::REMOVE_ENTITIES), "renvoyée");
        range.change(|cow| {
            assert_eq!((cow.health, cow.burning), (1.0, 7));
            assert_eq!(cow.velocity, velocity);
            (cow.guard, cow.health, cow.burning) = (0, 10.0, 300);
        });
        range.shoot(None, &[("flame", 1)]);
        assert_eq!(range.change(|cow| cow.burning), 300, "feu plus long gardé");
        range.change(|cow| {
            (cow.guard, cow.last_blow, cow.shoved) = (20, 1.0, false);
            cow.velocity = [0.0; 3];
        });
        range.shoot(None, &[("punch", 1)]);
        range.change(|cow| {
            assert!(cow.shoved, "coup partiel : la Frappe seule");
            assert_eq!(cow.velocity, [0.6, 0.1, 0.0]);
        });
    }

    #[test]
    fn un_zombie_en_veut_a_son_tireur_et_appelle_du_renfort() {
        for archer in [None, Some(Prey::Player(1)), Some(Prey::Creature(0))] {
            let (mut range, _) = Range::with("minecraft:zombie");
            let far = [0.5, -60.0, 20.5];
            let archer = archer.map(|archer| match archer {
                Prey::Player(_) => archer,
                Prey::Creature(_) => {
                    let beast = range.registry.spawn_creature("minecraft:cow", far);
                    Prey::Creature(beast.unwrap())
                }
            });
            range.registry.update_difficulty(|state| {
                state.value = Difficulty::Hard;
                true
            });
            range.change(|zombie| {
                let odds = Attribute::SpawnReinforcements;
                zombie.attributes.set_base(odds, 1.0);
            });
            range.shoot(archer, &[]);
            let foe = archer.map(Quarry::from);
            range.change(|zombie| {
                assert_eq!((zombie.hunt.foe, zombie.hunt.call), (foe, foe));
            });
        }
    }

    #[test]
    fn la_resistance_au_recul_retient_la_frappe() {
        let (mut range, _) = Range::with("minecraft:cow");
        range.change(|cow| {
            cow.attributes.set_base(Attribute::KnockbackResistance, 1.0);
        });
        range.shoot(None, &[("punch", 2)]);
        assert_eq!(range.change(|cow| cow.velocity[0]), 0.0);
    }

    #[test]
    fn une_bete_tuee_paie_le_joueur_et_personne_d_autre() {
        for (shooter, paid) in [(Some(Prey::Player(1)), true), (None, false)] {
            let (mut range, pig) = Range::with("minecraft:pig");
            range.shoot(shooter, &[("power", 5)]);
            assert!(!range.registry.creatures.target(pig).unwrap().alive);
            assert_eq!(range.registry.orbs.points() > 0, paid);
            assert_eq!(range.registry.items.stacks().len(), 1);
        }
    }

    #[test]
    fn la_fleche_d_un_squelette_vaut_un_disque_au_creeper() {
        for (kind, spoils) in [("skeleton", 1), ("cow", 0)] {
            let (mut range, _) = Range::with("minecraft:creeper");
            let far = [0.5, -60.0, 20.5];
            let archer = Creature::new(anyone(kind), far, 0.0, Random::seeded(0));
            let archer = range.registry.creatures.lock().add(archer).unwrap();
            range.change(|creeper| creeper.health = 1.0);
            range.shoot(Some(Prey::Creature(archer)), &[]);
            let stacks = range.registry.items.stacks();
            let powder = item_id_of_name("minecraft:gunpowder").unwrap();
            let is_powder = |stack: &&ItemStack| matches!(stack, ItemStack::Item { item, .. } if *item == powder);
            let discs = stacks.len() - stacks.iter().filter(is_powder).count();
            assert_eq!(discs, spoils, "{kind}");
        }
    }

    #[test]
    fn l_enderman_laisse_passer_la_fleche_et_garde_le_feu() {
        let (mut range, _) = Range::with("minecraft:zombie");
        range.change(|zombie| {
            zombie.species = Box::leak(Box::new(Species {
                name: ELUSIVE,
                young_voice: None,
                attire: Attire::Bare,
                ..*zombie.species
            }));
        });
        let told = range.shoot(None, &[("flame", 1)]);
        assert!(!told.contains(&play_cb::REMOVE_ENTITIES));
        range.change(|enderman| {
            assert_eq!(enderman.health, enderman.most_health());
            assert_eq!((enderman.burning, enderman.velocity[0]), (100, 0.0));
        });
    }

    #[test]
    fn une_creature_se_retrouve_par_son_identite() {
        let (range, id) = Range::with("minecraft:cow");
        let creatures = &range.registry.creatures;
        let uuid = creatures.uuid_of(id).unwrap();
        assert_eq!(creatures.find(uuid), Some(id));
        assert_eq!(
            (creatures.find(uuid ^ 1), creatures.uuid_of(id + 1)),
            (None, None)
        );
        creatures.lock().links[0].gone = true;
        assert_eq!((creatures.find(uuid), creatures.uuid_of(id)), (None, None));
    }
}
