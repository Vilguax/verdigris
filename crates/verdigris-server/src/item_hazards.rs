use std::sync::OnceLock;

use verdigris_protocol::collision::{Aabb, FluidKind};
use verdigris_protocol::{
    ItemStack, block_id_of_name, block_of_state, component_type_id, item_name_of_id,
};

use crate::item_physics::{cell, fluid_height};

const HEALTH: i32 = 5;
const BURN_INTERVAL: i32 = 20;
const FIRE_TICKS: i32 = 160;
const LAVA_TICKS: i32 = 300;
const LAVA_DAMAGE: i32 = 4;
const CAULDRON_FILL: f64 = 0.9375;
const FIRE_TAG: &[u8] = b"minecraft:is_fire";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wear {
    pub health: i32,
    pub fire: i32,
    fireproof: bool,
}

struct Hazards {
    fire: Option<i32>,
    soul_fire: Option<i32>,
    cactus: Option<i32>,
    lava_cauldron: Option<i32>,
}

fn hazards() -> &'static Hazards {
    static HAZARDS: OnceLock<Hazards> = OnceLock::new();
    HAZARDS.get_or_init(|| Hazards {
        fire: block_id_of_name("minecraft:fire"),
        soul_fire: block_id_of_name("minecraft:soul_fire"),
        cactus: block_id_of_name("minecraft:cactus"),
        lava_cauldron: block_id_of_name("minecraft:lava_cauldron"),
    })
}

fn fireproof(stack: &ItemStack) -> bool {
    let ItemStack::Item {
        item, components, ..
    } = stack
    else {
        return false;
    };
    if let Some(ty) = component_type_id("minecraft:damage_resistant") {
        if components.is_removed(ty) {
            return false;
        }
        if let Some(value) = components.get(ty) {
            return value.ends_with(FIRE_TAG);
        }
    }
    item_name_of_id(*item).is_some_and(|name| {
        name.starts_with("minecraft:netherite_") || name == "minecraft:ancient_debris"
    })
}

fn cells(bounds: &Aabb) -> impl Iterator<Item = [i32; 3]> + use<> {
    let low = bounds.min.map(cell);
    let high = bounds.max.map(cell);
    (low[0]..=high[0]).flat_map(move |x| {
        (low[1]..=high[1]).flat_map(move |y| (low[2]..=high[2]).map(move |z| [x, y, z]))
    })
}

fn is_in(bounds: &Aabb, at: [i32; 3], kind: FluidKind, state: &impl Fn([i32; 3]) -> i32) -> bool {
    fluid_height(at, kind, state).is_some_and(|height| bounds.min[1] < f64::from(at[1]) + height)
}

fn swept(from: &Aabb, travelled: [f64; 3]) -> Vec<Aabb> {
    let mut bounds = *from;
    let order = if travelled[0].abs() < travelled[2].abs() {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    };
    let mut path = Vec::with_capacity(3);
    for axis in order {
        if travelled[axis] != 0.0 {
            let mut step = [0.0; 3];
            step[axis] = travelled[axis];
            path.push(bounds.expand_towards(step));
            bounds.min[axis] += travelled[axis];
            bounds.max[axis] += travelled[axis];
        }
    }
    if path.is_empty() {
        path.push(bounds);
    }
    path
}

impl Wear {
    pub fn new(stack: &ItemStack) -> Self {
        Wear {
            health: HEALTH,
            fire: 0,
            fireproof: fireproof(stack),
        }
    }

    pub fn endure(
        &mut self,
        from: &Aabb,
        travelled: [f64; 3],
        state: &impl Fn([i32; 3]) -> i32,
    ) -> bool {
        let from = from.inflate([-1.0e-5; 3]);
        let touches = |bounds: &Aabb, kind| cells(bounds).any(|at| is_in(bounds, at, kind, state));
        if self.fire > 0 {
            if self.fire % BURN_INTERVAL == 0 && !touches(&from, FluidKind::Lava) {
                self.health -= 1;
            }
            self.fire -= 1;
        }
        let path = swept(&from, travelled);
        let mut met: Vec<[i32; 3]> = Vec::new();
        let (mut harm, mut heat, mut wet) = (0, 0, false);
        for bounds in &path {
            for at in cells(bounds) {
                if met.contains(&at) {
                    continue;
                }
                let there = state(at);
                if there == 0 {
                    continue;
                }
                let (damage, burning) = self.contact(bounds, at, there, state);
                if damage > 0 {
                    met.push(at);
                    harm += damage;
                    heat = heat.max(burning);
                }
                wet |= is_in(bounds, at, FluidKind::Water, state);
            }
        }
        self.health -= harm;
        let to = Aabb {
            min: std::array::from_fn(|axis| from.min[axis] + travelled[axis]),
            max: std::array::from_fn(|axis| from.max[axis] + travelled[axis]),
        };
        if heat > 0 {
            self.fire = self.fire.max(heat);
        }
        if wet && (heat == 0 || touches(&to, FluidKind::Water)) {
            self.fire = 0;
        }
        self.health > 0
    }

    fn contact(
        &self,
        bounds: &Aabb,
        at: [i32; 3],
        there: i32,
        state: &impl Fn([i32; 3]) -> i32,
    ) -> (i32, i32) {
        let block = Some(block_of_state(there));
        let hazards = hazards();
        if block == hazards.cactus {
            return (1, 0);
        }
        if self.fireproof {
            return (0, 0);
        }
        if block == hazards.fire {
            (1, FIRE_TICKS)
        } else if block == hazards.soul_fire {
            (2, FIRE_TICKS)
        } else if is_in(bounds, at, FluidKind::Lava, state)
            || block == hazards.lava_cauldron && bounds.min[1] < f64::from(at[1]) + CAULDRON_FILL
        {
            (LAVA_DAMAGE, LAVA_TICKS)
        } else {
            (0, 0)
        }
    }
}

#[cfg(test)]
mod tests {
    use verdigris_protocol::{ItemComponents, item_id_of_name};

    use super::*;

    #[test]
    fn netherite_and_the_resistance_component_keep_fire_away() {
        let stack = |name: &str, components| {
            ItemStack::with_components(item_id_of_name(name).unwrap(), 1, components)
        };
        let plain = |name| fireproof(&stack(name, ItemComponents::EMPTY));
        assert!(plain("minecraft:netherite_ingot") && plain("minecraft:ancient_debris"));
        assert!(!plain("minecraft:nether_star") && !plain("minecraft:diamond"));
        let ty = component_type_id("minecraft:damage_resistant").unwrap();
        let removed = ItemComponents::EMPTY.excluding(ty).unwrap();
        assert!(!fireproof(&stack("minecraft:netherite_ingot", removed)));
        let mut value = vec![0, 17];
        value.extend_from_slice(b"minecraft:is_fire");
        let added = ItemComponents::EMPTY.with(ty, value).unwrap();
        assert!(fireproof(&stack("minecraft:diamond", added)));
    }
}
