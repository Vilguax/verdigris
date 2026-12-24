use verdigris_protocol::commands::Fault;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::survival::entity_event_payload;
use verdigris_protocol::{Component, game_event_payload};

use super::call::{Call, Outcome};
use super::text::text;
use crate::registry::{Outbound, PlayerRegistry};
use crate::rules::Rule;
use crate::{broadcast_to_all, frame_arc};

const DEATH_SCREEN_SKIPPED: u8 = 11;
const CRAFTING_LIMITED: u8 = 12;
const DEBUG_REDUCED: i8 = 22;
const DEBUG_WHOLE: i8 = 23;

fn publish(registry: &PlayerRegistry, rule: Rule, value: i32) {
    let announced = |event| {
        let payload = game_event_payload(event, value as f32);
        broadcast_to_all(registry, play_cb::GAME_EVENT, &payload);
    };
    match rule {
        Rule::AdvanceTime => {
            broadcast_to_all(registry, play_cb::SET_TIME, &registry.clocks_payload());
        }
        Rule::ImmediateRespawn => announced(DEATH_SCREEN_SKIPPED),
        Rule::LimitedCrafting => announced(CRAFTING_LIMITED),
        Rule::ReducedDebugInfo => {
            let event = if value != 0 {
                DEBUG_REDUCED
            } else {
                DEBUG_WHOLE
            };
            for sheet in registry.sheets() {
                let payload = entity_event_payload(sheet.entity_id, event);
                if let Some(frame) = frame_arc(play_cb::ENTITY_EVENT, &payload) {
                    let _ = sheet.sender.send(Outbound::Frame(frame));
                }
            }
        }
        _ => {}
    }
}

pub(super) async fn gamerule(call: &Call) -> Outcome {
    let name = call.route().split(' ').nth(1).unwrap_or_default();
    let rule = Rule::named(name).ok_or_else(|| Fault::new("command.failed"))?;
    let registry = &call.realm.registry;
    let line = |key: &str, value: i32| {
        Component::translate(format!("commands.gamerule.{key}"))
            .with(text(rule.name()))
            .with(text(rule.told(value)))
    };
    let flag = call.given::<bool>("value").map(i32::from);
    let Some(value) = flag.or_else(|| call.given("value")) else {
        let value = registry.rules.number(rule);
        call.tell(&line("query", value));
        return Ok(value);
    };
    if !registry.rules.set(rule, value) {
        return Err(Fault::saying(line("not_set", value)));
    }
    publish(registry, rule, value);
    call.announce(&line("set", value));
    Ok(value)
}
