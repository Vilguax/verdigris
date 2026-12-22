use std::collections::BTreeSet;

use serde_json::Value;
use verdigris_worldgen::feature::Decoration;
use verdigris_worldgen::feature::registry::{
    COMPOSITION_TYPES, FEATURE_LEAF_TYPES, FEATURES_JSON, FeatureRegistry, PLACEMENT_TYPES,
    PROVIDER_TYPES, RULE_TEST_TYPES,
};

#[test]
fn decoration_compiles_every_modifier_predicate_and_feature() {
    Decoration::embedded().expect("every modifier, predicate and feature type compiles");
}

const LEFT_TO_WRITE: &[&str] = &[
    "minecraft:amethyst_geode",
    "minecraft:bamboo",
    "minecraft:bamboo_light",
    "minecraft:blue_ice",
    "minecraft:classic_vines_cave_feature",
    "minecraft:dark_forest_vegetation",
    "minecraft:desert_well",
    "minecraft:dripstone_cluster",
    "minecraft:fossil_lower",
    "minecraft:fossil_upper",
    "minecraft:ice_spike",
    "minecraft:iceberg_blue",
    "minecraft:iceberg_packed",
    "minecraft:large_dripstone",
    "minecraft:monster_room",
    "minecraft:monster_room_deep",
    "minecraft:mushroom_island_vegetation",
    "minecraft:pointed_dripstone",
    "minecraft:rooted_azalea_tree",
    "minecraft:rooted_sulfur_spring",
    "minecraft:sculk_patch_deep_dark",
    "minecraft:sulfur_spike",
    "minecraft:sulfur_spike_cluster",
    "minecraft:vines",
    "minecraft:warm_ocean_vegetation",
];

#[test]
fn unfinished_overworld_features_are_listed() {
    assert_eq!(Decoration::embedded().unwrap().incomplete(), LEFT_TO_WRITE);
}

#[test]
fn seen_types_are_all_known() {
    let reg = FeatureRegistry::embedded().unwrap();
    for ty in &reg.placement_types_seen {
        assert!(PLACEMENT_TYPES.contains(&ty.as_str()), "placement {ty}");
    }
    for ty in &reg.provider_types_seen {
        assert!(PROVIDER_TYPES.contains(&ty.as_str()), "provider {ty}");
    }
    for ty in &reg.feature_types_seen {
        assert!(
            COMPOSITION_TYPES.contains(&ty.as_str()) || FEATURE_LEAF_TYPES.contains(&ty.as_str()),
            "feature {ty}"
        );
    }
}

fn collect_pred_types(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            if let Some(t) = o.get("predicate_type").and_then(Value::as_str) {
                out.insert(t.strip_prefix("minecraft:").unwrap_or(t).to_string());
            }
            for x in o.values() {
                collect_pred_types(x, out);
            }
        }
        Value::Array(a) => {
            for x in a {
                collect_pred_types(x, out);
            }
        }
        _ => {}
    }
}

#[test]
fn every_rule_test_type_is_known() {
    let root: Value = serde_json::from_str(FEATURES_JSON).unwrap();
    let mut set = BTreeSet::new();
    collect_pred_types(&root, &mut set);
    assert!(!set.is_empty(), "expected at least one rule_test in data");
    for t in &set {
        assert!(RULE_TEST_TYPES.contains(&t.as_str()), "rule_test {t}");
    }
}

#[test]
fn block_placing_features_are_recognized_but_not_executable() {
    for t in ["ore", "disk", "tree", "lake", "geode", "vegetation_patch"] {
        assert!(
            FEATURE_LEAF_TYPES.contains(&t),
            "{t} should be a known leaf feature"
        );
        assert!(!COMPOSITION_TYPES.contains(&t), "{t} is not a composition");
    }
}

#[test]
fn fabricated_unknown_feature_type_is_load_error() {
    let root = serde_json::json!({
        "feature": {"minecraft:bad": {"type": "minecraft:not_a_feature"}},
        "placed_feature": {},
    });
    assert!(FeatureRegistry::from_value(&root).is_err());
}
