use super::scene::Passerby;
use super::terrain::Terrain;
use crate::presence::distance_squared;
use crate::ray::wall;

const FARTHEST: f64 = 128.0;
const NEAREST_RANGE: f64 = 2.0;

pub(crate) fn sees(terrain: &impl Terrain, from: [f64; 3], to: [f64; 3]) -> bool {
    distance_squared(from, to).sqrt() <= FARTHEST
        && wall(from, to, |at| terrain.state(at)).is_none()
}

pub(crate) fn nearest_player(
    players: &[Passerby],
    here: [f64; 3],
    from: [f64; 3],
    range: f64,
    suits: impl Fn(&Passerby) -> bool,
) -> Option<Passerby> {
    let range = range.max(NEAREST_RANGE);
    let mut best: Option<(f64, Passerby)> = None;
    for player in players {
        if !player.alive || distance_squared(here, player.pos) > range * range || !suits(player) {
            continue;
        }
        let distance = distance_squared(player.pos, from);
        if best.is_none_or(|(closest, _)| distance < closest) {
            best = Some((distance, *player));
        }
    }
    best.map(|(_, player)| player)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::creatures::stage::{Stage, point};
    use crate::ray::tests::RAYS;

    #[test]
    fn une_creature_voit_ce_qu_elle_voit_sur_le_jar_meme_au_ras_des_aretes() {
        let data: Value = serde_json::from_str(RAYS).unwrap();
        let stage = Stage::new("stone", &json!({}));
        for cell in data["cells"].as_array().unwrap() {
            let [x, y, z, state] = [0, 1, 2, 3].map(|rank| cell[rank].as_i64().unwrap() as i32);
            stage.place([x, y, z], state);
        }
        let [looks, limits] = ["looks", "limits"].map(|key| data[key].as_array().unwrap());
        let both = looks.iter().chain(limits);
        let gaps: Vec<&Value> = both
            .filter(|look| sees(&stage, point(&look[0]), point(&look[1])) != (look[2] == 1))
            .collect();
        assert!(gaps.is_empty(), "{} : {gaps:?}", gaps.len());
        assert_eq!((looks.len(), limits.len()), (1500, 5));
    }
}
