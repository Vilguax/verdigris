use tracing::debug;

use verdigris_protocol::combat_tables::WornSlot;
use verdigris_protocol::food::{Consumable, Food, UseAnimation, food_of_item};
use verdigris_protocol::survival::{
    ENTITY_EVENT_USE_ITEM_COMPLETE, LIVING_FLAG_OFF_HAND, LIVING_FLAG_USING_ITEM,
    SOUND_SOURCE_NEUTRAL, entity_event_payload, packet_ids,
};
use verdigris_protocol::{GameMode, ItemStack, UseItem, container_set_slot_payload};

use crate::item_slot::slot_of;
use crate::player::{ItemSlot, PlayerState, SlotUpdate, index_to_menu_slot};
use crate::survival::{self, Noise, play_sound_to_all, random_unit, send};
use crate::transport::ClientStream as TcpStream;
use crate::vitals::MAX_FOOD;
use crate::{Framing, Session, play_cb, sync_equipment};

const BURP: &str = "minecraft:entity.player.burp";
pub(crate) const OFFHAND_CASE: i16 = 45;
const CHEW_DELAY: f32 = 0.21875;
const CHEW_PERIOD: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hand {
    Main,
    Off,
}

impl Hand {
    pub(crate) fn from_id(id: i32) -> Option<Self> {
        match id {
            0 => Some(Hand::Main),
            1 => Some(Hand::Off),
            _ => None,
        }
    }

    pub(crate) fn case(self, player: &PlayerState) -> i16 {
        match self {
            Hand::Main => index_to_menu_slot(player.inventory.selected),
            Hand::Off => OFFHAND_CASE,
        }
    }

    pub(crate) fn held(self, player: &PlayerState) -> Option<ItemSlot> {
        slot_of(player.window_slot(self.case(player)))
    }

    pub(crate) fn worn(self) -> WornSlot {
        match self {
            Hand::Main => WornSlot::MainHand,
            Hand::Off => WornSlot::OffHand,
        }
    }

    pub(crate) fn flags(self) -> u8 {
        match self {
            Hand::Main => LIVING_FLAG_USING_ITEM,
            Hand::Off => LIVING_FLAG_USING_ITEM | LIVING_FLAG_OFF_HAND,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Meal {
    hand: Hand,
    held: ItemSlot,
    food: &'static Food,
    consumable: &'static Consumable,
    left: i32,
}

impl Meal {
    fn begin(player: &PlayerState, hunger: i32, hand: Hand) -> Option<Self> {
        let held = hand.held(player)?;
        let food = food_of_item(held.item)?;
        let consumable = food.consumable.as_ref()?;
        let sated = hunger >= MAX_FOOD && !food.can_always_eat;
        let allowed = match player.mode {
            GameMode::Spectator => false,
            GameMode::Creative => true,
            GameMode::Survival | GameMode::Adventure => !sated,
        };
        allowed.then(|| Meal {
            hand,
            held,
            food,
            consumable,
            left: consumable.duration_ticks(),
        })
    }

    fn is_held(&self, player: &PlayerState) -> bool {
        self.hand
            .held(player)
            .is_some_and(|held| held.same_kind(&self.held))
    }

    fn is_chewing(&self) -> bool {
        let total = self.consumable.duration_ticks();
        let elapsed = total - self.left;
        elapsed as f32 > total as f32 * CHEW_DELAY && self.left % CHEW_PERIOD == 0
    }

    fn chewing(&self, rng: &mut u64) -> Noise<'static> {
        let (volume, pitch) = match self.consumable.animation {
            UseAnimation::Eat => {
                let loud = random_unit(rng) < 0.5;
                let spread = random_unit(rng) - random_unit(rng);
                (if loud { 1.0 } else { 0.5 }, 1.0 + spread * 0.2)
            }
            UseAnimation::Drink => (0.5, 0.9 + random_unit(rng) * 0.1),
        };
        Noise {
            volume,
            pitch,
            ..Noise::of_player(&self.consumable.sound)
        }
    }

    fn swallowing(&self, rng: &mut u64) -> [Noise<'static>; 2] {
        let spread = random_unit(rng) - random_unit(rng);
        [
            Noise {
                source: SOUND_SOURCE_NEUTRAL,
                pitch: 1.0 + spread * 0.4,
                ..Noise::of_player(&self.consumable.sound)
            },
            Noise {
                volume: 0.5,
                pitch: 0.9 + random_unit(rng) * 0.1,
                ..Noise::of_player(BURP)
            },
        ]
    }

    fn consume(&self, player: &mut PlayerState) -> (Vec<SlotUpdate>, ItemStack) {
        let case = self.hand.case(player);
        let Some(held) = self.hand.held(player) else {
            return (Vec::new(), ItemStack::Empty);
        };
        if player.mode == GameMode::Creative {
            return (Vec::new(), ItemStack::Empty);
        }
        let remainder = self
            .food
            .remainder
            .map_or(ItemStack::Empty, |item| ItemStack::new(item, 1));
        if held.count <= 1 {
            player.set_window_slot(case, remainder.clone());
            let update = SlotUpdate {
                menu_slot: case,
                stack: remainder,
            };
            return (vec![update], ItemStack::Empty);
        }
        let kept: ItemStack = held.with_count(held.count - 1).into();
        player.set_window_slot(case, kept.clone());
        let mut updates = vec![SlotUpdate {
            menu_slot: case,
            stack: kept,
        }];
        let (rest, added) = player.pick_up(remainder);
        updates.extend(added);
        (updates, rest)
    }
}

pub(crate) async fn start(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    packet: &UseItem,
) -> bool {
    if packet.sequence < 0 || session.player.survival.is_using() {
        return false;
    }
    let hunger = session.player.survival.vitals.food();
    let Some(meal) =
        Hand::from_id(packet.hand).and_then(|hand| Meal::begin(&session.player, hunger, hand))
    else {
        return false;
    };
    debug!(player = %session.player.name, objet = meal.held.item, "repas commencé");
    session.player.survival.using_item = meal.hand.flags();
    session.player.survival.meal = Some(meal);
    survival::publish_data(stream, framing, session).await
}

pub(crate) async fn stop(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    session.player.survival.let_go();
    survival::publish_data(stream, framing, session).await
}

pub(crate) async fn change_slot(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let survival = &session.player.survival;
    let meal = survival.meal.as_ref().map(|meal| meal.hand);
    let raised = survival.raised.map(|raised| raised.hand);
    meal.or(raised) == Some(Hand::Main) && stop(stream, framing, session).await
}

pub(crate) async fn advance(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
) -> bool {
    let Some(mut meal) = session.player.survival.meal.take() else {
        return false;
    };
    if !meal.is_held(&session.player) || session.player.mode == GameMode::Spectator {
        return stop(stream, framing, session).await;
    }
    if meal.is_chewing() {
        chew(session, &meal);
    }
    meal.left -= 1;
    if meal.left > 0 {
        session.player.survival.meal = Some(meal);
        return false;
    }
    chew(session, &meal);
    finish(stream, framing, session, &meal).await
}

fn chew(session: &mut Session<'_>, meal: &Meal) {
    let noise = meal.chewing(&mut session.rng);
    survival::play_sound_to_others(session, noise);
}

async fn finish(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    meal: &Meal,
) -> bool {
    let done = entity_event_payload(session.entity_id, ENTITY_EVENT_USE_ITEM_COMPLETE);
    let id = packet_ids::clientbound::ENTITY_EVENT;
    if send(stream, framing, id, &done).await {
        return true;
    }
    for noise in meal.swallowing(&mut session.rng) {
        if play_sound_to_all(stream, framing, session, noise).await {
            return true;
        }
    }
    let food = meal.food;
    session
        .player
        .survival
        .vitals
        .eat(food.nutrition, food.saturation);
    let (updates, rest) = meal.consume(&mut session.player);
    if rest != ItemStack::Empty {
        let player = &session.player;
        session
            .registry
            .items
            .throw(player.bucket_eye(), player.yaw, player.pitch, rest);
    }
    if survival::send_gauges(stream, framing, session).await || stop(stream, framing, session).await
    {
        return true;
    }
    for update in updates {
        let state_id = session.player.next_container_state_id();
        let payload = container_set_slot_payload(0, state_id, update.menu_slot, update.stack);
        if send(stream, framing, play_cb::CONTAINER_SET_SLOT, &payload).await {
            return true;
        }
    }
    sync_equipment(session);
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use verdigris_protocol::item_id_of_name;

    const HUNGRY: i32 = 10;
    const FULL: i32 = 20;

    fn id(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn pile(name: &str, count: i32) -> ItemStack {
        ItemStack::new(id(name), count)
    }

    fn eater(mode: GameMode, piles: &[(i16, &str, i32)]) -> PlayerState {
        let mut player = PlayerState::with_mode("Alice", mode);
        for &(case, name, count) in piles {
            player.set_window_slot(case, pile(name, count));
        }
        player
    }

    fn begin(player: &PlayerState, hunger: i32, hand: i32) -> Option<Meal> {
        Meal::begin(player, hunger, Hand::from_id(hand)?)
    }

    #[test]
    fn faim_et_mode_decident_du_repas() {
        let bread = [(36, "bread", 1)];
        let may = |mode, piles: &[(i16, &str, i32)], hunger| {
            begin(&eater(mode, piles), hunger, 0).is_some()
        };
        assert!(may(GameMode::Survival, &bread, 19));
        assert!(!may(GameMode::Survival, &bread, FULL));
        assert!(may(GameMode::Adventure, &bread, 19));
        assert!(!may(GameMode::Spectator, &bread, 19));
        assert!(may(GameMode::Creative, &bread, FULL));
        assert!(may(GameMode::Survival, &[(36, "golden_apple", 1)], FULL));
        for name in ["cod_bucket", "stone", "milk_bucket"] {
            assert!(!may(GameMode::Survival, &[(36, name, 1)], HUNGRY), "{name}");
        }
        assert!(!may(GameMode::Survival, &[], HUNGRY));
    }

    #[test]
    fn chaque_main_a_sa_pile() {
        let player = eater(
            GameMode::Survival,
            &[(36, "bread", 1), (45, "golden_apple", 2)],
        );
        assert!(begin(&player, FULL, 0).is_none());
        let meal = begin(&player, FULL, 1).unwrap();
        assert_eq!(meal.held.item, id("golden_apple"));
        assert_eq!((Hand::Main.flags(), meal.hand.flags()), (0x01, 0x03));
        assert!(begin(&player, HUNGRY, 2).is_none());
        assert!(begin(&player, HUNGRY, -1).is_none());
    }

    #[test]
    fn bruits_aux_ticks_mesures() {
        let chewed = |name| {
            let player = eater(GameMode::Survival, &[(36, name, 1)]);
            let mut meal = begin(&player, HUNGRY, 0).unwrap();
            let mut heard = Vec::new();
            while meal.left > 0 {
                if meal.is_chewing() {
                    heard.push(meal.left);
                }
                meal.left -= 1;
            }
            heard
        };
        assert_eq!(chewed("bread"), [24, 20, 16, 12, 8, 4]);
        assert_eq!(chewed("dried_kelp"), [12, 8, 4]);
        assert_eq!(chewed("honey_bottle"), [28, 24, 20, 16, 12, 8, 4]);
    }

    #[test]
    fn bruits_dans_les_bornes_vanilla() {
        let mut rng = 7;
        for (name, sound, low, high) in [
            ("bread", "minecraft:entity.generic.eat", 0.8, 1.2),
            (
                "honey_bottle",
                "minecraft:item.honey_bottle.drink",
                0.9,
                1.0,
            ),
        ] {
            let player = eater(GameMode::Survival, &[(36, name, 1)]);
            let meal = begin(&player, HUNGRY, 0).unwrap();
            for _ in 0..200 {
                let noise = meal.chewing(&mut rng);
                assert_eq!(noise.event, sound);
                assert!(noise.volume == 0.5 || noise.volume == 1.0);
                assert!((low..=high).contains(&noise.pitch), "{}", noise.pitch);
                let [gulp, burp] = meal.swallowing(&mut rng);
                assert_eq!((gulp.event, gulp.source, gulp.volume), (sound, 6, 1.0));
                assert!((0.6..=1.4).contains(&gulp.pitch));
                assert_eq!((burp.event, burp.source, burp.volume), (BURP, 7, 0.5));
                assert!((0.9..=1.0).contains(&burp.pitch));
            }
        }
    }

    fn eat(player: &mut PlayerState, hand: i32) -> (Vec<(i16, ItemStack)>, ItemStack) {
        let meal = begin(player, HUNGRY, hand).unwrap();
        let (updates, rest) = meal.consume(player);
        let shown = updates
            .into_iter()
            .map(|update| {
                assert_eq!(player.window_slot(update.menu_slot), update.stack);
                (update.menu_slot, update.stack)
            })
            .collect();
        (shown, rest)
    }

    #[test]
    fn pile_entamee_et_reste_rendu() {
        let mut player = eater(
            GameMode::Survival,
            &[(36, "bread", 2), (45, "honey_bottle", 2)],
        );
        let (updates, rest) = eat(&mut player, 0);
        assert_eq!(updates, [(36, pile("bread", 1))]);
        assert_eq!(rest, ItemStack::Empty);
        let (updates, _) = eat(&mut player, 0);
        assert_eq!(updates, [(36, ItemStack::Empty)]);
        let (updates, rest) = eat(&mut player, 1);
        assert_eq!(
            updates,
            [(45, pile("honey_bottle", 1)), (36, pile("glass_bottle", 1))]
        );
        assert_eq!(rest, ItemStack::Empty);
        let mut player = eater(GameMode::Survival, &[(36, "mushroom_stew", 1)]);
        let (updates, _) = eat(&mut player, 0);
        assert_eq!(updates, [(36, pile("bowl", 1))]);
    }

    #[test]
    fn reste_sans_place_a_jeter_et_createur_intact() {
        let mut piles: Vec<(i16, &str, i32)> = (9..45).map(|case| (case, "stone", 64)).collect();
        piles[27] = (36, "honey_bottle", 3);
        let mut player = eater(GameMode::Survival, &piles);
        let (updates, rest) = eat(&mut player, 0);
        assert_eq!(updates, [(36, pile("honey_bottle", 2))]);
        assert_eq!(rest, pile("glass_bottle", 1));
        player.mode = GameMode::Creative;
        assert_eq!(eat(&mut player, 0), (Vec::new(), ItemStack::Empty));
        assert_eq!(player.window_slot(36), pile("honey_bottle", 2));
    }
}
