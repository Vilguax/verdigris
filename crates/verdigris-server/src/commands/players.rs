use std::collections::BTreeMap;
use std::sync::Arc;

use tokio::time::Instant;
use verdigris_protocol::commands::{Fault, ItemInput, Selector};
use verdigris_protocol::play::packet_ids::clientbound as play_cb;
use verdigris_protocol::{
    Arg, Component, GameMode, ItemComponents, ItemStack, game_event_payload, item_title,
    player_abilities_payload, system_chat_payload,
};

use super::call::{Call, Outcome};
use super::crowd::Being;
use super::select::Wanted;
use super::text::boxed;
use super::visit::{Host, PATIENCE};
use crate::experience::Experience;
use crate::registry::{GamemodeDecision, Outbound, PlayerRegistry};
use crate::rules::Rule;
use crate::survival::{Noise, play_sound_to_all, random_unit};
use crate::{State, emit_observer_actions, emit_slot_updates, gamemode_list_frame, sync_equipment};

const MODE_EVENT: u8 = 3;
const MOST_STACKS: i32 = 100;
const PICKUP_SOUND: &str = "minecraft:entity.item.pickup";
const PICKUP_VOLUME: f32 = 0.2;

pub(super) fn switch_gamemode(
    registry: &PlayerRegistry,
    uuid: u128,
    mode: GameMode,
) -> Option<Arc<[u8]>> {
    let mode = mode.game_type();
    let GamemodeDecision::Changed { actions, .. } = registry.change_gamemode(uuid, mode) else {
        return None;
    };
    let frame = gamemode_list_frame(uuid, mode)?;
    for sheet in registry.sheets() {
        if sheet.uuid != uuid {
            let _ = sheet.sender.send(Outbound::Frame(Arc::clone(&frame)));
        }
    }
    emit_observer_actions(&actions);
    Some(frame)
}

async fn don(host: &mut Host<'_, '_>, mode: GameMode, news: &[u8], told: Option<Component>) {
    let player = &mut host.session.player;
    player.mode = mode;
    player.digging.abandon();
    player.flying = (mode.abilities_flags() & crate::ABILITY_FLYING) != 0;
    let abilities = player_abilities_payload(mode.abilities_flags());
    let event = game_event_payload(MODE_EVENT, mode.game_type() as f32);
    host.send(play_cb::PLAYER_ABILITIES, &abilities).await;
    host.send_frame(news).await;
    host.send(play_cb::GAME_EVENT, &event).await;
    host.send(play_cb::PLAYER_ABILITIES, &abilities).await;
    if let Some(told) = told {
        let line = system_chat_payload(&told, false);
        host.send(play_cb::SYSTEM_CHAT, &line).await;
    }
}

impl Call {
    fn dress(&self, being: &Being, mode: GameMode, told: Option<Component>) -> bool {
        let Some(news) = switch_gamemode(&self.realm.registry, being.uuid, mode) else {
            return false;
        };
        self.realm.visit(being, move |host| {
            Box::pin(async move { don(host, mode, &news, told).await })
        });
        true
    }

    pub(super) async fn targets_or_myself(
        &self,
        name: &str,
        wanted: Wanted,
    ) -> Result<Vec<Being>, Fault> {
        match (self.given::<&Selector>(name), wanted) {
            (None, _) => Ok(vec![self.myself(wanted).await?]),
            (Some(_), Wanted::Players) => self.players(name).await,
            (Some(_), Wanted::Entities) => self.entities(name).await,
        }
    }
}

pub(super) async fn gamemode(call: &Call) -> Outcome {
    let mode: GameMode = call.need("gamemode")?;
    let shown = Component::translate(format!("gameMode.{}", mode.name()));
    let tells = call.realm.registry.rules.allows(Rule::SendCommandFeedback);
    let mut changed = 0;
    for being in call.targets_or_myself("target", Wanted::Players).await? {
        let own = call.source.entity == Some(being.uuid);
        let told = Component::translate("gameMode.changed").with(boxed(shown.clone()));
        if !call.dress(&being, mode, (!own && tells).then_some(told)) {
            continue;
        }
        changed += 1;
        let line = if own {
            Component::translate("commands.gamemode.success.self")
        } else {
            Component::translate("commands.gamemode.success.other").with(being.shown())
        };
        call.announce(&line.with(boxed(shown.clone())));
    }
    Ok(changed)
}

pub(super) async fn default_gamemode(call: &Call) -> Outcome {
    let mode: GameMode = call.need("gamemode")?;
    let registry = &call.realm.registry;
    registry.set_default_gamemode(mode);
    let mut changed = 0;
    if registry.forces_gamemode {
        for being in call.realm.crowd(false).await {
            changed += i32::from(call.dress(&being, mode, None));
        }
    }
    let shown = Component::translate(format!("gameMode.{}", mode.name()));
    let line = Component::translate("commands.defaultgamemode.success");
    call.announce(&line.with(boxed(shown)));
    Ok(changed)
}

pub(super) async fn experience(call: &Call) -> Outcome {
    let route: Vec<&str> = call.route().split(' ').collect();
    let levels = route.last() == Some(&"levels");
    let unit = if levels { "levels" } else { "points" };
    let registry = &call.realm.registry;
    let action = route.get(1).copied().unwrap_or_default();
    if action == "query" {
        let being = call.player("target").await?;
        let read = |xp: &mut Experience| if levels { xp.level() } else { xp.points() };
        let value = registry.with_experience(being.uuid, read);
        let value = value.unwrap_or_default();
        let line = Component::translate(format!("commands.experience.query.{unit}"))
            .with(being.shown())
            .with(Arg::Int(value));
        call.tell(&line);
        return Ok(value);
    }
    let amount: i32 = call.need("amount")?;
    let change = |xp: &mut Experience| {
        match (action, levels) {
            ("add", false) => xp.give_points(amount),
            ("add", true) => xp.give_levels(amount),
            (_, false) => return xp.set_points(amount),
            (_, true) => xp.set_levels(amount),
        }
        true
    };
    let mut reached = call.players("target").await?;
    reached.retain(|being| registry.with_experience(being.uuid, change) == Some(true));
    if reached.is_empty() {
        return Err(Fault::new("commands.experience.set.points.invalid"));
    }
    let key = format!("commands.experience.{action}.{unit}.success");
    call.announce_count(&key, &reached, &[Arg::Int(amount)]);
    Ok(reached.len() as i32)
}

pub(super) async fn kill(call: &Call) -> Outcome {
    let targets = call.targets_or_myself("targets", Wanted::Entities).await?;
    let until = Instant::now() + PATIENCE;
    for being in &targets {
        call.realm.kill(being, until).await;
    }
    call.announce_count("commands.kill.success", &targets, &[]);
    Ok(targets.len() as i32)
}

struct Gift {
    item: i32,
    components: ItemComponents,
    count: i32,
    pile: i32,
}

impl Gift {
    fn stack(&self, count: i32) -> ItemStack {
        ItemStack::with_components(self.item, count, self.components.clone())
    }
}

async fn receive(host: &mut Host<'_, '_>, gift: &Gift) {
    let mut left = gift.count;
    let mut changed = BTreeMap::new();
    while left > 0 && !host.lost {
        let part = left.min(gift.pile);
        left -= part;
        let session = &mut *host.session;
        let player = &mut session.player;
        let (rest, updates) = player.pick_up(gift.stack(part));
        changed.extend(updates.into_iter().map(|update| (update.menu_slot, update)));
        let items = &session.registry.items;
        let (eye, look) = (player.bucket_eye(), [player.yaw, player.pitch]);
        if rest == ItemStack::Empty {
            items.flash(eye, look, gift.stack(1));
            let sway = random_unit(&mut session.rng) - random_unit(&mut session.rng);
            let noise = Noise {
                volume: PICKUP_VOLUME,
                pitch: (sway * 0.7 + 1.0) * 2.0,
                ..Noise::of_player(PICKUP_SOUND)
            };
            host.lost = play_sound_to_all(host.stream, host.framing, session, noise).await;
        } else {
            items.hand(eye, look, rest, session.uuid);
        }
    }
    let updates = changed.into_values().collect();
    let player = &mut host.session.player;
    host.lost |= emit_slot_updates(host.stream, host.framing, State::Play, player, updates).await;
    sync_equipment(host.session);
}

pub(super) async fn give(call: &Call) -> Outcome {
    let given: &ItemInput = call.need("item")?;
    let ItemInput {
        item, components, ..
    } = given;
    let count: i32 = call.given("count").unwrap_or(1);
    let targets = call.players("targets").await?;
    given.check()?;
    let title = boxed(item_title(*item, components));
    let pile = components.max_stack_size(*item).max(1);
    let most = pile * MOST_STACKS;
    if count > most {
        let line = Component::translate("commands.give.failed.toomanyitems")
            .with(Arg::Int(most))
            .with(title);
        return Err(Fault::saying(line));
    }
    let until = Instant::now() + PATIENCE;
    for being in &targets {
        let gift = Gift {
            item: *item,
            components: components.clone(),
            count,
            pile,
        };
        let received = call.realm.visit(being, move |host| {
            Box::pin(async move { receive(host, &gift).await })
        });
        if let Some(received) = received {
            received.wait(until).await;
        }
    }
    call.announce_count("commands.give.success", &targets, &[Arg::Int(count), title]);
    Ok(targets.len() as i32)
}
