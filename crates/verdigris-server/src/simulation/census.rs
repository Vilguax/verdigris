use verdigris_protocol::nbtfile::{Compound, Tag};
use verdigris_protocol::{Arg, Component, state_to_block};

use super::Simulation;
use super::bodies::{Fate, Moving, Nature as Stuff};
use crate::commands::{Being, Nature, Place, outline};

const TNT: &str = "minecraft:tnt";
const FALLING_BLOCK: &str = "minecraft:falling_block";
const TNT_EYES: f64 = 0.15;
const BLOCK_EYES: f64 = 0.833;

impl Moving {
    fn is(&self, id: i32) -> bool {
        self.presence.id() == id
    }

    fn being(&self) -> Being {
        let ids = (self.presence.id(), self.presence.uuid());
        let (kind, name, eyes) = match &self.nature {
            Stuff::Tnt(_) => {
                let name = Component::translate("entity.minecraft.tnt");
                (TNT, name, TNT_EYES)
            }
            Stuff::Block(falling) => {
                let block = &state_to_block(i32::from(falling.state)).name;
                let block = Component::translate(format!("block.{}", block.replace(':', ".")));
                let name = Component::translate("entity.minecraft.falling_block_type")
                    .with(Arg::Comp(Box::new(block)));
                (FALLING_BLOCK, name, BLOCK_EYES)
            }
        };
        Being::of_body(ids, (kind, Nature::Body), name, &self.body, eyes)
    }

    fn portray(&self) -> Compound {
        let uuid = self.presence.uuid();
        match &self.nature {
            Stuff::Tnt(tnt) => {
                let mut told = outline(TNT, uuid, &self.body, [0.0; 2]);
                told.set("fuse", Tag::Short(tnt.fuse as i16));
                told
            }
            Stuff::Block(falling) => {
                let mut told = outline(FALLING_BLOCK, uuid, &self.body, [0.0; 2]);
                let mut block = Compound::new();
                let name = &state_to_block(i32::from(falling.state)).name;
                block.set("Name", Tag::text(name));
                told.set("BlockState", Tag::Compound(block));
                told
            }
        }
    }
}

impl Simulation {
    pub(crate) fn census(&self) -> Vec<Being> {
        self.bodies.list.iter().map(Moving::being).collect()
    }

    pub(crate) fn portray(&self, id: i32) -> Option<Compound> {
        let mut bodies = self.bodies.list.iter();
        bodies.find(|moving| moving.is(id)).map(Moving::portray)
    }

    pub(crate) fn discard(&mut self, id: i32) {
        let gone = self.bodies.list.extract_if(.., |moving| moving.is(id));
        let gone = gone.map(|moving| (moving.presence, Fate::Gone));
        self.bodies.gone.extend(gone);
    }

    pub(crate) fn shift(&mut self, id: i32, place: &Place) {
        let mut bodies = self.bodies.list.iter_mut();
        let Some(moving) = bodies.find(|moving| moving.is(id)) else {
            return;
        };
        let body = &mut moving.body;
        body.pos = place.pos;
        body.velocity = place.slowed(body.velocity);
        body.on_ground = true;
        moving.presence.demand_exact();
    }
}
