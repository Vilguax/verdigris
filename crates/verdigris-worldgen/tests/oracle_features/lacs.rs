use crate::rejeu;

#[test]
fn lakes_springs_and_cave_growth_match_oracle_exactly() {
    rejeu::check("oracle-features-lacs");
}

#[test]
fn frozen_top_layer_matches_oracle_exactly() {
    rejeu::check("oracle-features-gel");
}
