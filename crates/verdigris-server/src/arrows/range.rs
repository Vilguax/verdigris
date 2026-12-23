use std::sync::Arc;

use verdigris_protocol::collision::Aabb;
use verdigris_protocol::damage::ARROW;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::survival::{SOUND_SOURCE_NEUTRAL, SoundAt, packet_ids, sound_payload};
use verdigris_protocol::{ItemStack, SOUND_EVENT_REGISTRY, game_event_payload, static_registry_id};

use super::Listener;
use super::flight::{Field, Ruling, SCORCH_TICKS, Sound, Strike};
use crate::assault::{Assault, Manner, Reply};
use crate::creatures::{Ground, Terrain};
use crate::presence::distance_squared;
use crate::registry::{OutboundSender, PlayerRegistry};
use crate::sounds::SOUND_RANGE;
use crate::target::{Prey, Target};
use crate::teleport::next_rand;
use crate::vitals::{Attacker, DamageSource};
use crate::{frame_arc, push_frame};

const ARROW_HIT_PLAYER: u8 = 6;

pub(super) struct Order {
    pub(super) victim: u128,
    pub(super) source: DamageSource,
    pub(super) amount: f32,
    pub(super) assault: Arc<Assault>,
}

pub(super) struct Range<'a> {
    pub(super) registry: &'a PlayerRegistry,
    pub(super) ground: &'a Ground<'a>,
    pub(super) fighters: &'a [(i32, Target)],
    pub(super) listeners: &'a [Listener],
    pub(super) verdicts: &'a OutboundSender,
    pub(super) orders: &'a mut Vec<Order>,
    pub(super) rng: &'a mut u64,
    pub(super) id: i32,
    pub(super) owner: Option<u128>,
}

impl Range<'_> {
    pub(super) fn author(&self) -> Option<(Prey, Attacker)> {
        let uuid = self.owner?;
        let known = |(_, fighter): &&(i32, Target)| fighter.prey == Prey::Player(uuid);
        if let Some((entity_id, fighter)) = self.fighters.iter().find(known) {
            let attacker = Attacker {
                entity_id: *entity_id,
                is_player: true,
            };
            return Some((fighter.prey, attacker));
        }
        let entity_id = self.registry.creatures.find(uuid)?;
        let attacker = Attacker {
            entity_id,
            is_player: false,
        };
        Some((Prey::Creature(entity_id), attacker))
    }

    pub(super) fn congratulate(&self, victim: Prey) {
        let Some((author, attacker)) = self.author() else {
            return;
        };
        if author == victim {
            return;
        }
        let archer = self
            .listeners
            .iter()
            .find(|listener| listener.id == attacker.entity_id);
        let payload = game_event_payload(ARROW_HIT_PLAYER, 0.0);
        if let Some(archer) = archer
            && let Some(frame) = frame_arc(play_cb::GAME_EVENT, &payload)
        {
            push_frame(std::slice::from_ref(&archer.sender), &frame);
        }
    }

    fn spares_players(&self) -> bool {
        !self.registry.pvp()
            && self
                .author()
                .is_some_and(|(_, attacker)| attacker.is_player)
    }
}

impl Field for Range<'_> {
    fn state(&self, at: [i32; 3]) -> i32 {
        self.ground.state(at)
    }

    fn around(&self, area: &Aabb) -> Vec<Target> {
        let near = self.fighters.iter().map(|(_, fighter)| fighter);
        let near = near.filter(|fighter| area.intersects(&fighter.bounds()));
        let mut found: Vec<Target> = near.cloned().collect();
        if !found.is_empty() && self.spares_players() {
            found.clear();
        }
        found.extend(self.registry.creatures.within(area));
        found
    }

    fn shooter(&self, prey: Prey) -> Option<Aabb> {
        match prey {
            Prey::Creature(id) => self.registry.creatures.bounds_of(id),
            Prey::Player(_) => {
                let mut fighters = self.fighters.iter().map(|(_, fighter)| fighter);
                let shooter = fighters.find(|fighter| fighter.prey == prey);
                shooter.map(Target::bounds)
            }
        }
    }

    fn strike(&mut self, strike: &Strike) -> Ruling {
        let author = self.author();
        let source = DamageSource {
            kind: ARROW,
            cause: author.map(|(_, attacker)| attacker),
            direct: Some(self.id),
            position: None,
        };
        let author = author.map(|(author, _)| author);
        match strike.prey {
            Prey::Creature(id) => {
                let creatures = &self.registry.creatures;
                creatures.shoot(self.registry, id, strike, source, author)
            }
            Prey::Player(victim) => {
                self.orders.push(Order {
                    victim,
                    source,
                    amount: strike.amount,
                    assault: Arc::new(Assault {
                        author: author.unwrap_or(Prey::Creature(self.id)),
                        origin: strike.at,
                        yaw: 0.0,
                        manner: Manner::Shot(*strike),
                        breach: 0.0,
                        disables_shield: 0.0,
                        ignition: if strike.burning { SCORCH_TICKS } else { 0 },
                        reply: Some(Reply {
                            sender: self.verdicts.clone(),
                            ticket: self.id as u64,
                        }),
                        answered: Default::default(),
                    }),
                });
                Ruling::Awaited
            }
        }
    }

    fn play(&mut self, at: [f64; 3], sound: Sound) {
        let Some(event_id) = static_registry_id(SOUND_EVENT_REGISTRY, sound.name) else {
            return;
        };
        let near =
            |listener: &&Listener| distance_squared(listener.pos, at) < SOUND_RANGE * SOUND_RANGE;
        let mut near = self.listeners.iter().filter(near).peekable();
        if near.peek().is_none() {
            return;
        }
        let payload = sound_payload(&SoundAt {
            event_id,
            source: SOUND_SOURCE_NEUTRAL,
            pos: at,
            volume: sound.volume,
            pitch: sound.pitch,
            seed: next_rand(self.rng) as i64,
        });
        if let Some(frame) = frame_arc(packet_ids::clientbound::SOUND, &payload) {
            for listener in near {
                push_frame(std::slice::from_ref(&listener.sender), &frame);
            }
        }
    }

    fn drop(&mut self, at: [f64; 3], stack: ItemStack) {
        self.registry.items.pop(at, stack);
    }
}
