use super::coat::Attire;
use super::habits;
use super::species::{Build, COW, Nature, Species, ZOMBIE, species_of_name};
use crate::attributes::Attribute::{Armor, KnockbackResistance, MaxHealth};

const fn stranger(name: &'static str, [width, height, eye]: [f32; 3]) -> Species {
    Species {
        name,
        adult: Build { width, height, eye },
        young: Build {
            width: width * 0.5,
            height: height * 0.5,
            eye: eye * 0.5,
        },
        nature: Nature::Animal,
        undead: false,
        bases: &[(MaxHealth, 20.0)],
        volume: 1.0,
        voices: COW.voices,
        young_voice: None,
        flutters: false,
        habits: &habits::ZOMBIE,
        attire: Attire::Bare,
    }
}

static STRANGERS: [Species; 8] = [
    stranger("minecraft:villager", [0.6, 1.95, 1.62]),
    Species {
        bases: &[(MaxHealth, 100.0), (KnockbackResistance, 1.0)],
        ..stranger("minecraft:iron_golem", [1.4, 2.7, 2.295])
    },
    Species {
        young: Build {
            width: 0.36,
            height: 0.12,
            eye: 0.4 * 0.85 * 0.3,
        },
        bases: &[(MaxHealth, 30.0)],
        ..stranger("minecraft:turtle", [1.2, 0.4, 0.34])
    },
    Species {
        nature: Nature::Monster,
        bases: &[(MaxHealth, 20.0), (Armor, 2.0)],
        habits: ZOMBIE.habits,
        ..stranger("minecraft:husk", [0.6, 1.95, 1.74])
    },
    Species {
        nature: Nature::Monster,
        ..stranger("minecraft:skeleton", [0.6, 1.99, 1.74])
    },
    Species {
        bases: &[(MaxHealth, 12.0)],
        ..stranger("minecraft:armadillo", [0.7, 0.65, 0.26])
    },
    Species {
        bases: &[(MaxHealth, 10.0)],
        ..stranger("minecraft:cat", [0.6, 0.7, 0.35])
    },
    Species {
        bases: &[(MaxHealth, 10.0)],
        ..stranger("minecraft:ocelot", [0.6, 0.7, 0.595])
    },
];

pub(crate) fn anyone(kind: &str) -> &'static Species {
    let name = format!("minecraft:{kind}");
    let stranger = || STRANGERS.iter().find(|species| species.name == name);
    species_of_name(&name).or_else(stranger).expect(kind)
}
