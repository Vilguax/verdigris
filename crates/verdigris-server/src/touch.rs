use std::sync::Arc;

use tracing::debug;

use verdigris_protocol::combat_tables::CombatTraits;
use verdigris_protocol::survival::{
    SoundAt, entity_event_payload, packet_ids, sound_entity_payload, sound_payload,
};
use verdigris_protocol::{
    GameMode, Interact, ItemStack, SOUND_EVENT_REGISTRY, item_id_of_name, static_registry_id,
};

use crate::creatures::{Answer, Place, Price};
use crate::dice::{Dice, Luck};
use crate::eating::{Hand, OFFHAND_CASE};
use crate::item_slot::{slot_of, stack_of};
use crate::melee::Reach;
use crate::player::{ItemSlot, PlayerState};
use crate::survival::{self, SOUND_RANGE, send, send_and_show};
use crate::target::Target;
use crate::teleport::next_rand;
use crate::transport::ClientStream as TcpStream;
use crate::wear::{Worn, wear};
use crate::{Framing, Session, crouch, frame_arc, play_cb, push_frame, swing};

const MILK: &str = "minecraft:milk_bucket";
const FIRST_WORN: i16 = 5;
const WEAR: i32 = 1;

pub(crate) async fn interact(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    packet: Interact,
) -> bool {
    let vitals = &session.player.survival.vitals;
    if session.player.mode == GameMode::Spectator || vitals.is_loading() || vitals.is_dead() {
        return false;
    }
    let registry = Arc::clone(&session.registry);
    let id = packet.entity_id;
    let known = registry
        .target(id)
        .map(|target| Target::bounds(&target))
        .or_else(|| registry.items.bounds_of(id))
        .or_else(|| registry.creatures.bounds_of(id));
    let Some(bounds) = known else {
        debug!(entity = id, "clic sur une cible inconnue ignoré");
        return false;
    };
    crouch(session, packet.sneaking);
    let reach = Reach::of(&session.player, &CombatTraits::default());
    if !reach.covers(survival::stance(session).eye(), &bounds) {
        debug!(entity = id, "clic hors de portée ignoré");
        return false;
    }
    let hand = Hand::from_id(packet.hand).unwrap_or(Hand::Main);
    let Some(held) = hand.held(&session.player) else {
        return false;
    };
    let Some(answer) = registry
        .creatures
        .touch(&registry, session.world, id, held.item)
    else {
        return false;
    };
    debug!(entity = id, objet = held.item, ?answer, "geste accepté");
    if resound(stream, framing, session, id, &answer).await
        || settle(stream, framing, session, hand, held, answer.price).await
    {
        return true;
    }
    match swing(session, hand).filter(|_| answer.swings_back) {
        Some(shown) => send(stream, framing, play_cb::SWING_ANIMATION, &shown).await,
        None => false,
    }
}

async fn resound(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    id: i32,
    answer: &Answer,
) -> bool {
    let Some(echo) = answer.echo else {
        return false;
    };
    let Some(event_id) = static_registry_id(SOUND_EVENT_REGISTRY, echo.name) else {
        return false;
    };
    let seed = next_rand(&mut session.rng) as i64;
    let (packet, payload, from) = match echo.place {
        Place::Touched => (
            packet_ids::clientbound::SOUND_ENTITY,
            sound_entity_payload(event_id, echo.source, id, [1.0, echo.pitch], seed),
            answer.at,
        ),
        Place::Toucher | Place::Spot(_) => {
            let pos = match echo.place {
                Place::Spot(pos) => pos,
                Place::Toucher | Place::Touched => session.player.pos.into(),
            };
            let sound = SoundAt {
                event_id,
                source: echo.source,
                pos,
                volume: 1.0,
                pitch: echo.pitch,
                seed,
            };
            let packet = packet_ids::clientbound::SOUND;
            (packet, sound_payload(&sound), pos)
        }
    };
    let near = session
        .registry
        .players_within(from.into(), SOUND_RANGE, session.uuid);
    if let Some(frame) = frame_arc(packet, &payload) {
        push_frame(&near, &frame);
    }
    echo.for_toucher && send(stream, framing, packet, &payload).await
}

async fn settle(
    stream: &mut TcpStream,
    framing: &Framing,
    session: &mut Session<'_>,
    hand: Hand,
    held: ItemSlot,
    price: Price,
) -> bool {
    let player = &mut session.player;
    let mut dice = Luck(&mut session.rng);
    let (worn, left) = player.pay(hand, held, price, &mut dice);
    if left != ItemStack::Empty {
        let (eye, yaw, pitch) = (player.bucket_eye(), player.yaw, player.pitch);
        session.registry.items.throw(eye, yaw, pitch, left);
    }
    if worn != Worn::Broken {
        return false;
    }
    let snap = entity_event_payload(session.entity_id, hand.worn().break_event());
    let id = packet_ids::clientbound::ENTITY_EVENT;
    send_and_show(stream, framing, session, id, &snap).await
}

impl PlayerState {
    pub(crate) fn pay(
        &mut self,
        hand: Hand,
        held: ItemSlot,
        price: Price,
        dice: &mut dyn Dice,
    ) -> (Worn, ItemStack) {
        self.fighter.strength = 0;
        let mut place = Some(held);
        let mut worn = Worn::Untouched;
        match price {
            Price::Milked => return (worn, self.milk(hand, place)),
            Price::One | Price::Wear if self.mode == GameMode::Creative => {
                return (worn, ItemStack::Empty);
            }
            Price::One => place = one_less(place),
            Price::Wear => worn = wear(&mut place, WEAR, dice),
        }
        self.put_in(hand, place);
        (worn, ItemStack::Empty)
    }

    fn put_in(&mut self, hand: Hand, stack: Option<ItemSlot>) {
        let case = hand.case(self);
        self.set_window_slot(case, stack_of(stack));
        self.fighter.scuff(case);
    }

    fn milk(&mut self, hand: Hand, held: Option<ItemSlot>) -> ItemStack {
        let Some(milk) = item_id_of_name(MILK) else {
            return ItemStack::Empty;
        };
        if self.mode == GameMode::Creative {
            let owns = |case| slot_of(self.window_slot(case)).is_some_and(|slot| slot.item == milk);
            if (FIRST_WORN..=OFFHAND_CASE).any(owns) {
                return ItemStack::Empty;
            }
        } else {
            let kept = one_less(held);
            let last = kept.is_none();
            self.put_in(hand, kept.or_else(|| Some(ItemSlot::new(milk, 1))));
            if last {
                return ItemStack::Empty;
            }
        }
        let (left, updates) = self.pick_up(ItemStack::new(milk, 1));
        for update in updates {
            self.fighter.scuff(update.menu_slot);
        }
        left
    }
}

fn one_less(stack: Option<ItemSlot>) -> Option<ItemSlot> {
    let stack = stack?;
    (stack.count > 1).then(|| stack.with_count(stack.count - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dice::tests::Script;

    const LAST_POINT: i32 = 237;

    fn item(name: &str) -> i32 {
        item_id_of_name(&format!("minecraft:{name}")).unwrap()
    }

    fn pile(name: &str, count: i32) -> ItemStack {
        ItemStack::new(item(name), count)
    }

    fn holder(mode: GameMode, hand: Hand, held: ItemStack) -> PlayerState {
        let mut player = PlayerState::with_mode("Alice", mode);
        player.set_window_slot(hand.case(&player), held);
        player
    }

    fn pay(player: &mut PlayerState, hand: Hand, price: Price) -> (Worn, ItemStack) {
        let held = hand.held(player).unwrap();
        player.pay(hand, held, price, &mut Script::default())
    }

    #[test]
    fn le_lait_va_dans_la_main_dans_le_sac_ou_par_terre() {
        let (survival, creative) = (GameMode::Survival, GameMode::Creative);
        let nothing = (Worn::Untouched, ItemStack::Empty);
        let mut player = holder(survival, Hand::Off, pile("bucket", 1));
        assert_eq!(pay(&mut player, Hand::Off, Price::Milked), nothing);
        assert_eq!(player.window_slot(OFFHAND_CASE), pile("milk_bucket", 1));

        let mut full = holder(survival, Hand::Main, pile("bucket", 2));
        for case in (9..45).filter(|case| *case != 36) {
            full.set_window_slot(case, pile("stone", 64));
        }
        let spilled = (Worn::Untouched, pile("milk_bucket", 1));
        assert_eq!(pay(&mut full, Hand::Main, Price::Milked), spilled);
        assert_eq!(full.window_slot(36), pile("bucket", 1));

        for (owned, gained) in [(5, false), (OFFHAND_CASE, false), (44, false), (0, true)] {
            let mut player = holder(creative, Hand::Main, pile("bucket", 1));
            if !gained {
                player.set_window_slot(owned, pile("milk_bucket", 1));
            }
            assert_eq!(pay(&mut player, Hand::Main, Price::Milked), nothing);
            assert_eq!(player.window_slot(36), pile("bucket", 1));
            let milk = (9..45).filter(|case| player.window_slot(*case) == pile("milk_bucket", 1));
            assert_eq!(milk.count(), usize::from(gained || owned == 44), "{owned}");
        }
    }

    #[test]
    fn des_cisailles_au_bout_de_leur_usure_cassent() {
        let shears = ItemSlot::new(item("shears"), 1);
        let worn = ItemSlot {
            components: shears.components.with_damage(LAST_POINT),
            ..shears
        };
        for hand in [Hand::Main, Hand::Off] {
            let mut player = holder(GameMode::Survival, hand, worn.clone().into());
            assert_eq!(pay(&mut player, hand, Price::Wear).0, Worn::Broken);
            assert_eq!(hand.held(&player), None);
            let mut player = holder(GameMode::Creative, hand, worn.clone().into());
            assert_eq!(pay(&mut player, hand, Price::Wear).0, Worn::Untouched);
            assert_eq!(hand.held(&player), Some(worn.clone()));
        }
    }
}
