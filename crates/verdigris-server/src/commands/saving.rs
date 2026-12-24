use verdigris_protocol::Component;
use verdigris_protocol::commands::Fault;

use super::call::{Call, Outcome};
use crate::persistence;

pub(super) async fn save_all(call: &Call) -> Outcome {
    call.tell(&Component::translate("commands.save.saving"));
    let registry = &call.realm.registry;
    let players = persistence::request_saves(registry);
    let (chunks, players) = tokio::join!(registry.core.save_chunks(), players.finish());
    if !(chunks && players) {
        return Err(Fault::new("commands.save.failed"));
    }
    call.announce(&Component::translate("commands.save.success"));
    Ok(1)
}

pub(super) async fn autosave(call: &Call, active: bool) -> Outcome {
    let (done, already) = if active {
        ("commands.save.enabled", "commands.save.alreadyOn")
    } else {
        ("commands.save.disabled", "commands.save.alreadyOff")
    };
    if !call.realm.registry.core.switch_autosave(active) {
        return Err(Fault::new(already));
    }
    call.announce(&Component::translate(done));
    Ok(1)
}

pub(super) async fn stop(call: &Call) -> Outcome {
    call.announce(&Component::translate("commands.stop.stopping"));
    call.realm.registry.core.stop();
    Ok(1)
}
