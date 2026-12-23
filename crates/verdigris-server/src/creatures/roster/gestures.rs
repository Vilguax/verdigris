use verdigris_protocol::survival::{SOUND_SOURCE_NEUTRAL, SOUND_SOURCE_PLAYERS};
use verdigris_protocol::{ItemStack, World, item_id_of_name};

use super::super::arrival::{Moment, offspring};
use super::super::care::Meal;
use super::super::coat::{wool_item, wool_of_dye};
use super::super::creature::{Creature, Note};
use super::super::drives::Lure;
use super::super::gear::{Piece, SADDLE, SADDLE_PLACE};
use super::super::habits::Boon;
use super::super::peril::Peril;
use super::super::random::Dice;
use super::super::species::ZOMBIE;
use super::egg::species_of_egg;
use super::{Creatures, Store, hand_over};
use crate::player::ItemSlot;
use crate::registry::PlayerRegistry;
use crate::sequences::Sequences;

const DANDELION: &str = "minecraft:golden_dandelion";
const BUCKET: &str = "minecraft:bucket";
const SHEARS: &str = "minecraft:shears";
const IGNITERS: Lure = Lure::Tag("minecraft:creeper_igniters");
const FIRE_CHARGE: &str = "minecraft:fire_charge";
const SPARK_PITCH: f32 = 0.8;
const SPARK_SPREAD: f32 = 0.4;
const FLEECES: &str = "minecraft:shearing/sheep";
const MOST_EXTRA_WOOL: i32 = 3;
const WOOL_LIFT: f64 = 1.0;
const WOOL_PUSH: f32 = 0.1;
const WOOL_RISE: f32 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Price {
    One,
    Wear,
    Milked,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Place {
    Toucher,
    Touched,
    Spot([f64; 3]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Echo {
    pub(crate) name: &'static str,
    pub(crate) source: i32,
    pub(crate) place: Place,
    pub(crate) for_toucher: bool,
    pub(crate) pitch: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Answer {
    pub(crate) price: Price,
    pub(crate) echo: Option<Echo>,
    pub(crate) swings_back: bool,
    pub(crate) at: [f64; 3],
}

impl Echo {
    fn of(name: &'static str, place: Place) -> Self {
        Echo {
            name,
            source: SOUND_SOURCE_PLAYERS,
            place,
            for_toucher: true,
            pitch: 1.0,
        }
    }

    fn for_others(self) -> Self {
        Echo {
            for_toucher: false,
            ..self
        }
    }
}

impl Creature {
    fn answer(&self, price: Price, swings_back: bool, echo: Option<Echo>) -> Answer {
        Answer {
            price,
            echo,
            swings_back,
            at: self.pos,
        }
    }

    fn turned_by_dandelion(&mut self) -> Option<Answer> {
        if !self.turn_growth() {
            return None;
        }
        let name = if self.care.locked {
            "minecraft:item.golden_dandelion.use"
        } else {
            "minecraft:item.golden_dandelion.unuse"
        };
        let middle = self.feet().map(|side| f64::from(side) + 0.5);
        let echo = Echo::of(name, Place::Spot(middle));
        Some(self.answer(Price::One, false, Some(echo)))
    }

    fn sheared(&mut self, sequences: &Sequences, notes: &mut Vec<Note>) -> Option<Answer> {
        let coat = &mut self.marks.coat;
        if coat.shorn || self.age < 0 {
            return None;
        }
        coat.shorn = true;
        let [x, y, z] = self.pos;
        let extra = sequences.with(FLEECES, |dice| dice.bounded(MOST_EXTRA_WOOL));
        if let Some(wool) = wool_item(self.marks.coat.wool) {
            for _ in 0..=extra {
                let mut draw = || self.dice.float();
                let push = [
                    (draw() - draw()) * WOOL_PUSH,
                    draw() * WOOL_RISE,
                    (draw() - draw()) * WOOL_PUSH,
                ];
                notes.push(Note::Fling {
                    at: [x, y + WOOL_LIFT, z],
                    push: push.map(f64::from),
                    stack: ItemStack::new(wool, 1),
                });
            }
        }
        let echo = Echo::of("minecraft:entity.sheep.shear", Place::Touched);
        Some(self.answer(Price::Wear, true, Some(echo)))
    }

    fn dyed(&mut self, wool: u8) -> Option<Answer> {
        let coat = &mut self.marks.coat;
        if coat.shorn || coat.wool == wool {
            return None;
        }
        coat.wool = wool;
        let echo = Echo::of("minecraft:item.dye.use", Place::Touched).for_others();
        Some(self.answer(Price::One, false, Some(echo)))
    }

    fn saddled(&mut self, saddle: i32) -> Option<Answer> {
        if self.is_young() || self.is_saddled() {
            return None;
        }
        self.wear(SADDLE_PLACE, Some(Piece::given(ItemSlot::new(saddle, 1))));
        let echo = Echo {
            source: SOUND_SOURCE_NEUTRAL,
            ..Echo::of("minecraft:entity.pig.saddle", Place::Spot(self.pos))
        };
        Some(self.answer(Price::One, false, Some(echo)))
    }

    fn sparked(&mut self, held: i32) -> Answer {
        self.fuse.lit = true;
        let (name, price) = if item_id_of_name(FIRE_CHARGE) == Some(held) {
            ("minecraft:item.firecharge.use", Price::One)
        } else {
            ("minecraft:item.flintandsteel.use", Price::Wear)
        };
        let echo = Echo {
            source: self.species.nature.source(),
            pitch: self.dice.float() * SPARK_SPREAD + SPARK_PITCH,
            ..Echo::of(name, Place::Spot(self.pos)).for_others()
        };
        self.answer(price, false, Some(echo))
    }

    fn favoured(
        &mut self,
        held: i32,
        sequences: &Sequences,
        notes: &mut Vec<Note>,
    ) -> Option<Answer> {
        let is = |name: &str| item_id_of_name(name) == Some(held);
        match self.species.habits.boon {
            Boon::Milk if is(BUCKET) && !self.is_young() => {
                let echo = Echo::of("minecraft:entity.cow.milk", Place::Toucher).for_others();
                Some(self.answer(Price::Milked, false, Some(echo)))
            }
            Boon::Fleece if is(SHEARS) => self.sheared(sequences, notes),
            Boon::Fleece => self.dyed(wool_of_dye(held)?),
            Boon::Ride if is(SADDLE) => self.saddled(held),
            Boon::Spark if IGNITERS.tempts(held) => Some(self.sparked(held)),
            Boon::Nothing | Boon::Milk | Boon::Ride | Boon::Spark => None,
        }
    }
}

impl Store {
    fn receive(
        &mut self,
        creature: &mut Creature,
        held: i32,
        sequences: &Sequences,
        peril: impl Fn([i32; 3]) -> Peril,
    ) -> Option<Answer> {
        if !creature.is_alive() {
            return None;
        }
        if let Some(species) = species_of_egg(held) {
            if species.name != creature.species.name || !species.has_young() {
                return None;
            }
            let peril = peril(creature.feet());
            if species.is_barred(peril.difficulty) {
                return None;
            }
            let coat = creature.marks.coat;
            let mut newborn = offspring(creature, coat, &mut self.dice, &mut self.rng);
            if *species == ZOMBIE {
                newborn.may_loot(&peril, creature.dice.float());
            }
            self.herd.add(newborn);
            return Some(creature.answer(Price::One, true, None));
        }
        if item_id_of_name(DANDELION) == Some(held) {
            return creature.turned_by_dandelion();
        }
        let food = creature.species.habits.food;
        if food.is_some_and(|food| food.tempts(held)) {
            let meal = creature.feed(&mut self.notes)?;
            return Some(creature.answer(Price::One, meal == Meal::Courting, None));
        }
        creature.favoured(held, sequences, &mut self.notes)
    }

    fn touch(
        &mut self,
        id: i32,
        held: i32,
        sequences: &Sequences,
        peril: impl Fn([i32; 3]) -> Peril,
    ) -> Option<Answer> {
        let slot = self.slot_of(id)?;
        let mut creature = self.herd.take(slot)?;
        let answer = self.receive(&mut creature, held, sequences, peril);
        let pos = creature.pos;
        self.herd.put_back(slot, creature);
        self.welcome();
        self.tell(slot, pos);
        answer
    }
}

impl Creatures {
    pub(crate) fn touch(
        &self,
        registry: &PlayerRegistry,
        world: &World,
        id: i32,
        held: i32,
    ) -> Option<Answer> {
        let moment = Moment::now(registry);
        let mut store = self.lock();
        let peril = |feet| moment.peril(world, feet);
        let answer = store.touch(id, held, &registry.sequences, peril);
        let gifts = std::mem::take(&mut store.gifts);
        drop(store);
        for gift in gifts {
            hand_over(registry, gift);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use verdigris_protocol::combat::{
        PARTICLE_GROWTH, PARTICLE_GROWTH_HALTED, PARTICLE_GROWTH_RESUMED,
    };
    use verdigris_protocol::survival::SOUND_SOURCE_HOSTILE;
    use verdigris_protocol::{GameMode, item_name_of_id};

    use super::super::super::coat::Attire;
    use super::super::super::random::Random;
    use super::super::super::scene::{Passerby, Scene};
    use super::super::super::species::species_of_name;
    use super::super::super::stage::{Stage, numbers, read};
    use super::super::super::step::{Fate, tick};
    use super::super::super::zombie::tests::{RISINGS, assert_told, rows};
    use super::super::EYESHOT;
    use super::*;
    use crate::dice::tests::Script;
    use crate::difficulty::Difficulty;
    use crate::eating::Hand;
    use crate::item_entity::ItemEntities;
    use crate::item_slot::slot_of;
    use crate::loot_creature::DYES;
    use crate::player::{ItemSlot, PlayerState};
    use crate::presence::distance_squared;
    use crate::presence::scene::scene;
    use crate::sequences::sequence;
    use crate::surroundings::Posture;

    const GESTURES: &str = include_str!("../../../../../tests-data/creature-gestures.json");
    const LIVES: &str = include_str!("../../../../../tests-data/creature-care.json");
    const SHEARINGS: &str = include_str!("../../../../../tests-data/creature-shearings.json");
    const GESTURE_SEED: i64 = 1;
    const CHARGED: i32 = 50;

    fn records<'a>(data: &'a Value, key: &str) -> &'a Vec<Value> {
        data[key].as_array().unwrap()
    }

    fn whole(value: &Value) -> i32 {
        value.as_i64().unwrap() as i32
    }

    fn rank_of(color: &Value) -> u8 {
        DYES.iter().position(|dye| color == dye).unwrap() as u8
    }

    fn drawn(seed: i64, draws: &Value) -> Random {
        let mut dice = Random::seeded(seed);
        for draw in draws.as_str().unwrap().split_terminator(' ') {
            assert_eq!(dice.float(), draw.parse::<f32>().unwrap());
        }
        dice
    }

    fn described(slot: Option<ItemSlot>) -> String {
        let Some(slot) = slot else {
            return "0 minecraft:air".to_owned();
        };
        let name = item_name_of_id(slot.item).unwrap();
        match slot.components.damage() {
            0 => format!("{} {name}", slot.count),
            damage => format!("{} {name} use={damage}", slot.count),
        }
    }

    fn wool_left(store: &mut Store) -> Vec<String> {
        let gifts = std::mem::take(&mut store.gifts);
        let left = gifts.into_iter().filter_map(|gift| match gift {
            Note::Fling { at, stack, .. } => {
                assert_eq!(at, [0.5, 65.0, 0.5]);
                Some(described(slot_of(stack)))
            }
            _ => None,
        });
        left.collect()
    }

    fn housed(name: &str) -> (Creatures, i32) {
        let creatures = Creatures::new();
        let name = format!("minecraft:{name}");
        let id = creatures.spawn(&name, [0.5, 64.0, 0.5]).unwrap();
        (creatures, id)
    }

    fn calm(_feet: [i32; 3]) -> Peril {
        Peril::under(Difficulty::Normal, 0, 0, 0.0)
    }

    fn touched(gesture: &Value) -> bool {
        let (creatures, id) = housed(gesture["kind"].as_str().unwrap());
        let store = &mut *creatures.lock();
        let before = &gesture["before"];
        let creature = store.herd.get_mut(0).unwrap();
        creature.dice = Random::seeded(GESTURE_SEED);
        creature.age = whole(&before[0]);
        creature.love = whole(&before[2]);
        creature.marks.coat.wool = rank_of(&before[3]);
        creature.marks.coat.shorn = before[4] == true;
        if before[5] == true {
            let saddle = ItemSlot::new(item_id_of_name(SADDLE).unwrap(), 1);
            creature.wear(SADDLE_PLACE, Some(Piece::given(saddle)));
        }
        let mode = if gesture["creative"] == true {
            GameMode::Creative
        } else {
            GameMode::Survival
        };
        let mut player = PlayerState::with_mode("Alice", mode);
        let held = gesture["held"].as_str().map(|name| {
            let item = item_id_of_name(&format!("minecraft:{name}")).unwrap();
            ItemSlot::new(item, whole(&gesture["count"]))
        });
        player.inventory.slots[0] = held.clone();
        player.fighter.strength = CHARGED;
        let sequences = Sequences::default();
        let extra = records(gesture, "dropped").len().saturating_sub(1) as i32;
        sequences.with(FLEECES, |dice| {
            *dice = (0..)
                .map(|seed| sequence(FLEECES, seed))
                .find(|start| start.clone().bounded(MOST_EXTRA_WOOL) == extra)
                .unwrap();
        });
        let answer = held.and_then(|held| {
            let answer = store.touch(id, held.item, &sequences, calm)?;
            let left = player.pay(Hand::Main, held, answer.price, &mut Script::default());
            assert_eq!(left.1, ItemStack::Empty);
            Some(answer)
        });
        let ridden = gesture["ridden"] == true;
        let expected = match gesture["answer"].as_str().unwrap() {
            _ if ridden => None,
            "Pass" | "Success NONE" => None,
            "Success PREDICTED" => Some(false),
            "Success SERVER_ONLY" => Some(true),
            other => panic!("{other}"),
        };
        assert_eq!(
            answer.map(|answer| answer.swings_back),
            expected,
            "{gesture}"
        );
        let charge = if answer.is_some() { 0 } else { CHARGED };
        assert_eq!(player.fighter.strength, charge, "{gesture}");
        let mut slots = player.inventory.slots.iter().cloned();
        let hand = described(slots.next().unwrap());
        assert_eq!(gesture["hand"], hand.as_str(), "{gesture}");
        let bag: Vec<String> = (1..)
            .zip(slots)
            .filter(|(_, slot)| slot.is_some())
            .map(|(rank, slot)| format!("{rank}:{}", described(slot)))
            .collect();
        assert_eq!(gesture["bag"], bag.join(" ").as_str(), "{gesture}");
        let creature = store.herd.get(0).unwrap();
        let coat = creature.marks.coat;
        let after = serde_json::json!([
            creature.age,
            creature.care.debt,
            creature.love,
            DYES[usize::from(coat.wool)],
            coat.shorn,
            creature.is_saddled(),
        ]);
        assert_eq!(gesture["after"], after, "{gesture}");
        assert_eq!(creature.fuse.lit, gesture["lit"] == true, "{gesture}");
        let dice = drawn(GESTURE_SEED, &gesture["draws"]);
        assert_eq!(creature.dice.state(), dice.state(), "{gesture}");
        assert_eq!(gesture["dropped"], serde_json::json!(wool_left(store)));
        ridden
    }

    #[test]
    fn chaque_geste_releve_a_le_meme_effet_que_dans_le_jeu() {
        let data: Value = serde_json::from_str(GESTURES).unwrap();
        let gestures = records(&data, "gestures");
        let ridden = gestures.iter().filter(|gesture| touched(gesture)).count();
        assert_eq!((gestures.len(), ridden), (102, 12));
    }

    fn particle_of(name: &str) -> i32 {
        match name {
            "happy_villager" => PARTICLE_GROWTH,
            "pause_mob_growth" => PARTICLE_GROWTH_HALTED,
            "reset_mob_growth" => PARTICLE_GROWTH_RESUMED,
            other => panic!("{other}"),
        }
    }

    fn relive(life: &Value) -> usize {
        let creatures = Creatures::new();
        let store = &mut *creatures.lock();
        let species = species_of_name(&format!("minecraft:{}", life["kind"].as_str().unwrap()));
        let mut dice = Random::seeded(0);
        let mut creature = Creature::new(species.unwrap(), [0.5, 64.0, 0.5], 0.0, dice.clone());
        creature.id = whole(&life["id"]);
        creature.on_ground = true;
        creature.age = whole(&life["age"]);
        creature.care.debt = whole(&life["forced"]);
        creature.dice = Random::seeded(life["seed"].as_i64().unwrap());
        let terrain = Stage::new("stone", &serde_json::json!({}));
        let player = Passerby {
            id: 0,
            who: 0,
            pos: [12.5, 64.0, 0.5],
            posture: Posture::Standing,
            hands: [0; 2],
            alive: true,
            solid: true,
            hunted: true,
            discreet: false,
            drift: [0.0; 3],
        };
        let sequences = Sequences::default();
        let mut wanted = vec![String::new(); 10];
        let rows = records(life, "ticks");
        for (now, row) in (0..).zip(rows) {
            let label = format!("{} {} tick {now}", life["kind"], life["acts"]);
            let [state, gestures, bursts] = row
                .as_str()
                .unwrap()
                .split('|')
                .collect::<Vec<&str>>()
                .try_into()
                .unwrap();
            for (known, word) in wanted.iter_mut().zip(state.split(' ')) {
                if word != "." {
                    *known = word.to_owned();
                }
            }
            let mut done = Vec::new();
            for act in records(life, "acts") {
                let (at, act) = act.as_str().unwrap().split_once(' ').unwrap();
                if read::<i64>(at) != now {
                    continue;
                }
                match act {
                    "loin" => creature.pos = [-24.5, 64.0, 0.5],
                    "oisif" => creature.idle = 590,
                    "meurt" => creature.health = 0.0,
                    "broute" => creature.graze(&terrain),
                    item => {
                        let held = item_id_of_name(&format!("minecraft:{item}")).unwrap();
                        let answer = store.receive(&mut creature, held, &sequences, calm);
                        done.push(if answer.is_some() { "oui 2" } else { "non 3" });
                    }
                }
            }
            assert_eq!(done.join(","), gestures, "{label}");
            store.notes.clear();
            let mut scene = Scene {
                terrain: &terrain,
                dice: &mut dice,
                players: std::slice::from_ref(&player),
                herd: &mut store.herd,
                notes: &mut store.notes,
                strife: &mut store.strife,
                scratch: &mut store.scratch,
                seeds: &mut store.rng,
                sequences: &sequences,
                difficulty: Difficulty::Normal,
                now: 100_000 + now,
                moment: &Moment::calm(Difficulty::Normal, 0),
                litter: &ItemEntities::new(),
            };
            assert_eq!(tick(&mut creature, &mut scene), Fate::Stays, "{label}");
            let care = creature.care;
            let mut found = vec![format!("{:x}", creature.dice.state())];
            found.extend([creature.age, care.debt].map(|count| count.to_string()));
            found.extend([care.locked, care.kept].map(|flag| i32::from(flag).to_string()));
            found.extend([creature.love, creature.idle].map(|count| count.to_string()));
            assert_eq!(found, wanted[..7], "{label}");
            let pos = numbers::<f64, 3>(&wanted[7..].join(" "));
            assert_eq!(creature.pos, pos, "{label}");
            let near = |at: [f64; 3]| distance_squared(at, player.pos) < EYESHOT * EYESHOT;
            let sparks: Vec<Note> = store
                .notes
                .extract_if(
                    ..,
                    |note| matches!(note, Note::Spark { at, .. } if near(*at)),
                )
                .collect();
            let bursts: Vec<Note> = bursts
                .split_terminator(',')
                .map(|burst| {
                    let (name, at) = burst.split_once(' ').unwrap();
                    Note::Spark {
                        particle: particle_of(name),
                        at: numbers(at),
                    }
                })
                .collect();
            assert_eq!(sparks, bursts, "{label}");
        }
        rows.len()
    }

    #[test]
    fn chaque_vie_apres_un_geste_se_deroule_comme_dans_le_jeu() {
        let data: Value = serde_json::from_str(LIVES).unwrap();
        let lives = records(&data, "lives");
        let ticks: usize = lives.iter().map(relive).sum();
        assert_eq!((lives.len(), ticks), (65, 3764));
    }

    #[test]
    fn l_oeuf_de_l_espece_donne_un_petit_au_pelage_du_parent() {
        for (name, age) in [("cow", 0), ("sheep", -5), ("pig", 6000)] {
            let (creatures, id) = housed(name);
            let store = &mut *creatures.lock();
            let parent = store.herd.get_mut(0).unwrap();
            parent.age = age;
            parent.dice = Random::seeded(GESTURE_SEED);
            parent.yaw = 90.0;
            match parent.species.attire {
                Attire::Woolly => parent.marks.coat.wool = 11,
                Attire::Skinned { .. } => parent.marks.coat.skin = 2,
                Attire::Bare => {}
            }
            let egg = |name: &str| item_id_of_name(&format!("minecraft:{name}_spawn_egg"));
            let sequences = Sequences::default();
            for other in ["chicken", "zombie"] {
                let other = egg(other).unwrap();
                assert!(store.touch(id, other, &sequences, calm).is_none());
            }
            let answer = store
                .touch(id, egg(name).unwrap(), &sequences, calm)
                .unwrap();
            assert_eq!((answer.price, answer.swings_back), (Price::One, true));
            assert_eq!((store.herd.len(), store.links.len()), (2, 2));
            let parent = store.herd.get(0).unwrap();
            let young = store.herd.get(1).unwrap();
            assert_eq!((parent.age, parent.love), (age, 0));
            assert_eq!(
                (young.species.name, young.age),
                (parent.species.name, -24_000)
            );
            assert_eq!((young.pos, young.yaw, young.pitch), (parent.pos, 0.0, 0.0));
            assert_eq!(young.marks.coat.skin, parent.marks.coat.skin);
            assert_eq!(young.marks.coat.wool, parent.marks.coat.wool);
            assert!(!young.marks.left_handed);
        }
    }

    #[test]
    fn allumer_un_creeper_ne_s_entend_que_des_autres() {
        for (item, name) in [
            (
                "minecraft:flint_and_steel",
                "minecraft:item.flintandsteel.use",
            ),
            ("minecraft:fire_charge", "minecraft:item.firecharge.use"),
        ] {
            let (creatures, id) = housed("creeper");
            let store = &mut *creatures.lock();
            let mut dice = store.herd.get(0).unwrap().dice.clone();
            let held = item_id_of_name(item).unwrap();
            for _ in 0..2 {
                let answer = store.touch(id, held, &Sequences::default(), calm);
                let echo = answer.unwrap().echo.unwrap();
                assert_eq!((echo.name, echo.source), (name, SOUND_SOURCE_HOSTILE));
                assert_eq!(echo.pitch, dice.float() * 0.4 + 0.8);
                assert!(!echo.for_toucher, "un creeper allumé accepte encore");
            }
        }
    }

    #[test]
    fn une_espece_sans_petit_refuse_son_oeuf() {
        for name in ["spider", "creeper", "skeleton"] {
            let (creatures, id) = housed(name);
            let store = &mut *creatures.lock();
            let egg = item_id_of_name(&format!("minecraft:{name}_spawn_egg")).unwrap();
            let before = store.dice.state();
            assert_eq!(store.touch(id, egg, &Sequences::default(), calm), None);
            assert_eq!((store.herd.len(), store.dice.state()), (1, before));
        }
    }

    #[test]
    fn l_oeuf_sur_un_zombie_donne_les_80_petits_du_jar() {
        let egg = item_id_of_name("minecraft:zombie_spawn_egg").unwrap();
        let mut looters = 0;
        for click in rows(RISINGS, "clicks") {
            let (registry, world, _channels) = scene(0);
            registry.update_difficulty(|state| {
                state.value = Difficulty::parse(click[1].as_str().unwrap()).unwrap();
                true
            });
            registry.set_overworld_time(click[3].as_i64().unwrap());
            world.chunk(0, 0).lock().unwrap().inhabited = click[4].as_i64().unwrap();
            let pos = [8.5, -60.0, 8.5];
            let id = registry.spawn_creature("minecraft:zombie", pos).unwrap();
            let seed = click[0].as_i64().unwrap();
            {
                let store = &mut *registry.creatures.lock();
                store.dice = Random::seeded(seed);
                let parent = store.herd.get_mut(0).unwrap();
                parent.dice = Random::seeded(seed);
                parent.set_small(click[5] == true);
            }
            let answer = registry.creatures.touch(&registry, &world, id, egg);
            assert_eq!(answer.map(|answer| answer.price), Some(Price::One));
            let store = &mut *registry.creatures.lock();
            let [own, shared] = [9, 10].map(|at| click[at].as_str().unwrap().parse::<i64>());
            assert_eq!(store.dice.long(), shared.unwrap());
            assert_eq!(store.herd.get_mut(0).unwrap().dice.long(), own.unwrap());
            assert_eq!(store.herd.len(), 2);
            let young = store.herd.get(1).unwrap();
            assert_eq!(young.pos, pos);
            assert_told(young, &click[8][0], true);
            looters += usize::from(young.marks.loots);
        }
        assert_eq!(looters, 22);
    }

    #[test]
    fn chaque_tonte_relevee_laisse_la_meme_laine() {
        let data: Value = serde_json::from_str(SHEARINGS).unwrap();
        let shears = item_id_of_name(SHEARS).unwrap();
        let mut count = 0;
        for group in records(&data, "sequences") {
            let sequences = Sequences::default();
            let start = sequence(FLEECES, group["salt"].as_i64().unwrap());
            sequences.with(FLEECES, |dice| *dice = start);
            for shearing in records(group, "shearings") {
                let (creatures, id) = housed("sheep");
                let store = &mut *creatures.lock();
                let seed = shearing[0].as_i64().unwrap();
                let sheep = store.herd.get_mut(0).unwrap();
                sheep.dice = Random::seeded(seed);
                sheep.marks.coat.wool = rank_of(&shearing[1]);
                assert!(store.touch(id, shears, &sequences, calm).is_some());
                let wanted = shearing[2].as_str().unwrap().split(',');
                let wanted: Vec<String> = wanted
                    .map(|wool| format!("1 minecraft:{}", wool.trim_end_matches(" 1")))
                    .collect();
                assert_eq!(wool_left(store), wanted, "{shearing}");
                let sheep = store.herd.get(0).unwrap();
                assert!(sheep.marks.coat.shorn);
                assert_eq!(sheep.dice.state(), drawn(seed, &shearing[3]).state());
                count += 1;
            }
        }
        assert_eq!(count, 200);
    }
}
