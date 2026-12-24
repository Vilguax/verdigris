use std::sync::OnceLock;

use verdigris_protocol::physics_tables::block_has_tag;
use verdigris_protocol::survival::SOUND_SOURCE_BLOCKS;
use verdigris_protocol::{
    AIR_STATE, BlockPos, Component, Direction, GameMode, ItemStack, State, UseItemOn, WORLD_MAX_Y,
    WORLD_MIN_Y, World, block_of_state, is_air, item_id_of_name, property_of, system_chat_payload,
    with_property,
};

use crate::item_slot::{slot_of, stack_of};
use crate::placement::offset;
use crate::player::{ActionResult, ItemSlot, PlayerState, index_to_menu_slot, write_tracked};
use crate::presence::unit;
use crate::rules::Rule;
use crate::simulation::fire;
use crate::simulation::tnt::{self, Primer};
use crate::sounds::{Noise, middle, play_to_others};
use crate::survival::send;
use crate::transport::ClientStream as TcpStream;
use crate::vitals::Attacker;
use crate::{Framing, Session, SlotWrite, emit_slot_writes, play_cb};

const OFFHAND_CASE: i16 = 45;
const DUD: &str = "block.minecraft.tnt.disabled";
const LIT_TAGS: [&str; 3] = [
    "minecraft:campfires",
    "minecraft:candles",
    "minecraft:candle_cakes",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lighter {
    Steel,
    Charge,
}

pub(crate) enum Spark {
    Lit {
        lighter: Lighter,
        at: BlockPos,
        slot: Option<SlotWrite>,
        primes: bool,
    },
    Dud,
}

impl Lighter {
    fn of(item: i32) -> Option<Lighter> {
        static ITEMS: OnceLock<[Option<i32>; 2]> = OnceLock::new();
        let [steel, charge] = *ITEMS.get_or_init(|| {
            ["minecraft:flint_and_steel", "minecraft:fire_charge"].map(item_id_of_name)
        });
        if steel == Some(item) {
            Some(Lighter::Steel)
        } else if charge == Some(item) {
            Some(Lighter::Charge)
        } else {
            None
        }
    }

    fn noise(self, at: BlockPos, rng: &mut u64) -> Noise {
        let mut draw = || unit(rng) as f32;
        let (name, pitch) = match self {
            Lighter::Steel => ("minecraft:item.flintandsteel.use", draw() * 0.4 + 0.8),
            Lighter::Charge => (
                "minecraft:item.firecharge.use",
                (draw() - draw()) * 0.2 + 1.0,
            ),
        };
        Noise {
            name,
            source: SOUND_SOURCE_BLOCKS,
            at: middle(at),
            pitch,
        }
    }

    fn spend(self, held: ItemSlot) -> Option<ItemSlot> {
        match self {
            Lighter::Charge if held.count <= 1 => None,
            Lighter::Charge => Some(held.with_count(held.count - 1)),
            Lighter::Steel if !held.components.is_damageable(held.item) => Some(held),
            Lighter::Steel => {
                let damage = held.components.damage() + 1;
                (damage < held.components.max_damage(held.item)).then(|| ItemSlot {
                    components: held.components.with_damage(damage),
                    ..held
                })
            }
        }
    }
}

fn lit(state: i32) -> Option<i32> {
    let block = block_of_state(state);
    let dry = property_of(state, "waterlogged") != Some("true");
    let cold = property_of(state, "lit") == Some("false");
    let lights = cold && dry && LIT_TAGS.iter().any(|tag| block_has_tag(block, tag));
    lights
        .then(|| with_property(state, "lit", "true"))
        .flatten()
}

fn flame_on(world: &World, pos: BlockPos) -> Option<i32> {
    let mut read = |at: BlockPos| world.state_at(at.x, at.y, at.z);
    if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&pos.y) || !is_air(i32::from(read(pos))) {
        return None;
    }
    let flame = fire::flame_at(&mut read, pos, 0);
    fire::holds(&mut read, pos, flame).then_some(i32::from(flame))
}

impl PlayerState {
    pub(crate) fn strike(
        &mut self,
        world: &World,
        packet: &UseItemOn,
        face: Direction,
    ) -> Option<ActionResult> {
        if !matches!(self.mode, GameMode::Creative | GameMode::Survival)
            || !self.within_reach(packet.pos)
        {
            return None;
        }
        let case = match packet.hand {
            0 => index_to_menu_slot(self.inventory.selected),
            _ => OFFHAND_CASE,
        };
        let held = slot_of(self.window_slot(case))?;
        let lighter = Lighter::of(held.item)?;
        let clicked = packet.pos;
        let beside = offset(clicked, face);
        let state = i32::from(world.state_at(clicked.x, clicked.y, clicked.z));
        let explosive = tnt::is_tnt(state as u16);
        let primes = explosive && self.rules.allows(Rule::TntExplodes);
        if explosive && !primes {
            self.sparks.push(Spark::Dud);
        }
        let (at, flame) = match lit(state) {
            _ if primes => (clicked, i32::from(AIR_STATE)),
            Some(lit) => (clicked, lit),
            None => (beside, flame_on(world, beside)?),
        };
        let (mut changed, mut lost) = (Vec::new(), Vec::new());
        let author = self.entity_id;
        write_tracked(world, author, at, flame as u16, &mut changed, &mut lost);
        let slot = (self.mode == GameMode::Survival).then(|| {
            let stack: ItemStack = stack_of(lighter.spend(held));
            self.set_window_slot(case, stack.clone());
            SlotWrite {
                state: self.next_container_state_id(),
                case,
                stack,
            }
        });
        self.sparks.push(Spark::Lit {
            lighter,
            at,
            slot,
            primes,
        });
        let seen = |pos: BlockPos| (pos, i32::from(world.state_at(pos.x, pos.y, pos.z)));
        Some(ActionResult::Respond {
            updates: vec![seen(clicked), seen(beside)],
            changed,
            lost,
            ack: packet.sequence,
        })
    }
}

pub(crate) async fn publish(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    let mut writes = Vec::new();
    for spark in std::mem::take(&mut session.player.sparks) {
        let Spark::Lit {
            lighter,
            at,
            slot,
            primes,
        } = spark
        else {
            let line = system_chat_payload(&Component::translate(DUD), true);
            if send(stream, framing, play_cb::SYSTEM_CHAT, &line).await {
                return true;
            }
            continue;
        };
        if primes {
            let by = Attacker {
                entity_id: session.entity_id,
                is_player: true,
            };
            let primer = Primer { at, by };
            session.registry.primers.lock().unwrap().push(primer);
        } else {
            let noise = lighter.noise(at, &mut session.rng);
            play_to_others(session, &noise);
        }
        writes.extend(slot);
    }
    emit_slot_writes(stream, framing, state, &writes).await
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::default_state_of_name;

    use super::*;
    use crate::player::{Inventory, SPAWN};
    use crate::rules::RuleSet;

    const FLOOR: BlockPos = BlockPos { x: 2, y: -61, z: 0 };

    fn state(name: &str) -> i32 {
        default_state_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn holding(mode: GameMode, name: &str, count: i32) -> PlayerState {
        let mut inventory = Inventory::new();
        let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
        inventory.slots[0] = Some(ItemSlot::new(item, count));
        PlayerState::with_inventory(mode, SPAWN, inventory)
    }

    fn click(player: &mut PlayerState, world: &World, pos: BlockPos, face: i32) -> usize {
        let packet = UseItemOn {
            hand: 0,
            pos,
            face,
            cursor: [0.5; 3],
            inside: false,
            world_border_hit: false,
            sequence: 1,
        };
        let ActionResult::Respond { changed, .. } = player.handle_use_item_on(world, packet) else {
            panic!("sans reponse");
        };
        changed.len()
    }

    fn put(world: &World, pos: BlockPos, name: &str) {
        world.set_state(pos.x, pos.y, pos.z, state(name) as u16);
    }

    fn found(world: &World, pos: BlockPos) -> i32 {
        i32::from(world.state_at(pos.x, pos.y, pos.z))
    }

    #[test]
    fn steel_wears_and_a_charge_is_spent_except_in_creative() {
        let above = FLOOR.offset(0, 1, 0);
        let world = World::flat().unwrap();
        let mut alice = holding(GameMode::Survival, "flint_and_steel", 1);
        for wear in 1..=64 {
            world.set_state(above.x, above.y, above.z, AIR_STATE);
            assert_eq!(click(&mut alice, &world, FLOOR, 1), 1);
            assert_eq!(found(&world, above), state("fire"));
            let left = alice.inventory.slots[0].as_ref();
            assert_eq!(
                left.map(|slot| slot.components.damage()),
                (wear < 64).then_some(wear)
            );
        }
        assert_eq!(alice.sparks.len(), 64);
        let spends = |spark: &Spark| matches!(spark, Spark::Lit { slot: Some(_), .. });
        assert!(alice.sparks.iter().all(spends));

        for (mode, left) in [(GameMode::Survival, 2), (GameMode::Creative, 3)] {
            world.set_state(above.x, above.y, above.z, AIR_STATE);
            let mut bob = holding(mode, "fire_charge", 3);
            assert_eq!(click(&mut bob, &world, FLOOR, 1), 1);
            assert_eq!(bob.inventory.slots[0].as_ref().unwrap().count, left);
        }
    }

    #[test]
    fn a_flame_without_room_or_support_costs_nothing() {
        let world = World::flat().unwrap();
        let mut alice = holding(GameMode::Survival, "flint_and_steel", 1);
        put(&world, FLOOR.offset(0, 2, 0), "stone");
        put(&world, FLOOR.offset(0, 1, 1), "stone");
        for (pos, face) in [
            (FLOOR, 0),
            (FLOOR.offset(0, 2, 0), 4),
            (FLOOR.offset(0, 1, 1), 9),
            (FLOOR.offset(90, 0, 0), 1),
        ] {
            assert_eq!(click(&mut alice, &world, pos, face), 0, "{pos:?} {face}");
        }
        assert!(alice.sparks.is_empty());
        assert_eq!(
            alice.inventory.slots[0]
                .as_ref()
                .unwrap()
                .components
                .damage(),
            0
        );
        put(&world, FLOOR.offset(-1, 2, 0), "oak_planks");
        assert_eq!(click(&mut alice, &world, FLOOR.offset(0, 2, 0), 5), 0);
        assert_eq!(click(&mut alice, &world, FLOOR.offset(-1, 2, 0), 3), 1);
    }

    #[test]
    fn candles_and_campfires_light_up_in_place() {
        let world = World::flat().unwrap();
        for (name, lights) in [
            ("candle", true),
            ("cake", false),
            ("candle_cake", true),
            ("campfire", true),
        ] {
            let mut alice = holding(GameMode::Creative, "flint_and_steel", 1);
            let pos = FLOOR.offset(0, 1, 0);
            let dark = with_property(state(name), "lit", "false").unwrap_or(state(name));
            world.set_state(pos.x, pos.y, pos.z, dark as u16);
            click(&mut alice, &world, pos, 1);
            let lit = property_of(found(&world, pos), "lit") == Some("true");
            assert_eq!(lit, lights, "{name}");
            if let Some(sunk) = with_property(dark, "waterlogged", "true") {
                world.set_state(pos.x, pos.y, pos.z, sunk as u16);
                click(&mut alice, &world, pos, 1);
                assert_eq!(found(&world, pos), sunk, "{name}");
            }
        }
    }

    #[test]
    fn tnt_that_may_not_explode_stays_and_the_steel_lights_its_face() {
        let above = FLOOR.offset(0, 1, 0);
        for allowed in [true, false] {
            let world = World::flat().unwrap();
            put(&world, FLOOR, "tnt");
            let mut alice = holding(GameMode::Survival, "flint_and_steel", 1);
            alice.rules = RuleSet::default().with(Rule::TntExplodes, allowed.into());
            click(&mut alice, &world, FLOOR, 1);
            assert_eq!(found(&world, FLOOR) == state("tnt"), !allowed);
            assert_eq!(found(&world, above) == state("fire"), !allowed);
            let lit = |spark: &Spark| matches!(spark, Spark::Lit { primes, .. } if *primes);
            let duds = alice
                .sparks
                .iter()
                .filter(|spark| matches!(spark, Spark::Dud));
            assert_eq!(duds.count(), usize::from(!allowed));
            assert_eq!(alice.sparks.iter().any(lit), allowed);
            let steel = alice.inventory.slots[0].as_ref().unwrap();
            assert_eq!(steel.components.damage(), 1);
        }
    }
}
