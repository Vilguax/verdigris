use crate::feature::directions::Direction;
use crate::feature::error::FeatureError;
use crate::feature::palette::physics_of_state;
use crate::feature::states::{StateSet, property};
use crate::feature::survival::{ABOVE, BELOW, Rule, Rules, sturdy};

fn carpet_lies_flat(state: u32) -> bool {
    property(state, "bottom") == Some("true")
}

pub(super) fn add(out: &mut Rules) -> Result<(), FeatureError> {
    out.add(
        &["bamboo"],
        |_| true,
        Rule::at(BELOW, StateSet::blocks(&["#supports_bamboo"])?),
    );
    for facing in Direction::HORIZONTAL {
        let faces = |s: u32| property(s, "facing") == Some(facing.name());
        out.add(
            &["cocoa"],
            faces,
            Rule::at(facing.step(), StateSet::blocks(&["#supports_cocoa"])?),
        );
        let wall = facing.opposite();
        out.add(
            &["shelf_mushroom"],
            faces,
            Rule::at(wall.step(), sturdy("sturdy_full", facing.name())),
        );
    }
    out.add(
        &["hanging_roots"],
        |_| true,
        Rule::at(ABOVE, sturdy("sturdy_full", "down")),
    );
    let carpets = StateSet::blocks(&["pale_moss_carpet"])?;
    let air = StateSet::of(|s| physics_of_state(s).is_air());
    out.add(
        &["pale_moss_carpet"],
        carpet_lies_flat,
        Rule::at(BELOW, StateSet::of(|_| true).without(&air)),
    );
    out.add(
        &["pale_moss_carpet"],
        |s| !carpet_lies_flat(s),
        Rule::at(
            BELOW,
            StateSet::of(|s| carpets.contains(s) && carpet_lies_flat(s)),
        ),
    );
    let ground = StateSet::blocks(&["#supports_big_dripleaf"])?;
    let stem = StateSet::blocks(&["big_dripleaf_stem"])?;
    let both = StateSet::blocks(&["big_dripleaf", "big_dripleaf_stem"])?;
    out.add(
        &["big_dripleaf"],
        |_| true,
        Rule::at(BELOW, ground.clone().or(&both)),
    );
    out.add(
        &["big_dripleaf_stem"],
        |_| true,
        Rule::all(vec![(BELOW, ground.or(&stem)), (ABOVE, both)]),
    );
    Ok(())
}
