use std::sync::{LazyLock, Mutex};

use verdigris_protocol::mth::Direction;
use verdigris_protocol::survival::{SOUND_SOURCE_BLOCKS, SoundAt, packet_ids, sound_payload};
use verdigris_protocol::{
    AIR_STATE, BlockPos, GameMode, ItemStack, SOUND_EVENT_REGISTRY, State, UseItemOn, World,
    block_of_state, is_air, item_id_of_name, static_registry_id, tag_ids,
};

use crate::creatures::{Species, species_of_egg};
use crate::dice::Luck;
use crate::placement::{Placement, offset};
use crate::player::{ActionResult, PlayerState, write_tracked};
use crate::registry::PlayerRegistry;
use crate::simulation::growth::kinds::{Kinds, named};
use crate::simulation::growth::{bonemeal, placed_by_hand};
use crate::simulation::probe;
use crate::teleport::next_rand;
use crate::transport::ClientStream as TcpStream;
use crate::wear::wear;
use crate::{Framing, Session, emit_slot_updates, frame_arc, push_frame};

const SOUND_RANGE: f64 = 16.0;
const TOOL_WEAR: i32 = 1;
const AIR: i32 = AIR_STATE as i32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Chore {
    Fertilize { pos: BlockPos, face: Direction },
    Trample { pos: BlockPos, fall: f64 },
}

#[derive(Default)]
pub(crate) struct Chores(Mutex<Vec<Chore>>);

impl Chores {
    pub(crate) fn add(&self, chore: Chore) {
        self.0.lock().unwrap().push(chore);
    }

    pub(crate) fn take(&self) -> Vec<Chore> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

pub(crate) fn landed(registry: &PlayerRegistry, cell: [i32; 3], ground: i32, fall: f64) {
    if block_of_state(ground) == block_of_state(i32::from(named("farmland"))) {
        let [x, y, z] = cell;
        let pos = BlockPos { x, y, z };
        registry.chores.add(Chore::Trample { pos, fall });
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Deed {
    Fertilized {
        pos: BlockPos,
        face: Direction,
    },
    Worked {
        pos: BlockPos,
        sound: &'static str,
        roots: Option<BlockPos>,
    },
    Hatched {
        pos: BlockPos,
        face: Direction,
        species: &'static Species,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Work {
    result: &'static str,
    sound: &'static str,
    drops_roots: bool,
}

const TILLED: Work = Work {
    result: "farmland",
    sound: "minecraft:item.hoe.till",
    drops_roots: false,
};
const LOOSENED: Work = Work {
    result: "dirt",
    ..TILLED
};
const UPROOTED: Work = Work {
    drops_roots: true,
    ..LOOSENED
};
const FLATTENED: Work = Work {
    result: "dirt_path",
    sound: "minecraft:item.shovel.flatten",
    drops_roots: false,
};

fn is_among(item: i32, tag: &str) -> bool {
    tag_ids("minecraft:item", tag).is_some_and(|items| items.contains(&item))
}

fn work_of(world: &World, pos: BlockPos, face: Direction, item: i32) -> Option<Work> {
    static TILLABLE: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#turns_into_farmland"]));
    static FLATTENABLE: LazyLock<Kinds> = LazyLock::new(|| Kinds::of(&["#turns_into_dirt_path"]));
    let hoe = is_among(item, "minecraft:hoes");
    if !hoe && !is_among(item, "minecraft:shovels") {
        return None;
    }
    let state = world.state_at(pos.x, pos.y, pos.z);
    let above = world.state_at(pos.x, pos.y + 1, pos.z);
    let open = face != Direction::Down && is_air(i32::from(above));
    match hoe {
        true if open && TILLABLE.has(state) => Some(TILLED),
        true if open && state == named("coarse_dirt") => Some(LOOSENED),
        true if state == named("rooted_dirt") => Some(UPROOTED),
        false if open && FLATTENABLE.has(state) => Some(FLATTENED),
        _ => None,
    }
}

pub(crate) fn rooted(world: &World, placement: Placement) -> Placement {
    let settled = |pos, state| {
        i32::from(probe(world, |level| {
            placed_by_hand(level, pos, state as u16)
        }))
    };
    match placement {
        Placement::Place {
            write,
            state,
            resync,
        } => match settled(write, state) {
            AIR if state != AIR => Placement::Nothing,
            state => Placement::Place {
                write,
                state,
                resync,
            },
        },
        Placement::PlacePair { writes, .. } if settled(writes[0].0, writes[0].1) == AIR => {
            Placement::Nothing
        }
        other => other,
    }
}

impl PlayerState {
    pub(crate) fn tend(&mut self, world: &World, packet: &UseItemOn) -> Option<ActionResult> {
        let pos = packet.pos;
        let face = Direction::from_face(packet.face)?;
        if packet.hand != 0
            || !matches!(self.mode, GameMode::Creative | GameMode::Survival)
            || !self.within_reach(pos)
        {
            return None;
        }
        let item = self.inventory.selected_item()?.item;
        if item_id_of_name("minecraft:bone_meal") == Some(item) {
            return self.fertilize(world, packet, face);
        }
        if let Some(species) = species_of_egg(item) {
            self.deed = Some(Deed::Hatched { pos, face, species });
            return Some(acknowledged(packet));
        }
        let work = work_of(world, pos, face, item)?;
        let (mut changed, mut lost) = (Vec::new(), Vec::new());
        let written = write_tracked(
            world,
            self.entity_id,
            pos,
            named(work.result),
            &mut changed,
            &mut lost,
        );
        self.deed = Some(Deed::Worked {
            pos,
            sound: work.sound,
            roots: work.drops_roots.then(|| offset(pos, face)),
        });
        Some(ActionResult::Respond {
            updates: vec![(pos, written)],
            changed,
            lost,
            ack: packet.sequence,
        })
    }

    fn fertilize(
        &mut self,
        world: &World,
        packet: &UseItemOn,
        face: Direction,
    ) -> Option<ActionResult> {
        let pos = packet.pos;
        if !probe(world, |level| bonemeal::accepts(level, pos, face)) {
            return None;
        }
        if self.mode == GameMode::Survival {
            self.inventory.consume_one(self.inventory.selected);
        }
        self.deed = Some(Deed::Fertilized { pos, face });
        Some(acknowledged(packet))
    }
}

fn acknowledged(packet: &UseItemOn) -> ActionResult {
    ActionResult::Respond {
        updates: Vec::new(),
        changed: Vec::new(),
        lost: Vec::new(),
        ack: packet.sequence,
    }
}

fn play_at(session: &mut Session<'_>, pos: BlockPos, event: &str) {
    let Some(event_id) = static_registry_id(SOUND_EVENT_REGISTRY, event) else {
        return;
    };
    let middle = [pos.x, pos.y, pos.z].map(|cell| f64::from(cell) + 0.5);
    let sound = SoundAt {
        event_id,
        source: SOUND_SOURCE_BLOCKS,
        pos: middle,
        volume: 1.0,
        pitch: 1.0,
        seed: next_rand(&mut session.rng) as i64,
    };
    let near = session
        .registry
        .players_within(middle.into(), SOUND_RANGE, session.uuid);
    if let Some(frame) = frame_arc(packet_ids::clientbound::SOUND, &sound_payload(&sound)) {
        push_frame(&near, &frame);
    }
}

pub(crate) async fn publish(
    stream: &mut TcpStream,
    framing: &Framing,
    state: State,
    session: &mut Session<'_>,
) -> bool {
    let Some(deed) = session.player.deed.take() else {
        return false;
    };
    let selected = session.player.inventory.selected;
    match deed {
        Deed::Fertilized { pos, face } => {
            session.registry.chores.add(Chore::Fertilize { pos, face });
        }
        Deed::Hatched { pos, face, species } => {
            let registry = &session.registry;
            let hatched = registry
                .creatures
                .hatch(registry, session.world, species, pos, face);
            if hatched.is_some() && session.player.mode == GameMode::Survival {
                session.player.inventory.consume_one(selected);
            }
        }
        Deed::Worked { pos, sound, roots } => {
            play_at(session, pos, sound);
            if let Some(face) = roots
                && let Some(item) = item_id_of_name("minecraft:hanging_roots")
            {
                session
                    .registry
                    .items
                    .drop_from_block(face, ItemStack::new(item, 1));
            }
            if session.player.mode == GameMode::Survival {
                let mut dice = Luck(&mut session.rng);
                let held = &mut session.player.inventory.slots[selected];
                wear(held, TOOL_WEAR, &mut dice);
            }
        }
    }
    let updates = session.player.slot_updates(vec![selected]);
    emit_slot_updates(stream, framing, state, &mut session.player, updates).await
}
