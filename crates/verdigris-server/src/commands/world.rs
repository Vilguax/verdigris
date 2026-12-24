use tracing::info;
use verdigris_protocol::commands::Fault;
use verdigris_protocol::survival::change_difficulty_payload;
use verdigris_protocol::survival::packet_ids::clientbound::CHANGE_DIFFICULTY;
use verdigris_protocol::{ClickEvent, Component, HoverEvent};

use super::call::{Call, Outcome};
use super::text::boxed;
use crate::broadcast_to_all;
use crate::difficulty::Difficulty;
use crate::weather::Sort;

const UNTIMED: i32 = -1;

pub(super) async fn weather(call: &Call) -> Outcome {
    let registry = &call.realm.registry;
    let mut words = call.route().split(' ').skip(1);
    let kind = words.next().unwrap_or_default();
    let sort = match kind {
        "rain" => Sort::Rain,
        "thunder" => Sort::Thunder,
        _ => Sort::Clear,
    };
    let ticks = call.given("duration");
    registry.call_weather(sort, ticks);
    call.announce(&Component::translate(format!(
        "commands.weather.set.{kind}"
    )));
    Ok(ticks.unwrap_or(UNTIMED))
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

pub(super) async fn seed(call: &Call) -> Outcome {
    let seed = call.realm.world.seed();
    let mut copied = Component::text(seed.to_string()).color("green");
    copied.style.insertion = Some(seed.to_string());
    copied.style.click = Some(ClickEvent {
        action: "copy_to_clipboard".to_owned(),
        value: seed.to_string(),
    });
    let hint = Component::translate("chat.copy.click");
    copied.style.hover = Some(HoverEvent::ShowText(Box::new(hint)));
    let framed = Component::translate("chat.square_brackets").with(boxed(copied));
    call.tell(&Component::translate("commands.seed.success").with(boxed(framed)));
    Ok(seed as i32)
}
