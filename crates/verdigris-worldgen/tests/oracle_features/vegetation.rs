use crate::rejeu;

#[test]
fn low_vegetation_matches_oracle_exactly() {
    rejeu::check("oracle-features-vegetation");
}
