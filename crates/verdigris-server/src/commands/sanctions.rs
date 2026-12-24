use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use tokio::task::spawn_blocking;
use tracing::error;
use verdigris_protocol::commands::{Fault, Selector};
use verdigris_protocol::{Arg, Component, offline_uuid, validate_name};

use super::call::{Call, Outcome};
use super::crowd::Being;
use super::order::shelved;
use super::select::{Wanted, found};
use super::text::{boxed, joined, text};
use crate::access::{
    AccessLists, Ban, BanDetails, DISCONNECT_BANNED, DISCONNECT_NOT_WHITELISTED, IpBan, Profile,
};
use crate::broadcast_permission_change;
use crate::english::plain_text;
use crate::playerdata::dashed_uuid;
use crate::registry::{ControlMsg, Outbound, PlayerRegistry, Sheet};

const DISCONNECT_IP_BANNED: &str = "multiplayer.disconnect.ip_banned";
const DISCONNECT_KICKED: &str = "multiplayer.disconnect.kicked";

type Lookup = fn(&AccessLists, &str) -> Option<Profile>;
type Change = fn(&Arc<PlayerRegistry>, &AccessLists, &Profile) -> bool;

fn failed() -> Fault {
    Fault::new("command.failed")
}

fn access(registry: &PlayerRegistry) -> Result<&AccessLists, Fault> {
    registry.access().map(Arc::as_ref).ok_or_else(failed)
}

fn disconnect(sheet: &Sheet, reason: &Component) {
    let reason = Box::new(reason.clone());
    let farewell = Outbound::Control(ControlMsg::Disconnect { reason });
    let _ = sheet.sender.send(farewell);
}

fn resolve(registry: &PlayerRegistry, name: &str, lookup: Lookup) -> Result<Profile, Fault> {
    let access = access(registry)?;
    if let Some(profile) = lookup(access, name) {
        return Ok(profile);
    }
    if let Some(sheet) = registry.sheet_named(name) {
        return Ok(Profile {
            uuid: sheet.uuid,
            name: sheet.name,
        });
    }
    if let Some(profile) = access.cached(name) {
        return Ok(profile);
    }
    let unknown = || Fault::new("argument.player.unknown");
    if let Some(accounts) = registry.login.accounts() {
        validate_name(name).map_err(|_| unknown())?;
        return accounts.profile(name).map_err(|_| unknown());
    }
    let name = name.to_lowercase();
    Ok(Profile {
        uuid: offline_uuid(&name),
        name,
    })
}

impl Call {
    async fn blocking<T: Send + 'static>(
        &self,
        act: impl FnOnce(&Arc<PlayerRegistry>) -> T + Send + 'static,
    ) -> Result<T, Fault> {
        let registry = Arc::clone(&self.realm.registry);
        let done = spawn_blocking(move || act(&registry)).await;
        done.map_err(|err| {
            error!(erreur = %err, "commande d'administration interrompue");
            failed()
        })
    }

    async fn profiles(&self, lookup: Lookup) -> Result<Vec<Profile>, Fault> {
        let selector: &Selector = self.need("targets")?;
        if let Selector::Name(name) = selector {
            let name = name.clone();
            let found = self.blocking(move |registry| resolve(registry, &name, lookup));
            return Ok(vec![found.await??]);
        }
        let found = found(&self.realm, &self.source, selector, Wanted::Players).await?;
        let sheets = found.iter().filter_map(|being| being.player());
        let profiles = sheets.map(|sheet| Profile {
            uuid: sheet.uuid,
            name: sheet.name.clone(),
        });
        Ok(profiles.collect())
    }

    async fn change_each(&self, key: &str, lookup: Lookup, change: Change) -> Outcome {
        let mut changed = 0;
        for profile in self.profiles(lookup).await? {
            let name = text(profile.name.as_str());
            let done = self.blocking(move |registry| {
                let access = access(registry)?;
                Ok(change(registry, access, &profile))
            });
            if done.await?? {
                changed += 1;
                self.announce(&Component::translate(format!("{key}.success")).with(name));
            }
        }
        match changed {
            0 => Err(Fault::new(&format!("{key}.failed"))),
            changed => Ok(changed),
        }
    }

    async fn details(&self) -> BanDetails {
        let reason = self.message("reason").await;
        BanDetails::new(
            &plain_text(&self.source.name),
            reason.map(|reason| plain_text(&reason)),
        )
    }

    fn expel_unlisted(&self) -> Result<(), Fault> {
        let registry = &self.realm.registry;
        let access = access(registry)?;
        if !access.enforced() {
            return Ok(());
        }
        let reason = Component::translate(DISCONNECT_NOT_WHITELISTED);
        for sheet in registry.sheets() {
            if !access.listed(sheet.uuid, registry.is_op(sheet.uuid, &sheet.name)) {
                disconnect(&sheet, &reason);
            }
        }
        Ok(())
    }
}

fn nobody(_: &AccessLists, _: &str) -> Option<Profile> {
    None
}

fn refresh_level(registry: &Arc<PlayerRegistry>, profile: &Profile) {
    let level = registry.level_of(profile.uuid, &profile.name);
    broadcast_permission_change(registry, profile.uuid, level);
}

pub(super) async fn op(call: &Call) -> Outcome {
    let promote: Change = |registry, access, profile| {
        let added = access.add_op(profile.uuid, &profile.name, registry.op_level());
        if added {
            refresh_level(registry, profile);
        }
        added
    };
    call.change_each("commands.op", nobody, promote).await
}

pub(super) async fn deop(call: &Call) -> Outcome {
    let demote: Change = |registry, access, profile| {
        let removed = access.remove_op(profile.uuid);
        if removed {
            refresh_level(registry, profile);
        }
        removed
    };
    let lookup: Lookup = AccessLists::op_named;
    let changed = call.change_each("commands.deop", lookup, demote).await?;
    call.expel_unlisted()?;
    Ok(changed)
}

pub(super) async fn ban(call: &Call) -> Outcome {
    let mut banned = 0;
    let profiles = call.profiles(nobody).await?;
    let details = call.details().await;
    for profile in profiles {
        let success = Component::translate("commands.ban.success")
            .with(text(profile.name.as_str()))
            .with(details.reason());
        let (uuid, details) = (profile.uuid, details.clone());
        let ban = Ban { profile, details };
        let done = call.blocking(move |registry| Ok(access(registry)?.ban(ban)));
        if done.await?? {
            banned += 1;
            call.announce(&success);
            if let Some(sheet) = call.realm.registry.sheet_of(uuid) {
                disconnect(&sheet, &Component::translate(DISCONNECT_BANNED));
            }
        }
    }
    match banned {
        0 => Err(Fault::new("commands.ban.failed")),
        banned => Ok(banned),
    }
}

pub(super) async fn ban_ip(call: &Call) -> Outcome {
    let registry = &call.realm.registry;
    let target: &str = call.need("target")?;
    let address = target.parse::<Ipv4Addr>().ok().map(IpAddr::V4);
    let of_player = || registry.address_of(registry.sheet_named(target)?.uuid);
    let ip = address
        .or_else(of_player)
        .ok_or_else(|| Fault::new("commands.banip.invalid"))?
        .to_canonical();
    let details = call.details().await;
    let success = Component::translate("commands.banip.success")
        .with(text(ip.to_string()))
        .with(details.reason());
    let done = call.blocking(move |registry| Ok(access(registry)?.ban_ip(IpBan { ip, details })));
    if !done.await?? {
        return Err(Fault::new("commands.banip.failed"));
    }
    call.announce(&success);
    let mut reached = registry.sheets();
    reached.retain(|sheet| registry.address_of(sheet.uuid) == Some(ip));
    if !reached.is_empty() {
        let names = reached.iter().cloned().map(Being::of_player);
        let info = Component::translate("commands.banip.info")
            .with(Arg::Int(reached.len() as i32))
            .with(boxed(joined(names.map(|being| being.title).collect())));
        call.announce(&info);
    }
    for sheet in &reached {
        disconnect(sheet, &Component::translate(DISCONNECT_IP_BANNED));
    }
    Ok(reached.len() as i32)
}

pub(super) async fn pardon(call: &Call) -> Outcome {
    let lookup: Lookup = AccessLists::ban_named;
    let pardon: Change = |_, access, profile| access.pardon(profile.uuid);
    call.change_each("commands.pardon", lookup, pardon).await
}

pub(super) async fn pardon_ip(call: &Call) -> Outcome {
    let target: &str = call.need("target")?;
    let ip = target.parse::<Ipv4Addr>();
    let ip = IpAddr::V4(ip.map_err(|_| Fault::new("commands.pardonip.invalid"))?);
    let done = call.blocking(move |registry| Ok(access(registry)?.pardon_ip(ip)));
    if !done.await?? {
        return Err(Fault::new("commands.pardonip.failed"));
    }
    call.announce(&Component::translate("commands.pardonip.success").with(text(ip.to_string())));
    Ok(1)
}

pub(super) async fn ban_list(call: &Call) -> Outcome {
    let access = access(&call.realm.registry)?;
    let mut entries = Vec::new();
    if call.route() != "banlist ips" {
        let bans = shelved(access.bans(), |ban| dashed_uuid(ban.profile.uuid));
        let bans = bans.into_iter();
        entries.extend(bans.map(|ban| (ban.profile.name, ban.details)));
    }
    if call.route() != "banlist players" {
        let bans = shelved(access.ip_bans(), |ban| ban.ip.to_string());
        let bans = bans.into_iter();
        entries.extend(bans.map(|ban| (ban.ip.to_string(), ban.details)));
    }
    let count = entries.len() as i32;
    call.tell(&match count {
        0 => Component::translate("commands.banlist.none"),
        count => Component::translate("commands.banlist.list").with(Arg::Int(count)),
    });
    for (target, details) in entries {
        let entry = Component::translate("commands.banlist.entry")
            .with(text(target))
            .with(text(details.source.as_str()))
            .with(details.reason());
        call.tell(&entry);
    }
    Ok(count)
}

pub(super) async fn kick(call: &Call) -> Outcome {
    let targets = call.players("targets").await?;
    let reason = call.message("reason").await;
    let reason = reason.unwrap_or_else(|| Component::translate(DISCONNECT_KICKED));
    for being in &targets {
        let success = Component::translate("commands.kick.success")
            .with(being.shown())
            .with(boxed(reason.clone()));
        if let Some(sheet) = being.player() {
            disconnect(sheet, &reason);
        }
        call.announce(&success);
    }
    Ok(targets.len() as i32)
}

pub(super) async fn white_list(call: &Call) -> Outcome {
    match call.route() {
        "whitelist add targets" => {
            let list: Change = |_, access, profile| access.list(profile.clone());
            return call
                .change_each("commands.whitelist.add", nobody, list)
                .await;
        }
        "whitelist remove targets" => {
            let lookup: Lookup = AccessLists::listed_named;
            let unlist: Change = |_, access, profile| access.unlist(profile.uuid);
            let key = "commands.whitelist.remove";
            let removed = call.change_each(key, lookup, unlist).await?;
            call.expel_unlisted()?;
            return Ok(removed);
        }
        "whitelist list" => return listed(call),
        "whitelist reload" => {
            call.blocking(|registry| access(registry).map(AccessLists::reload_white_list))
                .await??;
            call.announce(&Component::translate("commands.whitelist.reloaded"));
        }
        route => {
            let active = route == "whitelist on";
            let switched =
                call.blocking(move |registry| Ok(access(registry)?.switch_white_list(active)));
            let (done, already) = if active {
                ("commands.whitelist.enabled", "commands.whitelist.alreadyOn")
            } else {
                (
                    "commands.whitelist.disabled",
                    "commands.whitelist.alreadyOff",
                )
            };
            if !switched.await?? {
                return Err(Fault::new(already));
            }
            call.announce(&Component::translate(done));
        }
    }
    call.expel_unlisted()?;
    Ok(1)
}

fn listed(call: &Call) -> Outcome {
    let access = access(&call.realm.registry)?;
    let listed = shelved(access.listed_profiles(), |profile| {
        dashed_uuid(profile.uuid)
    });
    let names: Vec<&str> = listed.iter().map(|profile| profile.name.as_str()).collect();
    call.tell(&if names.is_empty() {
        Component::translate("commands.whitelist.none")
    } else {
        Component::translate("commands.whitelist.list")
            .with(Arg::Int(names.len() as i32))
            .with(text(names.join(", ")))
    });
    Ok(names.len() as i32)
}
