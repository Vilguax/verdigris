use std::collections::BTreeSet;

pub type Place = (i32, i32);

const PERIOD: i32 = 4;
const RANKS: [[u8; PERIOD as usize]; PERIOD as usize] =
    [[8, 6, 7, 11], [14, 2, 0, 13], [12, 3, 1, 15], [10, 4, 5, 9]];
const OVERLAP: i32 = 2;

fn rank((x, z): Place) -> u8 {
    RANKS[x.rem_euclid(PERIOD) as usize][z.rem_euclid(PERIOD) as usize]
}

fn square((x, z): Place, radius: i32) -> impl Iterator<Item = Place> {
    (-radius..=radius).flat_map(move |dz| (-radius..=radius).map(move |dx| (x + dx, z + dz)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmissionPlan {
    pub decorations: Vec<Place>,
    pub terrain: Vec<Place>,
}

impl EmissionPlan {
    pub fn new(place: Place, is_decorated: impl Fn(Place) -> bool) -> Self {
        let mut steps = BTreeSet::new();
        let mut waiting: Vec<Place> = square(place, 1).collect();
        while let Some(next) = waiting.pop() {
            if !is_decorated(next) && steps.insert((rank(next), next)) {
                waiting.extend(square(next, OVERLAP).filter(|p| rank(*p) < rank(next)));
            }
        }
        let decorations: Vec<Place> = steps.into_iter().map(|(_, p)| p).collect();
        let terrain: BTreeSet<Place> = decorations
            .iter()
            .flat_map(|p| square(*p, 1))
            .chain([place])
            .collect();
        Self {
            decorations,
            terrain: terrain.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn explore(places: impl IntoIterator<Item = Place>) -> HashMap<Place, usize> {
        let mut done = HashMap::new();
        for place in places {
            let plan = EmissionPlan::new(place, |p| done.contains_key(&p));
            for step in plan.decorations {
                assert_eq!(done.insert(step, done.len()), None);
            }
            assert!(square(place, 1).all(|p| done.contains_key(&p)));
        }
        done
    }

    #[test]
    fn decorations_of_equal_rank_never_overlap() {
        for place in square((0, 0), 5) {
            for other in square(place, OVERLAP).filter(|p| *p != place) {
                assert_ne!(rank(place), rank(other), "{place:?} {other:?}");
            }
        }
    }

    #[test]
    fn overlapping_decorations_keep_one_order_in_every_exploration() {
        let zone: Vec<Place> = square((-3, 5), 4).collect();
        let mut spread = zone.clone();
        spread.sort_by_key(|(x, z)| (x * 7 + z * 11).rem_euclid(13));
        let explorations = [
            explore(zone.iter().copied()),
            explore(zone.iter().rev().copied()),
            explore(spread),
            explore([(-3, 5)]),
        ];
        for done in explorations {
            for (place, at) in &done {
                for other in square(*place, OVERLAP).filter(|p| rank(*p) < rank(*place)) {
                    assert!(done[&other] < *at, "{other:?} avant {place:?}");
                }
            }
        }
    }

    #[test]
    fn a_lone_chunk_needs_a_bounded_neighbourhood() {
        for place in square((0, 0), 2) {
            let plan = EmissionPlan::new(place, |_| false);
            assert!(plan.decorations.len() <= 52);
            assert_eq!(plan.terrain.len(), 96);
        }
    }

    #[test]
    fn a_finished_neighbourhood_asks_for_nothing_more() {
        let plan = EmissionPlan::new((4, -9), |_| true);
        assert!(plan.decorations.is_empty());
        assert_eq!(plan.terrain, [(4, -9)]);
    }
}
