use verdigris_protocol::nbtfile::{Compound, Tag, TagList};

use super::random::Random;
use super::record::{Record, compounds, recognize};

const PASSENGERS: &str = "Passengers";

fn place(coordinates: &Compound) -> Option<[f64; 3]> {
    let sides = coordinates.get("Pos")?.as_list()?.iter();
    let sides: Vec<f64> = sides.filter_map(Tag::as_f64).collect();
    sides.try_into().ok()
}

pub(crate) fn embark(mount: &mut Compound, rider: Option<Compound>) {
    let Some(mut rider) = rider else {
        return;
    };
    if let (Some([x, _, z]), Some([_, y, _])) = (place(mount), place(&rider)) {
        rider.set("Pos", Tag::List(TagList::doubles(&[x, y, z])));
    }
    let mut aboard = vec![rider];
    aboard.extend(compounds(mount, PASSENGERS).cloned());
    mount.set(PASSENGERS, Tag::List(TagList::compounds(aboard)));
}

pub(crate) fn disembark(mount: &mut Compound, dice: &Random) -> Option<Box<Record>> {
    let mut rider = None;
    let mut strangers = Vec::new();
    for passenger in compounds(mount, PASSENGERS) {
        if rider.is_none() {
            let seed = dice.clone().double().to_bits();
            let own = Random::seeded(seed as i64);
            rider = recognize(passenger.clone(), own).map(Box::new);
            if rider.is_some() {
                continue;
            }
        }
        strangers.push(passenger.clone());
    }
    mount.remove(PASSENGERS);
    if !strangers.is_empty() {
        mount.set(PASSENGERS, Tag::List(TagList::compounds(strangers)));
    }
    rider
}

#[cfg(test)]
mod tests {
    use super::super::creature::Creature;
    use super::super::record::{inscribe, read};
    use super::super::species::{CHICKEN, ZOMBIE};
    use super::*;
    use verdigris_protocol::nbtfile::encode_nbt;

    fn at(pos: [f64; 3], rider: bool) -> Compound {
        let species = if rider { &ZOMBIE } else { &CHICKEN };
        let mut creature = Creature::new(species, pos, 12.0, Random::seeded(3));
        if rider {
            creature.set_small(true);
        }
        inscribe(&creature, Some(7 + u128::from(rider)), &Compound::new())
    }

    fn reread(mount: &Compound) -> Record {
        read(&encode_nbt(mount).unwrap(), Random::seeded(5)).unwrap()
    }

    #[test]
    fn le_cavalier_s_ecrit_a_la_place_de_sa_monture() {
        let mut mount = at([15.95, 64.0, 0.5], false);
        embark(&mut mount, Some(at([16.05, 64.5125, 0.6], true)));
        let record = reread(&mount);
        assert!(record.rest.get(PASSENGERS).is_none());
        let rider = record.rider.unwrap();
        assert_eq!(rider.creature.pos, [15.95, 64.5125, 0.5]);
        assert_eq!((rider.uuid, rider.creature.is_small()), (Some(8), true));
        assert!(rider.rider.is_none());
    }

    #[test]
    fn un_passager_inconnu_reste_dans_sa_monture() {
        let mut stranger = Compound::new();
        stranger.set("id", Tag::text("minecraft:warden"));
        let mut mount = at([0.5, 64.0, 0.5], false);
        let aboard = vec![stranger, at([0.5, 64.5, 0.5], true)];
        mount.set(PASSENGERS, Tag::List(TagList::compounds(aboard)));
        let record = reread(&mount);
        assert_eq!(record.rider.unwrap().uuid, Some(8));
        assert_eq!(compounds(&record.rest, PASSENGERS).count(), 1);
        let mut again = inscribe(&record.creature, None, &record.rest);
        embark(&mut again, None);
        assert_eq!(compounds(&again, PASSENGERS).count(), 1);
        embark(&mut again, Some(at([0.5, 64.5, 0.5], true)));
        assert_eq!(compounds(&again, PASSENGERS).count(), 2);
    }
}
