use verdigris_protocol::collision::Aabb;
use verdigris_protocol::damage::{EXPLOSION, PLAYER_EXPLOSION};
use verdigris_protocol::level_packets::Explosion;
use verdigris_protocol::mth::Direction;
use verdigris_protocol::physics_tables::{explosion_resistance, fluid_state, is_solid_render};
use verdigris_protocol::{
    AIR_STATE, BlockPos, ItemStack, WORLD_MAX_Y, WORLD_MIN_Y, is_air, max_stack_size,
};
use verdigris_worldgen::feature::hashed_order;

use super::level::{Effect, Level, PLACE, beside};
use super::{fire, tnt};
use crate::item_physics::{Body, cell};
use crate::loot::{blast_drops, block_loot};
use crate::orb_physics::EYE_HEIGHT;
use crate::placement::twin_to_break;
use crate::ray::wall;
use crate::registry::{ControlMsg, Outbound, PlayerRegistry};
use crate::rules::{Rule, RuleSet};
use crate::vitals::{Attacker, DamageSource};

const RAYS: i32 = 16;
const STRIDE: f32 = 0.3;
const WEAKENING: f32 = 0.225_000_01;
const LIQUID_RESISTANCE: f32 = 100.0;
const FAINTEST: f32 = 1.0e-5;
const LARGEST_HEAP: i32 = 16;
const AUDIENCE: f64 = 64.0;
const ITEM_EYES: f64 = 0.2125;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Breaks {
    Nothing,
    Whole,
    Worn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Charge {
    Creature,
    Tnt,
}

impl Charge {
    fn breaks(self, rules: &RuleSet) -> Breaks {
        let wears = match self {
            Charge::Creature if !rules.allows(Rule::MobGriefing) => return Breaks::Nothing,
            Charge::Creature => Rule::MobExplosionDropDecay,
            Charge::Tnt => Rule::TntExplosionDropDecay,
        };
        if rules.allows(wears) {
            Breaks::Worn
        } else {
            Breaks::Whole
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Blast {
    pub(crate) center: [f64; 3],
    pub(crate) power: f32,
    pub(crate) fire: bool,
    pub(crate) charge: Charge,
    pub(crate) by: Option<i32>,
    pub(crate) cause: Option<Attacker>,
    pub(crate) beheads: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Who {
    Player(u128),
    Item(i32),
    Orb(i32),
    Body(i32),
    Creature(i32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Target {
    pub(crate) who: Who,
    pub(crate) feet: [f64; 3],
    pub(crate) aim: [f64; 3],
    pub(crate) bounds: Aabb,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Hit {
    pub(crate) who: Who,
    pub(crate) amount: f32,
    pub(crate) push: [f64; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shock {
    pub(crate) center: [f64; 3],
    pub(crate) power: f32,
    pub(crate) cells: i32,
    pub(crate) crater: bool,
    pub(crate) source: DamageSource,
    pub(crate) beheads: bool,
    pub(crate) hits: Vec<Hit>,
}

impl Target {
    pub(super) fn all(registry: &PlayerRegistry) -> Vec<Target> {
        let small = |who, body: &Body, eyes: f64| {
            let [x, y, z] = body.pos;
            Target {
                who,
                feet: body.pos,
                aim: [x, y + eyes, z],
                bounds: body.bounds(),
            }
        };
        let players = registry.bystanders().into_iter().map(|player| Target {
            who: Who::Player(player.uuid),
            feet: player.stance.feet,
            aim: player.stance.eye(),
            bounds: player.stance.bounds(),
        });
        let items = registry.items.bodies().into_iter();
        let orbs = registry.orbs.bodies().into_iter();
        players
            .chain(items.map(|(id, body)| small(Who::Item(id), &body, ITEM_EYES)))
            .chain(orbs.map(|(id, body)| small(Who::Orb(id), &body, f64::from(EYE_HEIGHT))))
            .chain(registry.creatures.exposed())
            .collect()
    }
}

impl Shock {
    pub(super) fn deliver(self, registry: &PlayerRegistry) {
        for hit in &self.hits {
            match hit.who {
                Who::Player(uuid) => {
                    registry.hurt(uuid, self.source, hit.amount);
                }
                Who::Item(id) => registry.items.batter(id, hit.amount, hit.push),
                Who::Orb(id) => registry.orbs.batter(id, hit.amount, hit.push),
                Who::Body(_) | Who::Creature(_) => {}
            }
        }
        registry.creatures.batter(registry, &self);
        let explosion = Explosion {
            center: self.center,
            power: self.power,
            cells: self.cells,
            crater: self.crater,
        };
        for (uuid, sender) in registry.audience(self.center, AUDIENCE) {
            let hit = self.hits.iter().find(|hit| hit.who == Who::Player(uuid));
            let push = hit.map(|hit| hit.push);
            let _ = sender.send(Outbound::Control(ControlMsg::Shock { explosion, push }));
        }
    }
}

impl Blast {
    pub(crate) fn of_creature(id: i32, center: [f64; 3], power: f32, beheads: bool) -> Self {
        Blast {
            center,
            power,
            fire: false,
            charge: Charge::Creature,
            by: Some(id),
            cause: Some(Attacker {
                entity_id: id,
                is_player: false,
            }),
            beheads,
        }
    }

    fn source(&self) -> DamageSource {
        let kind = match (self.by, self.cause) {
            (Some(_), Some(_)) => PLAYER_EXPLOSION,
            _ => EXPLOSION,
        };
        DamageSource {
            kind,
            cause: self.cause,
            direct: self.by,
            position: Some(self.center),
        }
    }

    fn reach(&self, level: &mut Level<'_>) -> Vec<BlockPos> {
        let mut reached = Vec::new();
        let edge = |index| index == 0 || index == RAYS - 1;
        for i in 0..RAYS {
            for j in 0..RAYS {
                for k in 0..RAYS {
                    if edge(i) || edge(j) || edge(k) {
                        self.cast(level, [i, j, k], &mut reached);
                    }
                }
            }
        }
        hashed_order(reached)
            .into_iter()
            .map(|(x, y, z)| BlockPos { x, y, z })
            .collect()
    }

    fn cast(&self, level: &mut Level<'_>, ray: [i32; 3], reached: &mut Vec<(i32, i32, i32)>) {
        let aim = ray.map(|index| f64::from(index as f32 / 15.0 * 2.0 - 1.0));
        let length = length(aim);
        let mut strength = self.power * (0.7f32 + level.rng.next_float() * 0.6f32);
        let mut at = self.center;
        while strength > 0.0 {
            let [x, y, z] = at.map(cell);
            if !(WORLD_MIN_Y..=WORLD_MAX_Y).contains(&y) {
                return;
            }
            let state = i32::from(level.state(BlockPos { x, y, z }));
            if !is_air(state) {
                strength -= (resistance(state) + 0.3f32) * 0.3f32;
            }
            if strength > 0.0 && reached.last() != Some(&(x, y, z)) {
                reached.push((x, y, z));
            }
            for (part, step) in at.iter_mut().zip(aim) {
                *part += step / length * f64::from(STRIDE);
            }
            strength -= WEAKENING;
        }
    }

    fn strike(&self, level: &mut Level<'_>, target: &Target) -> Option<Hit> {
        let span = self.power * 2.0;
        let around = Aabb {
            min: self
                .center
                .map(|part| (part - f64::from(span) - 1.0).floor()),
            max: self
                .center
                .map(|part| (part + f64::from(span) + 1.0).floor()),
        };
        let away = between(self.center, target.feet);
        let far = length(away) / f64::from(span);
        if !around.intersects(&target.bounds) || far > 1.0 {
            return None;
        }
        let aim = between(self.center, target.aim);
        let state = |[x, y, z]: [i32; 3]| i32::from(level.state(BlockPos { x, y, z }));
        let force = (1.0 - far) * f64::from(exposure(state, self.center, &target.bounds));
        let norm = length(aim);
        let push = if norm > 0.0 {
            aim.map(|part| part / norm * force)
        } else {
            [0.0; 3]
        };
        let amount = (force * force + force) / 2.0 * 7.0 * f64::from(span) + 1.0;
        Some(Hit {
            who: target.who,
            amount: amount as f32,
            push,
        })
    }

    fn crumble(&self, level: &mut Level<'_>, cells: &mut [BlockPos], breaks: Breaks) {
        for left in (2..=cells.len()).rev() {
            let other = level.rng.next_int_bounded(left as i32);
            cells.swap(left - 1, other as usize);
        }
        let mut heaps = Vec::new();
        for &pos in cells.iter() {
            let state = level.state(pos);
            if is_air(i32::from(state)) {
                continue;
            }
            let explosive = tnt::is_tnt(state);
            if !explosive {
                let wear = (breaks == Breaks::Worn).then_some(self.power);
                for stack in Blast::drops(level, pos, state, wear) {
                    pile(&mut heaps, stack, pos);
                }
            }
            let twin = twin_to_break(level.world(), pos, state);
            level.set_block(pos, AIR_STATE, PLACE);
            if explosive {
                tnt::chain(level, pos, self.cause);
            }
            if let Some(twin) = twin
                && !is_air(i32::from(level.state(twin)))
            {
                level.destroy(twin);
            }
        }
        for (stack, pos) in heaps {
            level.pop_item(pos, stack);
        }
    }

    fn drops(
        level: &mut Level<'_>,
        pos: BlockPos,
        state: u16,
        wear: Option<f32>,
    ) -> Vec<ItemStack> {
        let Ok(loot) = block_loot() else {
            return Vec::new();
        };
        let world = level.world();
        let above = |dy| i32::from(world.state_at(pos.x, pos.y + dy, pos.z));
        let carried = world.pack(pos).map(|entity| entity.components());
        blast_drops(
            loot,
            i32::from(state),
            wear,
            &above,
            carried.as_ref(),
            level.loot,
        )
    }

    fn set_alight(level: &mut Level<'_>, cells: &[BlockPos]) {
        for &pos in cells {
            if level.rng.next_int_bounded(3) == 0
                && is_air(i32::from(level.state(pos)))
                && is_solid_render(i32::from(level.state(beside(pos, Direction::Down))))
            {
                let flame = fire::flame_at(&mut |at| level.state(at), pos, 0);
                level.set_block(pos, flame, PLACE);
            }
        }
    }

    pub(crate) fn go_off(&self, level: &mut Level<'_>, near: &[Target]) -> Vec<Hit> {
        let mut cells = self.reach(level);
        let breaks = self.charge.breaks(&level.conditions.rules);
        let spares = |who| breaks == Breaks::Nothing && matches!(who, Who::Item(_));
        let (mut hits, mut shoves) = (Vec::new(), Vec::new());
        if self.power >= FAINTEST {
            let conditions = level.conditions;
            let own = self.by.map(Who::Creature);
            let others = conditions.targets.iter().chain(near);
            for target in others.filter(|target| Some(target.who) != own && !spares(target.who)) {
                if let Some(hit) = self.strike(level, target) {
                    match hit.who {
                        Who::Body(_) => shoves.push(hit),
                        _ => hits.push(hit),
                    }
                }
            }
        }
        if breaks != Breaks::Nothing {
            self.crumble(level, &mut cells, breaks);
        }
        if self.fire {
            Blast::set_alight(level, &cells);
        }
        level.effects.push(Effect::Shock(Shock {
            center: self.center,
            power: self.power,
            cells: cells.len() as i32,
            crater: breaks != Breaks::Nothing && self.power >= 2.0,
            source: self.source(),
            beheads: self.beheads,
            hits,
        }));
        shoves
    }
}

fn resistance(state: i32) -> f32 {
    let block = explosion_resistance(state);
    if fluid_state(state).is_some() {
        block.max(LIQUID_RESISTANCE)
    } else {
        block
    }
}

fn between(from: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| to[axis] - from[axis])
}

fn length([x, y, z]: [f64; 3]) -> f64 {
    (x * x + y * y + z * z).sqrt()
}

pub(super) fn exposure(
    mut state: impl FnMut([i32; 3]) -> i32,
    center: [f64; 3],
    bounds: &Aabb,
) -> f32 {
    let size = between(bounds.min, bounds.max);
    let pace = size.map(|size| 1.0 / (size * 2.0 + 1.0));
    let margin = pace.map(|pace| (1.0 - (1.0 / pace).floor() * pace) / 2.0);
    let along = |axis: usize| {
        std::iter::successors(Some(0.0), move |at| Some(at + pace[axis]))
            .take_while(|at| *at <= 1.0)
            .map(move |at| bounds.min[axis] + size[axis] * at)
    };
    let (mut seen, mut points) = (0, 0);
    for x in along(0) {
        for y in along(1) {
            for z in along(2) {
                let from = [x + margin[0], y, z + margin[2]];
                points += 1;
                seen += i32::from(wall(from, center, &mut state).is_none());
            }
        }
    }
    seen as f32 / points as f32
}

fn pile(heaps: &mut Vec<(ItemStack, BlockPos)>, stack: ItemStack, pos: BlockPos) {
    if heaps.is_empty() {
        heaps.push((stack, pos));
        return;
    }
    let ItemStack::Item {
        item,
        mut count,
        components,
    } = stack
    else {
        return;
    };
    for (heap, _) in heaps.iter_mut() {
        if let ItemStack::Item {
            item: same,
            count: held,
            components: own,
        } = heap
            && *same == item
            && *own == components
            && *held + count <= i32::from(max_stack_size(item))
        {
            let moved = count.min(LARGEST_HEAP - *held).max(0);
            *held += moved;
            count -= moved;
            if count == 0 {
                return;
            }
        }
    }
    heaps.push((ItemStack::with_components(item, count, components), pos));
}
