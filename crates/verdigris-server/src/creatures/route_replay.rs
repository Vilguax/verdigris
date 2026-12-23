use serde_json::Value;
use verdigris_protocol::collision::Aabb;

use super::creature::Creature;
use super::footing::{FOOTINGS, Footing, Reluctance};
use super::navigator::{Navigator, surface};
use super::random::Random;
use super::route::{Route, Search, explore};
use super::species::species_of_name;
use super::stage::{Stage, point, read};
use super::terrain::Terrain;
use super::walker::{Survey, Walker};

const PATHS: &str = include_str!("../../../../tests-data/creature-paths.json");
const GATES: &str = include_str!("../../../../tests-data/creature-gates.json");
const REACHES: &str = include_str!("../../../../tests-data/creature-reaches.json");
static MONSTER: Reluctance = Reluctance::COMMON;
static ANIMAL: Reluctance = Reluctance::ANIMAL;
static CHICKEN: Reluctance = Reluctance::ANIMAL.but(Footing::Water, 0.0);

fn name_of(footing: Footing) -> String {
    let mut name = String::new();
    for letter in format!("{footing:?}").chars() {
        if letter.is_uppercase() && !name.is_empty() {
            name.push('_');
        }
        name.extend(letter.to_lowercase());
    }
    name
}

fn walker_of(case: &Value, terrain: &Stage) -> Walker {
    let (width, height, swims, reluctance) = match case["kind"].as_str().unwrap() {
        "cow" => (0.9, 1.4, true, &ANIMAL),
        "pig" => (0.9, 0.9, true, &ANIMAL),
        "sheep" => (0.9, 1.3, true, &ANIMAL),
        "chicken" => (0.4, 0.7, true, &CHICKEN),
        "zombie" => (0.6, 1.95, false, &MONSTER),
        "skeleton" => (0.6, 1.99, false, &MONSTER),
        "creeper" => (0.6, 1.7, true, &MONSTER),
        "spider" => (1.4_f32, 0.9_f32, true, &MONSTER),
        other => panic!("{other}"),
    };
    let pos = point(&case["pos"]);
    let half = f64::from(width / 2.0);
    let bounds = Aabb {
        min: [pos[0] - half, pos[1], pos[2] - half],
        max: [pos[0] + half, pos[1] + f64::from(height), pos[2] + half],
    };
    let state = |at: [i32; 3]| terrain.state(at);
    let water = verdigris_protocol::collision::FluidKind::Water;
    Walker {
        pos,
        bounds,
        width,
        height,
        on_ground: case["on_ground"].as_bool().unwrap(),
        wet: crate::item_physics::fluid_depth(&bounds, water, &state) > 0.0,
        floats: case["floats"].as_bool().unwrap_or(swims),
        opens_doors: case["doors"].as_bool().unwrap(),
        longest_drop: 3,
        reluctance,
    }
}

fn wanted_nodes(found: &Value) -> Vec<String> {
    let nodes = found["nodes"].as_array().unwrap();
    nodes
        .iter()
        .map(|node| {
            let words: Vec<&str> = node.as_str().unwrap().split(' ').collect();
            let numbers = words[4..].iter().map(|word| read::<f32>(word).to_string());
            [&words[..4], &[""]].concat().join(" ") + &numbers.collect::<Vec<_>>().join(" ")
        })
        .collect()
}

fn ask(
    case: &Value,
    walker: &Walker,
    terrain: &Stage,
    target: [i32; 3],
    reach: i32,
) -> Option<Option<Route>> {
    let name = format!("minecraft:{}", case["kind"].as_str().unwrap());
    let species = species_of_name(&name)?;
    if case["floats"].is_boolean() || walker.opens_doors {
        return None;
    }
    let mut animal = Creature::new(species, walker.pos, 0.0, Random::seeded(0));
    animal.on_ground = walker.on_ground;
    if let Some(bonus) = case["bonus"].as_str() {
        animal.stretch(read(bonus));
    }
    animal.water = f64::from(u8::from(walker.wet));
    Some(Navigator::default().plot(&animal, terrain, target, reach))
}

fn compare(rank: usize, case: &Value) -> Result<usize, String> {
    let terrain = Stage::new("stone", &case["blocks"]);
    let walker = walker_of(case, &terrain);
    let found = &case["found"];
    let target: [i32; 3] = serde_json::from_value(case["target"].clone()).unwrap();
    let reach = case["reach"].as_i64().unwrap() as i32;
    let asked = ask(case, &walker, &terrain, target, reach);
    if found.is_null() {
        let is_afoot = walker.on_ground || walker.wet || asked.flatten().is_some();
        return if is_afoot {
            Err(format!("{rank} : un chemin inattendu"))
        } else {
            Ok(0)
        };
    }
    let goal: [i32; 3] = serde_json::from_value(found["goal"].clone()).unwrap();
    if surface(&terrain, target) != goal {
        return Err(format!(
            "{rank} : cible {target:?} mal ramenee vers {goal:?}"
        ));
    }
    let base = if case["kind"] == "zombie" { 35.0 } else { 16.0 };
    let bonus: f64 = case["bonus"].as_str().map(read).unwrap_or_default();
    let range = (base + base * bonus).max(16.0);
    let search = Search {
        goal,
        reach,
        longest: range as f32,
        most_nodes: (range * 16.0) as i32,
    };
    let mut survey = Survey::new(&terrain, &walker);
    let route = explore(&mut survey, &search);
    if asked.is_some_and(|asked| asked.as_ref() != Some(&route)) {
        return Err(format!("{rank} : la navigation demande un autre chemin"));
    }
    let nodes: Vec<String> = route
        .steps
        .iter()
        .map(|step| {
            let node = survey.nodes.iter().find(|node| node.at == step.at).unwrap();
            let [x, y, z] = node.at;
            let kind = name_of(step.footing);
            format!(
                "{x} {y} {z} {kind} {} {} {}",
                node.malus, node.cost, node.guess
            )
        })
        .collect();
    let wanted = wanted_nodes(found);
    if nodes != wanted || Some(route.reached) != found["reached"].as_bool() {
        let differs = nodes
            .iter()
            .zip(&wanted)
            .position(|(mine, theirs)| mine != theirs);
        return Err(format!(
            "{rank} {} {:?} {} flotte {} portes {} : {differs:?}\n  attendu {wanted:?}\n  obtenu  {nodes:?}",
            case["kind"], walker.pos, case["target"], walker.floats, walker.opens_doors
        ));
    }
    Ok(nodes.len())
}

#[test]
fn chaque_chemin_releve_sur_le_jeu_est_retrouve_noeud_par_noeud() {
    let data: Value = serde_json::from_str(PATHS).unwrap();
    let malus = data["malus"].as_array().unwrap();
    assert_eq!(malus.len(), FOOTINGS.len());
    for (known, footing) in malus.iter().zip(FOOTINGS) {
        assert_eq!(known[0].as_str(), Some(name_of(footing).as_str()));
        assert_eq!(known[1].as_f64(), Some(f64::from(MONSTER.of(footing))));
    }
    let gates: Value = serde_json::from_str(GATES).unwrap();
    let reaches: Value = serde_json::from_str(REACHES).unwrap();
    let cases = [&data, &gates, &reaches].map(|file| file["paths"].as_array().unwrap().as_slice());
    let cases = cases.concat();
    assert_eq!(cases.len(), 310);
    let outcomes: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(rank, case)| compare(rank, case))
        .collect();
    let gaps: Vec<&String> = outcomes
        .iter()
        .filter_map(|one| one.as_ref().err())
        .collect();
    assert!(
        gaps.is_empty(),
        "{} chemins sur {} divergent\n{}",
        gaps.len(),
        cases.len(),
        gaps.iter()
            .map(|gap| gap.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
