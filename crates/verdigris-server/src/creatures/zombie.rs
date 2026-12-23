use std::f32::consts::TAU;
use std::time::{SystemTime, UNIX_EPOCH};

use verdigris_protocol::combat_tables::Operation;

use super::arrival::{Setting, arrive};
use super::creature::Creature;
use super::gear::{HEAD, MAIN_HAND};
use super::outfit::piece;
use super::peril::Peril;
use super::random::Random;
use super::saddle::Steed;
use super::species::CHICKEN;
use crate::attributes::{Attribute, Modifier};
use crate::difficulty::Difficulty;
use crate::teleport::next_rand;

const LOOTING_ODDS: f32 = 0.55;
const SMALL_ODDS: f32 = 0.05;
const MOUNTED_ODDS: f32 = 0.05;
const MOUNT_REACH: [f64; 3] = [5.0, 3.0, 5.0];
const DOOR_ODDS: f32 = 0.1;
const ARMED_ODDS: f32 = 0.01;
const HARD_ARMED_ODDS: f32 = 0.05;
const WEAPONS: i32 = 6;
const PUMPKIN_ODDS: f32 = 0.25;
const LANTERN_ODDS: f32 = 0.1;
const BACKUP: f64 = 0.1_f32 as f64;
const FIRMNESS: f64 = 0.05_f32 as f64;
const FAR_SIGHT: f64 = 1.5;
const LEADER_ODDS: f32 = 0.05;
const SPAWN_BONUS: &str = "minecraft:random_spawn_bonus";
const SIGHT_BONUS: &str = "minecraft:zombie_random_spawn_bonus";
const LEADER_BONUS: &str = "minecraft:leader_zombie_bonus";
const DAY: u64 = 86_400;
const DAYS_BEFORE: u64 = 719_468;
const ERA: u64 = 146_097;
const HALLOWEEN: u64 = 244;

pub(crate) fn is_halloween(now: SystemTime) -> bool {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let day = (since.as_secs() / DAY + DAYS_BEFORE) % ERA;
    let year = (day - day / 1460 + day / 36_524 - day / (ERA - 1)) / 365;
    day - (365 * year + year / 4 - year / 100) == HALLOWEEN
}

impl Creature {
    pub(crate) fn may_loot(&mut self, peril: &Peril, roll: f32) {
        self.marks.loots = roll < LOOTING_ODDS * peril.special();
    }

    fn arm(&mut self, peril: &Peril, dice: &mut Random) {
        let odds = if peril.difficulty == Difficulty::Hard {
            HARD_ARMED_ODDS
        } else {
            ARMED_ODDS
        };
        if dice.float() >= odds {
            return;
        }
        let weapon = match dice.bounded(WEAPONS) {
            0 => "iron_sword",
            1 => "iron_spear",
            _ => "iron_shovel",
        };
        self.wear(MAIN_HAND, piece(weapon));
    }

    pub(crate) fn mask(&mut self, dice: &mut Random) {
        if self.gear.at(HEAD).is_some() || dice.float() >= PUMPKIN_ODDS {
            return;
        }
        let face = if dice.float() < LANTERN_ODDS {
            "jack_o_lantern"
        } else {
            "carved_pumpkin"
        };
        let mut worn = piece(face);
        if let Some(worn) = &mut worn {
            worn.chance = 0.0;
        }
        self.wear(HEAD, worn);
    }

    fn strengthen(&mut self, attribute: Attribute, id: &str, amount: f64, operation: Operation) {
        self.attributes.bestow(Modifier {
            attribute,
            id: id.to_owned(),
            amount,
            operation,
        });
    }

    pub(crate) fn harden(&mut self, peril: &Peril) {
        use Operation::{AddMultipliedTotal, AddValue};
        let special = peril.special();
        let backup = self.dice.double() * BACKUP;
        self.attributes
            .set_base(Attribute::SpawnReinforcements, backup);
        let firmness = self.dice.double() * FIRMNESS;
        self.strengthen(
            Attribute::KnockbackResistance,
            SPAWN_BONUS,
            firmness,
            AddValue,
        );
        let sight = self.dice.double() * FAR_SIGHT * f64::from(special);
        if sight > 1.0 {
            self.strengthen(
                Attribute::FollowRange,
                SIGHT_BONUS,
                sight,
                AddMultipliedTotal,
            );
        }
        if self.dice.float() < special * LEADER_ODDS {
            let backup = self.dice.double() * 0.25 + 0.5;
            let vigour = self.dice.double() * 3.0 + 1.0;
            self.strengthen(
                Attribute::SpawnReinforcements,
                LEADER_BONUS,
                backup,
                AddValue,
            );
            self.strengthen(
                Attribute::MaxHealth,
                LEADER_BONUS,
                vigour,
                AddMultipliedTotal,
            );
            self.health = self.most_health();
            self.fiend.breaks_doors = true;
        }
    }
}

fn mount(rider: &Creature, setting: &Setting, seeds: &mut u64, dice: &mut Random) -> Creature {
    let own = Random::seeded(next_rand(seeds) as i64);
    let mut chicken = Creature::new(&CHICKEN, rider.pos, rider.yaw, own);
    arrive(&mut chicken, setting.climate, true, dice);
    (chicken.head, chicken.trunk) = (chicken.dice.float() * TAU, 0.0);
    chicken
}

pub(crate) fn rise(
    zombie: &mut Creature,
    setting: &Setting,
    small: &mut Option<bool>,
    seeds: &mut u64,
    dice: &mut Random,
) -> Option<Steed> {
    let peril = &setting.peril;
    let special = peril.special();
    zombie.may_loot(peril, dice.float());
    let mut steed = None;
    if *small.get_or_insert_with(|| dice.float() < SMALL_ODDS) {
        zombie.set_small(true);
        if dice.float() < MOUNTED_ODDS {
            steed = Some(Steed::Near(CHICKEN.name, MOUNT_REACH));
        } else if dice.float() < MOUNTED_ODDS {
            steed = Some(Steed::Born(Box::new(mount(zombie, setting, seeds, dice))));
        }
    }
    zombie.fiend.breaks_doors = dice.float() < special * DOOR_ODDS;
    zombie.put_on_armor(peril, dice);
    zombie.arm(peril, dice);
    zombie.enchant_outfit(peril, dice);
    if setting.festive {
        zombie.mask(dice);
    }
    zombie.harden(peril);
    steed
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use serde_json::Value;
    use verdigris_protocol::{component_type_id, item_name_of_id, network_data, read_var_int};

    use super::super::arrival::tests::redraw;
    use super::super::arrival::{Band, join};
    use super::super::coat::Climate;
    use super::super::gear::PLACES;
    use super::super::herd::Herd;
    use super::super::species::{SKELETON, Species, ZOMBIE};
    use super::*;

    const BIRTHS: &str = include_str!("../../../../tests-data/zombie-births.json");
    pub(crate) const RISINGS: &str = include_str!("../../../../tests-data/zombie-risings.json");

    const FESTIVE: &str = include_str!("../../../../tests-data/festive-births.json");

    pub(crate) fn rows(source: &str, name: &str) -> Vec<Value> {
        let mut data: Value = serde_json::from_str(source).unwrap();
        serde_json::from_value(data[name].take()).unwrap()
    }

    fn text(value: &Value) -> &str {
        value.as_str().unwrap()
    }

    fn number(value: &Value) -> f32 {
        text(value).parse().unwrap()
    }

    fn whole(value: &Value) -> i64 {
        value.as_i64().unwrap()
    }

    fn enchantments(value: &[u8]) -> Vec<String> {
        let names = &network_data().registry("minecraft:enchantment").unwrap();
        let mut cursor = value;
        let mut next = || {
            let (read, used) = read_var_int(cursor).unwrap().unwrap();
            cursor = &cursor[used..];
            read
        };
        let mut found: Vec<String> = (0..next())
            .map(|_| {
                let name = names.entries[next() as usize].replace("minecraft:", "");
                format!(" {name}:{}", next())
            })
            .collect();
        found.sort();
        found
    }

    fn worn(zombie: &Creature, chances: bool) -> String {
        let enchanted = component_type_id("minecraft:enchantments").unwrap();
        let shown = PLACES.iter().enumerate().filter_map(|(place, name)| {
            let piece = zombie.gear.at(place)?;
            let item = item_name_of_id(piece.item.item).unwrap();
            let levels = piece.item.components.get(enchanted);
            let levels = levels.map(enchantments).unwrap_or_default().concat();
            let chance = if chances {
                format!("*{:?}", piece.chance)
            } else {
                String::new()
            };
            let item = item.replace("minecraft:", "");
            Some(format!("{name}={item}{levels}{chance}"))
        });
        shown.collect::<Vec<_>>().join(",")
    }

    fn flags(zombie: &Creature) -> String {
        let known = [
            ('b', zombie.is_small()),
            ('d', zombie.fiend.breaks_doors),
            ('l', zombie.marks.left_handed),
            ('p', zombie.marks.loots),
        ];
        let set = known.into_iter().filter(|(_, set)| *set);
        set.map(|(letter, _)| letter).collect()
    }

    pub(crate) fn assert_told(zombie: &Creature, told: &Value, chances: bool) {
        let ride = text(&told[0]).find(['f', 'n']);
        assert_eq!(
            flags(zombie),
            text(&told[0])[..ride.unwrap_or(text(&told[0]).len())],
            "{told}"
        );
        let mut totals = text(&told[1]).split(' ');
        assert_eq!(
            zombie.health,
            totals.next().unwrap().parse::<f32>().unwrap()
        );
        for (attribute, total) in [
            Attribute::FollowRange,
            Attribute::KnockbackResistance,
            Attribute::SpawnReinforcements,
            Attribute::MaxHealth,
        ]
        .into_iter()
        .zip(totals)
        {
            let total = total.parse::<f64>().unwrap();
            assert_eq!(zombie.attributes.value(attribute), total, "{told}");
        }
        assert_eq!(worn(zombie, chances), text(&told[2]), "{told}");
    }

    fn setting(difficulty: &Value, clock: &Value, inhabited: &Value, moon: &Value) -> Setting {
        let difficulty = Difficulty::parse(text(difficulty)).unwrap();
        let moon = number(moon);
        Setting {
            climate: Climate::Temperate,
            peril: Peril::under(difficulty, whole(clock), whole(inhabited), moon),
            festive: false,
        }
    }

    fn stood(species: &'static Species, own: i64) -> Creature {
        Creature::new(species, [0.5, -60.0, 0.5], 30.0, Random::seeded(own))
    }

    pub(crate) fn redraw_births(source: &str, species: &'static Species) -> usize {
        let births = rows(source, "births");
        assert_eq!(births.len(), 60);
        let mut count = 0;
        for group in &births {
            let setting = setting(&group[2], &group[4], &group[5], &group[6]);
            assert_eq!(setting.peril.special(), number(&group[3]));
            let mut dice = Random::seeded(whole(&group[0]));
            let mut band = Band::default();
            for (rank, told) in group[7].as_array().unwrap().iter().enumerate() {
                let own = whole(&group[1]) + rank as i64;
                let mut zombie = stood(species, own);
                let mount = join(&mut zombie, &mut band, &setting, &mut 1, &mut dice);
                assert!(!matches!(mount, Some(Steed::Born(_))));
                assert_told(&zombie, told, false);
                let mut reference = Random::seeded(own);
                for draw in told[3].as_array().unwrap() {
                    redraw(&mut reference, text(draw));
                }
                assert_eq!(zombie.dice.state(), reference.state());
                count += 1;
            }
            let mut reference = Random::seeded(whole(&group[0]));
            for draw in group[8].as_array().unwrap() {
                redraw(&mut reference, text(draw));
            }
            assert_eq!(dice.state(), reference.state(), "{group}");
        }
        count
    }

    #[test]
    fn les_60_groupes_releves_se_rejouent_tirage_par_tirage() {
        assert_eq!(redraw_births(BIRTHS, &ZOMBIE), 120);
    }

    pub(crate) fn raise_groups(source: &str, species: &'static Species) -> [usize; 4] {
        raise(&rows(source, "births"), species, false)
    }

    fn raise(groups: &[Value], species: &'static Species, festive: bool) -> [usize; 4] {
        let (mut count, mut dressed, mut enchanted, mut mounted) = (0, 0, 0, 0);
        for group in groups {
            let seed = whole(&group[0]);
            let setting = Setting {
                festive,
                ..setting(&group[1], &group[3], &group[4], &group[5])
            };
            assert_eq!(setting.peril.special(), number(&group[2]));
            let mut dice = Random::seeded(seed);
            let mut band = Band::default();
            let mut herd = Herd::default();
            for rank in 0..whole(&group[6]) {
                let at = [4.5 + rank as f64, -60.0, 0.5];
                herd.add(Creature::new(&CHICKEN, at, 0.0, Random::seeded(0)));
            }
            for (rank, told) in group[7].as_array().unwrap().iter().enumerate() {
                let mut zombie = stood(species, !seed + rank as i64);
                let steed = join(&mut zombie, &mut band, &setting, &mut 1, &mut dice);
                assert_told(&zombie, told, true);
                assert_eq!(
                    zombie.dice.long(),
                    text(&told[3]).parse::<i64>().unwrap(),
                    "{told}"
                );
                let ridden = text(&told[0]).find(['f', 'n']);
                let ridden = ridden.map_or("", |start| &text(&told[0])[start..]);
                let slot = herd.enter(zombie.clone(), steed);
                let under = herd.get(slot).unwrap().saddle.mount;
                let mount = under.map_or(String::new(), |under| {
                    let mount = herd.get(under).unwrap();
                    assert_eq!(mount.species.name, CHICKEN.name);
                    assert!(!mount.lasting && under < slot);
                    assert_eq!(mount.saddle.rider, Some(slot));
                    if under < whole(&group[6]) as usize {
                        return format!("n{under}");
                    }
                    assert_eq!((mount.yaw, mount.trunk), (zombie.yaw, 0.0));
                    assert!(mount.head > 0.0 && mount.head < TAU);
                    let reach = mount.range();
                    format!("f {reach} {} {}", mount.marks.left_handed, mount.age)
                });
                assert_eq!(mount, ridden);
                mounted += usize::from(under.is_some());
                count += 1;
                dressed += usize::from(!text(&told[2]).is_empty());
                enchanted += usize::from(text(&told[2]).contains(':'));
            }
            assert_eq!(dice.long(), text(&group[8]).parse::<i64>().unwrap());
        }
        [count, dressed, enchanted, mounted]
    }

    #[test]
    fn mille_groupes_de_zombies_sont_ceux_du_jar() {
        assert_eq!(raise_groups(RISINGS, &ZOMBIE), [2500, 321, 216, 13]);
    }

    #[test]
    fn un_31_octobre_les_citrouilles_sont_celles_du_jar_tirages_compris() {
        for (species, told) in [
            (&ZOMBIE, [750, 259, 73, 4]),
            (&SKELETON, [750, 750, 171, 0]),
        ] {
            let name = species.name.replace("minecraft:", "");
            assert_eq!(raise(&rows(FESTIVE, &name), species, true), told, "{name}");
        }
    }

    #[test]
    fn halloween_coiffe_les_tetes_nues() {
        let day = |days: u64| UNIX_EPOCH + Duration::from_secs(days * DAY + 3600);
        for (days, festive) in [
            (303, true),
            (302, false),
            (304, false),
            (19_661, true),
            (20_027, true),
            (20_026, false),
            (20_757, true),
        ] {
            assert_eq!(is_halloween(day(days)), festive, "{days}");
        }
        for species in [&ZOMBIE, &SKELETON] {
            let mut setting = Setting {
                climate: Climate::Temperate,
                peril: Peril::under(Difficulty::Hard, 0, 0, 0.0),
                festive: true,
            };
            let mut faces = [0; 2];
            for seed in 0..1000 {
                let mut one = stood(species, seed);
                let dice = &mut Random::seeded(seed * 7_919_191_919);
                join(&mut one, &mut Band::default(), &setting, &mut 1, dice);
                if let Some(face) = one.gear.at(HEAD).filter(|face| face.chance == 0.0) {
                    let name = item_name_of_id(face.item.item).unwrap();
                    faces[usize::from(name == "minecraft:jack_o_lantern")] += 1;
                }
            }
            assert!((180..270).contains(&faces[0]), "{faces:?}");
            assert!((10..45).contains(&faces[1]), "{faces:?}");
            setting.festive = false;
            let (mut one, dice) = (stood(species, 1), &mut Random::seeded(1));
            join(&mut one, &mut Band::default(), &setting, &mut 1, dice);
            assert!(one.gear.at(HEAD).is_none());
        }
    }
}
