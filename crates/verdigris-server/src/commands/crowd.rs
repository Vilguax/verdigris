use tokio::time::Instant;
use verdigris_protocol::collision::Aabb;
use verdigris_protocol::damage::GENERIC_KILL;
use verdigris_protocol::nbtfile::{Compound, Tag, TagList};
use verdigris_protocol::{Arg, Component, HoverEvent, player_display_name};

use super::realm::Realm;
use crate::creatures::split;
use crate::english::plain_text;
use crate::item_physics::Body;
use crate::persistence;
use crate::player::HALF_WIDTH;
use crate::playerdata::{dashed_uuid, write_stack};
use crate::registry::Sheet;
use crate::survival::hurt;
use crate::vitals::DamageSource;

pub(crate) const PLAYER: &str = "minecraft:player";
const HELD: &str = "SelectedItem";

#[derive(Debug, Clone)]
pub(crate) enum Nature {
    Player(Sheet),
    Creature,
    Item,
    Orb,
    Arrow,
    Body,
}

#[derive(Debug, Clone)]
pub(crate) struct Being {
    pub(crate) id: i32,
    pub(crate) uuid: u128,
    pub(crate) rank: i32,
    pub(crate) kind: &'static str,
    pub(crate) nature: Nature,
    pub(crate) title: Component,
    pub(crate) pos: [f64; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) eyes: f64,
    pub(crate) bounds: Aabb,
    pub(crate) alive: bool,
    pub(crate) tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Place {
    pub(crate) pos: [f64; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) kept: [bool; 3],
}

impl Place {
    pub(crate) fn slowed(&self, velocity: [f64; 3]) -> [f64; 3] {
        let mut kept = self.kept;
        kept[1] = false;
        std::array::from_fn(|axis| if kept[axis] { velocity[axis] } else { 0.0 })
    }
}

pub(crate) fn named(mut name: Component, kind: &str, uuid: u128) -> Component {
    name.style.click = None;
    let shown = Box::new(name.clone());
    name.style.insertion = Some(dashed_uuid(uuid));
    name.style.hover = Some(HoverEvent::ShowEntity {
        id: kind.to_owned(),
        uuid,
        name: shown,
    });
    name
}

pub(crate) fn outline(kind: &str, uuid: u128, body: &Body, [yaw, pitch]: [f32; 2]) -> Compound {
    let mut told = Compound::new();
    told.set("id", Tag::text(kind));
    told.set("UUID", Tag::IntArray(split(uuid)));
    told.set("Pos", Tag::List(TagList::doubles(&body.pos)));
    told.set("Motion", Tag::List(TagList::doubles(&body.velocity)));
    told.set("Rotation", Tag::List(TagList::floats(&[yaw, pitch])));
    told.set("OnGround", Tag::Byte(i8::from(body.on_ground)));
    told.set("fall_distance", Tag::Double(body.fallen));
    told
}

impl Being {
    pub(crate) fn of_player(sheet: Sheet) -> Self {
        let [x, y, z] = sheet.pos;
        Being {
            id: sheet.entity_id,
            uuid: sheet.uuid,
            rank: sheet.rank,
            kind: PLAYER,
            title: player_display_name(&sheet.name, sheet.uuid),
            pos: sheet.pos,
            yaw: sheet.yaw,
            pitch: sheet.pitch,
            eyes: sheet.posture.eye_height(),
            bounds: Aabb {
                min: [x - HALF_WIDTH, y, z - HALF_WIDTH],
                max: [x + HALF_WIDTH, y + sheet.posture.height(), z + HALF_WIDTH],
            },
            alive: sheet.alive,
            tags: Vec::new(),
            nature: Nature::Player(sheet),
        }
    }

    pub(crate) fn of_body(
        (id, uuid): (i32, u128),
        (kind, nature): (&'static str, Nature),
        name: Component,
        body: &Body,
        eyes: f64,
    ) -> Self {
        Being {
            id,
            uuid,
            rank: id,
            kind,
            nature,
            title: named(name, kind, uuid),
            pos: body.pos,
            yaw: 0.0,
            pitch: 0.0,
            eyes,
            bounds: body.bounds(),
            alive: true,
            tags: Vec::new(),
        }
    }

    pub(crate) fn player(&self) -> Option<&Sheet> {
        match &self.nature {
            Nature::Player(sheet) => Some(sheet),
            _ => None,
        }
    }

    pub(crate) fn name(&self) -> String {
        plain_text(&self.title)
    }

    pub(crate) fn shown(&self) -> Arg {
        Arg::Comp(Box::new(self.title.clone()))
    }

    pub(crate) fn eye(&self) -> [f64; 3] {
        let [x, y, z] = self.pos;
        [x, y + self.eyes, z]
    }
}

impl Realm {
    pub(crate) async fn crowd(&self, everything: bool) -> Vec<Being> {
        let sheets = self.registry.sheets().into_iter();
        let mut crowd: Vec<Being> = sheets.map(Being::of_player).collect();
        if everything {
            self.registry.items.census(&mut crowd);
            self.registry.orbs.census(&mut crowd);
            self.registry.arrows.census(&mut crowd);
            self.registry.creatures.census(&mut crowd);
            let bodies = self.simulate(|simulation| simulation.census()).await;
            crowd.extend(bodies.into_iter().flatten());
            crowd.sort_by_key(|being| being.rank);
        }
        crowd
    }

    pub(crate) async fn portray(&self, being: &Being) -> Option<Compound> {
        let id = being.id;
        match being.nature {
            Nature::Player(_) => {
                let told = self.visit(being, |host| {
                    Box::pin(async move {
                        let session = &*host.session;
                        let (player, uuid) = (&session.player, session.uuid);
                        let mut told = persistence::portray(&session.registry, uuid, player);
                        let held = player.inventory.slots.get(player.inventory.selected);
                        let held = held.and_then(Option::as_ref);
                        if let Some(held) = held.and_then(|held| write_stack(Compound::new(), held))
                        {
                            told.set(HELD, Tag::Compound(held));
                        }
                        told
                    })
                });
                told?.answer().await
            }
            Nature::Creature => self.registry.creatures.portray(id),
            Nature::Item => self.registry.items.portray(id),
            Nature::Orb => self.registry.orbs.portray(id),
            Nature::Arrow => self.registry.arrows.portray(id),
            Nature::Body => {
                let told = self.simulate(move |simulation| simulation.portray(id));
                told.await.flatten()
            }
        }
    }

    pub(crate) async fn kill(&self, being: &Being, until: Instant) {
        let id = being.id;
        match being.nature {
            Nature::Player(_) => {
                let struck = self.visit(being, |host| {
                    Box::pin(async move {
                        let blow = DamageSource::environment(GENERIC_KILL);
                        let session = &mut *host.session;
                        host.lost |=
                            hurt(host.stream, host.framing, session, &blow, f32::MAX).await;
                    })
                });
                if let Some(struck) = struck {
                    struck.wait(until).await;
                }
            }
            Nature::Creature => self.registry.creatures.slay(&self.registry, id),
            Nature::Item => self.registry.items.discard(id),
            Nature::Orb => self.registry.orbs.discard(id),
            Nature::Arrow => self.registry.arrows.discard(id),
            Nature::Body => {
                self.simulate(move |simulation| simulation.discard(id))
                    .await;
            }
        }
    }

    pub(crate) async fn shift(&self, being: &Being, place: Place) {
        let id = being.id;
        match being.nature {
            Nature::Player(_) => {}
            Nature::Creature => self.registry.creatures.shift(id, &place),
            Nature::Item => self.registry.items.shift(id, &place),
            Nature::Orb => self.registry.orbs.shift(id, &place),
            Nature::Arrow => self.registry.arrows.shift(id, &place),
            Nature::Body => {
                let moved = self.simulate(move |simulation| simulation.shift(id, &place));
                moved.await;
            }
        }
    }
}
