use tracing::info;
use verdigris_protocol::commands::Fault;
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::survival::change_difficulty_payload;
use verdigris_protocol::survival::packet_ids::clientbound::CHANGE_DIFFICULTY;
use verdigris_protocol::{Component, game_event_payload};

use super::call::{Call, Outcome};
use crate::broadcast_to_all;
use crate::difficulty::Difficulty;
use crate::weather::{Weather, weather_transition};

const UNTIMED: i32 = -1;

pub(super) async fn weather(call: &Call) -> Outcome {
    let registry = &call.realm.registry;
    let mut words = call.route().split(' ').skip(1);
    let kind = words.next().unwrap_or_default();
    let to = match kind {
        "rain" => Weather::Rain,
        "thunder" => Weather::Thunder,
        _ => Weather::Clear,
    };
    let previous = registry.swap_weather(to);
    call.announce(&Component::translate(format!(
        "commands.weather.set.{kind}"
    )));
    for (event, param) in weather_transition(previous, to) {
        let payload = game_event_payload(event, param);
        broadcast_to_all(registry, play_cb::GAME_EVENT, &payload);
    }
    Ok(call.given("duration").unwrap_or(UNTIMED))
}

pub(super) async fn difficulty(call: &Call) -> Outcome {
    let registry = &call.realm.registry;
    let Some(name) = call.route().split(' ').nth(1) else {
        let current = registry.difficulty().value;
        call.tell(&Component::translate("commands.difficulty.query").with(current.label()));
        return Ok(current.id());
    };
    let wanted = Difficulty::parse(name).ok_or_else(|| Fault::new("command.failed"))?;
    let changed = registry.update_difficulty(|state| {
        let differs = state.value != wanted;
        state.value = wanted;
        differs
    });
    let Some(state) = changed else {
        let same = Component::translate("commands.difficulty.failure").with(wanted.label());
        return Err(Fault::saying(same));
    };
    info!(
        valeur = state.value.name(),
        verrou = state.locked,
        "difficulté modifiée"
    );
    let payload = change_difficulty_payload(state.value.id(), state.locked);
    broadcast_to_all(registry, CHANGE_DIFFICULTY, &payload);
    call.announce(&Component::translate("commands.difficulty.success").with(wanted.label()));
    Ok(0)
}
