use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use verdigris_protocol::{
    GameMode, ItemComponents, UseItem, component_ids, item_id_of_name, read_var_int, write_var_int,
};

use crate::Session;
use crate::arrows::swung;
use crate::brandish::Raised;
use crate::dice::{Dice, Luck};
use crate::eating::Hand;
use crate::enchants::{Enchant, Enchants};
use crate::player::ItemSlot;
use crate::quiver::{self, is_arrow};
use crate::survival::Noise;
use crate::volley::{Archer, Force, Round, fire, put_back, resound, squared};

const SWIFTNESS: f32 = 3.15;
const FULL_LOAD: f32 = 1.25;
const QUICKER: f32 = 0.25;
const TICKS_PER_SECOND: f32 = 20.0;
const STARTED: f32 = 0.2;
const HALFWAY: f32 = 0.5;
const HUSHED: f32 = 0.5;
const START: &str = "minecraft:item.crossbow.loading_start";
const QUICK_START: [&str; 3] = [
    "minecraft:item.crossbow.quick_charge_1",
    "minecraft:item.crossbow.quick_charge_2",
    "minecraft:item.crossbow.quick_charge_3",
];
const MIDDLE: &str = "minecraft:item.crossbow.loading_middle";
const END: &str = "minecraft:item.crossbow.loading_end";
const SHOT: &str = "minecraft:item.crossbow.shoot";

static CROSSBOW: LazyLock<Option<i32>> = LazyLock::new(|| item_id_of_name("minecraft:crossbow"));

pub(crate) fn is_crossbow(item: i32) -> bool {
    *CROSSBOW == Some(item)
}

#[derive(Default)]
pub(crate) struct Cues {
    started: AtomicBool,
    halfway: AtomicBool,
}

impl Cues {
    pub(crate) fn rearm(&self) {
        self.started.store(false, Ordering::Relaxed);
        self.halfway.store(false, Ordering::Relaxed);
    }

    fn heard(&self, share: f32, quick: i32) -> Vec<&'static str> {
        if share < STARTED {
            self.rearm();
        }
        let mut heard = Vec::new();
        if share >= STARTED && !self.started.swap(true, Ordering::Relaxed) {
            let rank = usize::try_from(quick - 1).ok();
            let start = rank.map(|rank| QUICK_START[rank.min(QUICK_START.len() - 1)]);
            heard.push(start.unwrap_or(START));
        }
        if quick <= 0 && share >= HALFWAY && !self.halfway.swap(true, Ordering::Relaxed) {
            heard.push(MIDDLE);
        }
        heard
    }
}

fn quickness(weapon: &ItemSlot) -> i32 {
    Enchants::of(Some(weapon)).level(Enchant::QuickCharge)
}

fn share(ticks: i32, quick: i32) -> f32 {
    let seconds = (FULL_LOAD - QUICKER * quick as f32).max(0.0);
    ticks as f32 / (seconds * TICKS_PER_SECOND).floor()
}

fn read_charge(mut value: &[u8]) -> Option<Vec<ItemSlot>> {
    let whole = |value: &mut &[u8]| {
        let (number, used) = read_var_int(value).ok()??;
        *value = value.get(used..)?;
        Some(number)
    };
    let count = whole(&mut value)?;
    let one = |_| {
        Some(ItemSlot {
            item: whole(&mut value)?,
            count: whole(&mut value)?,
            components: ItemComponents::read(&mut value).ok()?,
        })
    };
    (0..count).map(one).collect()
}

pub(crate) fn charge_of(weapon: &ItemSlot) -> Vec<ItemSlot> {
    let value = weapon.components.get(component_ids().charged_projectiles);
    value.and_then(read_charge).unwrap_or_default()
}

fn charged(weapon: &ItemSlot, ammo: &[ItemSlot]) -> ItemSlot {
    let mut value = Vec::new();
    write_var_int(ammo.len() as i32, &mut value);
    for one in ammo {
        write_var_int(one.item, &mut value);
        write_var_int(one.count, &mut value);
        one.components.write(&mut value);
    }
    let ty = component_ids().charged_projectiles;
    let components = weapon.components.with(ty, value);
    ItemSlot {
        components: components.unwrap_or_else(|_| weapon.components.clone()),
        ..weapon.clone()
    }
}

fn emptied(weapon: &ItemSlot) -> ItemSlot {
    let ty = component_ids().charged_projectiles;
    ItemSlot {
        components: weapon.components.restored(ty),
        ..weapon.clone()
    }
}

fn load(session: &mut Session<'_>, hand: Hand, weapon: &ItemSlot) -> Vec<i16> {
    if !charge_of(weapon).is_empty() {
        return Vec::new();
    }
    let volley = quiver::draw(&mut session.player, weapon);
    if volley.ammo.is_empty() {
        return Vec::new();
    }
    let case = hand.case(&session.player);
    let loaded = charged(weapon, &volley.ammo);
    session.player.set_window_slot(case, loaded.into());
    let pitch = 1.0 / (Luck(&mut session.rng).float() * 0.5 + 1.0) + 0.2;
    let noise = Noise {
        pitch,
        ..Noise::of_player(END)
    };
    resound(session, noise);
    volley.emptied.into_iter().chain([case]).collect()
}

pub(crate) fn advance(session: &mut Session<'_>, raised: Raised) {
    let Some(weapon) = raised.hand.held(&session.player) else {
        return;
    };
    let quick = quickness(&weapon);
    let share = share(raised.ticks, quick);
    for event in session.registry.cues.heard(share, quick) {
        let noise = Noise {
            volume: HUSHED,
            ..Noise::of_player(event)
        };
        resound(session, noise);
    }
    if share >= 1.0 {
        for case in load(session, raised.hand, &weapon) {
            session.player.fighter.scuff_next(case);
        }
    }
}

pub(crate) fn release(session: &mut Session<'_>, raised: Raised) {
    let Some(weapon) = raised.hand.held(&session.player) else {
        return;
    };
    if share(raised.ticks, quickness(&weapon)) >= 1.0 {
        for case in load(session, raised.hand, &weapon) {
            session.player.fighter.scuff(case);
        }
    }
}

fn twang(rank: usize, dice: &mut dyn Dice) -> f32 {
    match rank {
        0 => 1.0,
        _ => {
            let lift = if rank.is_multiple_of(2) { 0.43 } else { 0.63 };
            1.0 / (dice.float() * 0.5 + 1.8) + lift
        }
    }
}

fn discharge(
    archer: &Archer,
    weapon: &mut Option<ItemSlot>,
    look: [f32; 2],
    dice: &mut dyn Dice,
) -> Round {
    let charge = weapon.as_ref().map(charge_of).unwrap_or_default();
    *weapon = weapon.as_ref().map(emptied);
    let [head, pitch] = squared(look);
    let force = Force {
        power: SWIFTNESS,
        critical: true,
        bolt: true,
    };
    let toward = |angle| swung(head, pitch, angle);
    fire(archer, weapon, charge, force, toward, dice)
}

pub(crate) fn shoot(session: &mut Session<'_>, packet: &UseItem) -> bool {
    let player = &session.player;
    let Some(hand) = Hand::from_id(packet.hand).filter(|_| packet.sequence >= 0) else {
        return false;
    };
    let mut weapon = hand.held(player).filter(|held| {
        is_crossbow(held.item)
            && player.mode != GameMode::Spectator
            && !player.fighter.cooldowns.holds(held.item)
    });
    let charge = weapon.as_ref().map(charge_of).unwrap_or_default();
    if charge.is_empty() || !charge.iter().all(|ammo| is_arrow(ammo.item)) {
        return false;
    }
    let look = [player.fighter.head, player.pitch];
    let archer = Archer::of(session);
    let round = discharge(&archer, &mut weapon, look, &mut Luck(&mut session.rng));
    for (rank, shot) in round.shots.into_iter().enumerate() {
        let noise = Noise {
            pitch: twang(rank, &mut Luck(&mut session.player.fighter.own_rng)),
            ..Noise::of_player(SHOT)
        };
        resound(session, noise);
        session.registry.arrows.launch(&session.registry, shot);
    }
    put_back(session, hand, weapon, round.worn);
    if session.player.survival.is_using() {
        let case = hand.case(&session.player);
        session.player.fighter.scuff(case);
    } else {
        session.player.fighter.outdate();
    }
    session.player.fighter.owe(packet.sequence);
    true
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::Value;

    use super::*;
    use crate::enchants::tests::enchanted;
    use crate::player::PlayerState;
    use crate::playerdata::{read_stack, write_stack};
    use crate::volley::tests::Case;
    use verdigris_protocol::component_type_id;
    use verdigris_protocol::nbtfile::{Compound, NbtText, Tag, decode_nbt};

    const LOADS: &str = include_str!("../../../tests-data/player-ammo.json");

    fn crossbow(quick: i32) -> ItemSlot {
        let levels = [("quick_charge", quick)];
        enchanted(CROSSBOW.unwrap(), &levels[..usize::from(quick > 0)])
    }

    #[test]
    fn charge_entendue_et_finie_aux_ticks_du_jeu() {
        let recorded: Value = serde_json::from_str(LOADS).unwrap();
        let loads = recorded["loads"].as_array().unwrap();
        assert_eq!(loads.len(), 7);
        let cues = Cues::default();
        for told in loads {
            let quick = quickness(&crossbow(told[0].as_i64().unwrap() as i32));
            assert_eq!(told[0], quick);
            cues.rearm();
            let mut sounds = Vec::new();
            let mut loaded = false;
            for tick in 1..=30 {
                let share = share(tick - 1, quick);
                let mut heard = cues.heard(share, quick);
                if share >= 1.0 && !std::mem::replace(&mut loaded, true) {
                    heard.push(END);
                }
                sounds.extend(
                    heard
                        .into_iter()
                        .map(|name| serde_json::json!([tick, name])),
                );
            }
            assert_eq!(Value::from(sounds), told[1], "charge rapide {quick}");
            let first = (0..30).find(|ticks| share(*ticks, quick) >= 1.0);
            assert_eq!(first.map(i64::from), told[2].as_i64(), "relâchée");
        }
    }

    #[test]
    fn deux_arbaletes_se_partagent_leurs_bruits() {
        let cues = Cues::default();
        let mut heard = Vec::new();
        for tick in 0..30 {
            for late in [0, 3] {
                if tick >= late {
                    let sounds = cues.heard(share(tick - late, 0), 0);
                    heard.extend(sounds.into_iter().map(|name| (tick, late, name)));
                }
            }
        }
        let again = [5, 6, 7, 8].map(|tick| (tick, 0, START));
        assert_eq!(heard, [&again[..], &[(13, 0, MIDDLE)]].concat());
    }

    #[test]
    fn charge_ecrite_puis_relue() {
        let bare = crossbow(3);
        assert!(charge_of(&bare).is_empty());
        let arrow = ItemSlot::new(item_id_of_name("minecraft:arrow").unwrap(), 1);
        let ammo = vec![arrow.clone(), enchanted(arrow.item, &[("unbreaking", 1)])];
        let full = charged(&bare, &ammo);
        assert_eq!(charge_of(&full), ammo);
        assert_eq!(emptied(&full), bare);
        assert_eq!(read_charge(&[2, 1, 1, 0, 0]), None);
        assert_eq!(read_charge(&[]), None);
    }

    #[test]
    fn charge_bornee_comme_sur_le_jeu() {
        let recorded: Value = serde_json::from_str(LOADS).unwrap();
        let bare = crossbow(0);
        let arrow = ItemSlot::new(item_id_of_name("minecraft:arrow").unwrap(), 1);
        for told in recorded["sizes"].as_array().unwrap() {
            let size = told[0].as_u64().unwrap() as usize;
            let full = charged(&bare, &vec![arrow.clone(); size]);
            assert_eq!(told[1], charge_of(&full).len(), "{told}");
        }
    }

    fn flat(tag: &Tag) -> String {
        if let Some(entry) = tag.as_compound() {
            let field = |(name, tag): (&NbtText, &Tag)| (name.to_text().unwrap(), flat(tag));
            let fields: BTreeMap<_, _> = entry.iter().map(field).collect();
            return format!("{fields:?}");
        }
        match tag.as_list() {
            Some(list) => format!("{:?}", list.iter().map(flat).collect::<Vec<_>>()),
            None => format!("{tag:?}"),
        }
    }

    #[test]
    fn arbalete_chargee_sauvee_comme_par_le_jeu() {
        let recorded: Value = serde_json::from_str(LOADS).unwrap();
        let saved = recorded["saved"].as_array().unwrap();
        assert_eq!(saved.len(), 12);
        for told in saved {
            let hex = told[3].as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len() / 2)
                .map(|rank| u8::from_str_radix(&hex[2 * rank..2 * rank + 2], 16).unwrap())
                .collect();
            let root = decode_nbt(&bytes).unwrap();
            let stored = root.get("stack").and_then(Tag::as_compound).unwrap();
            let kept = read_stack(stored).unwrap().unwrap();
            let shafts = charge_of(&kept);
            let mode = match told[0].as_str().unwrap() {
                "creative" => GameMode::Creative,
                _ => GameMode::Survival,
            };
            let mut player = PlayerState::with_mode("Alice", mode);
            let intangible = component_type_id("minecraft:intangible_projectile").unwrap();
            let supply = ItemSlot {
                count: 5,
                components: shafts[0].components.restored(intangible),
                ..shafts[0].clone()
            };
            player.set_window_slot(9, supply.into());
            let levels = [("multishot", 1)];
            let bare = enchanted(kept.item, &levels[..told[2].as_u64().unwrap() as usize]);
            let ammo = quiver::draw(&mut player, &bare).ammo;
            assert_eq!(ammo, shafts, "{told}");
            let written = write_stack(Compound::new(), &charged(&bare, &ammo)).unwrap();
            let [written, stored] =
                [written, stored.clone()].map(|entry| flat(&Tag::Compound(entry)));
            assert_eq!(written, stored, "{told}");
        }
    }

    #[test]
    fn deux_mille_tirs_d_arbalete_du_jeu_au_bit_pres() {
        let cases = Case::recorded(true);
        assert_eq!(cases.len(), 2000);
        let mut fans = 0;
        for case in cases {
            let bare = case.weapon();
            let mut ammo = case.supplied(&bare);
            ammo[0].components = ItemComponents::EMPTY;
            fans += usize::from(ammo.len() > 1);
            let mut weapon = Some(charged(&bare, &ammo));
            let [mut level, mut own] = case.dice();
            let look = [case.angle(10), case.angle(11)];
            let round = discharge(&case.archer(), &mut weapon, look, &mut level);
            let shots = 0..round.shots.len();
            let heard: Vec<f32> = shots.map(|rank| twang(rank, &mut own)).collect();
            case.check(&round, weapon.as_ref(), &heard, &own);
        }
        assert!(fans >= 1500, "{fans} tirs multiples");
    }
}
