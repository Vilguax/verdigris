use crate::feature::error::FeatureError;
use crate::feature::ground::{Ground, ground, put, state_named};
use crate::feature::lichen::{DOWN, UP, WALLS, opposite, read, step};
use crate::feature::palette::{DIRECTIONS, physics_of_state};
use crate::feature::placement::Pos;
use crate::feature::region::{GeneratedEntity, Region, WORLD_MIN_Y};
use crate::feature::rng::FeatureRng;
use crate::feature::states::{StateSet, with_property};

const FLOOR: i32 = -1;
const CEILING: i32 = 4;
const CHESTS: usize = 2;
const CHEST_ATTEMPTS: usize = 3;
const LOOT: &str = "minecraft:chests/simple_dungeon";
const MOBS: [&str; 4] = [
    "minecraft:skeleton",
    "minecraft:zombie",
    "minecraft:zombie",
    "minecraft:spider",
];

#[derive(Clone, Debug)]
pub struct MonsterRoom {
    cave_air: u32,
    cobblestone: u32,
    mossy: u32,
    chest: u32,
    spawner: u32,
    chests: StateSet,
    kept: StateSet,
    ground: &'static Ground,
}

fn clockwise(direction: usize) -> usize {
    let turn = WALLS.iter().position(|d| *d == direction).unwrap_or(0);
    WALLS[(turn + 1) % WALLS.len()]
}

fn offset((x, y, z): Pos, dx: i32, dy: i32, dz: i32) -> Pos {
    (x + dx, y + dy, z + dz)
}

impl MonsterRoom {
    pub fn compile() -> Result<Self, FeatureError> {
        Ok(Self {
            cave_air: state_named("cave_air")?,
            cobblestone: state_named("cobblestone")?,
            mossy: state_named("mossy_cobblestone")?,
            chest: state_named("chest")?,
            spawner: state_named("spawner")?,
            chests: StateSet::blocks(&["chest"])?,
            kept: StateSet::blocks(&["chest", "spawner"])?,
            ground: ground()?,
        })
    }

    pub fn run<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
    ) -> Result<bool, FeatureError> {
        let half = (rng.next_int_bounded(2) + 3, rng.next_int_bounded(2) + 3);
        if !self.fits(region, origin, half)? {
            return Ok(false);
        }
        self.hollow_out(region, rng, origin, half)?;
        for _ in 0..CHESTS {
            self.place_chest(region, rng, origin, half)?;
        }
        self.ground.replace(region, origin, self.spawner)?;
        if read(region, origin)? == self.spawner {
            let mob = MOBS[rng.next_int_bounded(MOBS.len() as i32) as usize];
            region.note_entity(origin, GeneratedEntity::Spawner(mob));
        }
        Ok(true)
    }

    fn fits<R: Region>(
        &self,
        region: &R,
        origin: Pos,
        (hx, hz): (i32, i32),
    ) -> Result<bool, FeatureError> {
        let mut openings = 0;
        for x in -hx..=hx {
            for y in FLOOR..=CEILING {
                for z in -hz..=hz {
                    let at = offset(origin, x, y, z);
                    let here = read(region, at)?;
                    if (y == FLOOR || y == CEILING) && !self.ground.solid.contains(here) {
                        return Ok(false);
                    }
                    if y == 0
                        && (x.abs() == hx || z.abs() == hz)
                        && self.ground.air.contains(here)
                        && self.ground.air.contains(read(region, step(at, UP))?)
                    {
                        openings += 1;
                    }
                }
            }
        }
        Ok((1..=5).contains(&openings))
    }

    fn hollow_out<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
        (hx, hz): (i32, i32),
    ) -> Result<(), FeatureError> {
        for x in -hx..=hx {
            for y in (FLOOR..CEILING).rev() {
                for z in -hz..=hz {
                    let at = offset(origin, x, y, z);
                    let here = read(region, at)?;
                    if x.abs() != hx && z.abs() != hz && y != FLOOR {
                        if !self.kept.contains(here) {
                            self.ground.replace(region, at, self.cave_air)?;
                        }
                        continue;
                    }
                    let held = self.ground.solid.contains(read(region, step(at, DOWN))?);
                    if at.1 >= WORLD_MIN_Y && !held {
                        put(region, at, self.cave_air)?;
                    } else if self.ground.solid.contains(here) && !self.chests.contains(here) {
                        let mossy = y == FLOOR && rng.next_int_bounded(4) != 0;
                        let wall = if mossy { self.mossy } else { self.cobblestone };
                        self.ground.replace(region, at, wall)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn place_chest<R: Region>(
        &self,
        region: &mut R,
        rng: &mut FeatureRng,
        origin: Pos,
        (hx, hz): (i32, i32),
    ) -> Result<(), FeatureError> {
        for _ in 0..CHEST_ATTEMPTS {
            let x = rng.next_int_bounded(2 * hx - 1) - hx + 1;
            let z = rng.next_int_bounded(2 * hz - 1) - hz + 1;
            let at = offset(origin, x, 0, z);
            if !self.ground.air.contains(read(region, at)?) {
                continue;
            }
            let mut walls = 0;
            for side in WALLS {
                walls += usize::from(self.ground.solid.contains(read(region, step(at, side))?));
            }
            if walls != 1 {
                continue;
            }
            let chest = self.facing_chest(region, at)?;
            self.ground.replace(region, at, chest)?;
            if self.chests.contains(read(region, at)?) {
                let entity = GeneratedEntity::Loot {
                    table: LOOT.to_string(),
                    seed: rng.next_long(),
                };
                region.note_entity(at, entity);
            }
            return Ok(());
        }
        Ok(())
    }

    fn facing_chest<R: Region>(&self, region: &R, at: Pos) -> Result<u32, FeatureError> {
        let mut opaque = [false; 6];
        for side in WALLS {
            let beside = read(region, step(at, side))?;
            if self.chests.contains(beside) {
                return Ok(self.chest);
            }
            opaque[side] = physics_of_state(beside).is_solid_render();
        }
        let mut backs = WALLS.into_iter().filter(|side| opaque[*side]);
        let facing = match (backs.next(), backs.next()) {
            (Some(back), None) => opposite(back),
            _ => {
                let mut facing = WALLS[0];
                for turn in [opposite, clockwise, opposite] {
                    if opaque[facing] {
                        facing = turn(facing);
                    }
                }
                facing
            }
        };
        Ok(with_property(self.chest, "facing", DIRECTIONS[facing]).unwrap_or(self.chest))
    }
}
