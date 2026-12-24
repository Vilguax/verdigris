use verdigris_protocol::Arg;

const SMALL_WORDS: [&str; 5] = ["a", "and", "of", "on", "the"];
const VAGUE: [&str; 2] = ["_banner_pattern", "_smithing_template"];
const LADEN: [(&str, &str); 2] = [("_chest_boat", " Boat"), ("_chest_raft", " Raft")];
const BREWS: [(&str, &str); 3] = [
    ("infested", "Infestation"),
    ("turtle_master", "the Turtle Master"),
    ("wind_charged", "Wind Charging"),
];
const PLAIN_BREWS: [&str; 3] = ["awkward", "mundane", "thick"];

const NAMES: &[(&str, &str)] = &[
    ("block.amethyst_block", "Block of Amethyst"),
    ("block.bamboo_block", "Block of Bamboo"),
    ("block.bamboo_sapling", "Bamboo Shoot"),
    ("block.candle_cake", "Cake with Candle"),
    ("block.coal_block", "Block of Coal"),
    ("block.comparator", "Redstone Comparator"),
    ("block.copper_block", "Block of Copper"),
    ("block.deepslate_lapis_ore", "Deepslate Lapis Lazuli Ore"),
    ("block.diamond_block", "Block of Diamond"),
    ("block.emerald_block", "Block of Emerald"),
    ("block.gold_block", "Block of Gold"),
    ("block.hay_block", "Hay Bale"),
    ("block.iron_block", "Block of Iron"),
    ("block.jack_o_lantern", "Jack o'Lantern"),
    ("block.jigsaw", "Jigsaw Block"),
    ("block.lapis_block", "Block of Lapis Lazuli"),
    ("block.lapis_ore", "Lapis Lazuli Ore"),
    ("block.netherite_block", "Block of Netherite"),
    ("block.player_head.named", "%s's Head"),
    ("block.potted_azalea_bush", "Potted Azalea"),
    (
        "block.potted_flowering_azalea_bush",
        "Potted Flowering Azalea",
    ),
    ("block.quartz_block", "Block of Quartz"),
    ("block.raw_copper_block", "Block of Raw Copper"),
    ("block.raw_gold_block", "Block of Raw Gold"),
    ("block.raw_iron_block", "Block of Raw Iron"),
    ("block.redstone_block", "Block of Redstone"),
    ("block.repeater", "Redstone Repeater"),
    ("block.resin_block", "Block of Resin"),
    ("block.smooth_quartz", "Smooth Quartz Block"),
    ("block.spawner", "Monster Spawner"),
    ("block.stripped_bamboo_block", "Block of Stripped Bamboo"),
    ("block.tnt", "TNT"),
    ("block.vine", "Vines"),
    ("block.waxed_copper_block", "Waxed Block of Copper"),
    ("block.wheat", "Wheat Crops"),
    ("entity.breeze_wind_charge", "Wind Charge"),
    ("entity.chest_boat", "Boat with Chest"),
    ("entity.chest_minecart", "Minecart with Chest"),
    (
        "entity.command_block_minecart",
        "Minecart with Command Block",
    ),
    ("entity.creaking_transient", "Creaking"),
    ("entity.egg", "Thrown Egg"),
    ("entity.ender_pearl", "Thrown Ender Pearl"),
    ("entity.experience_bottle", "Thrown Bottle o' Enchanting"),
    ("entity.falling_block_type", "Falling %s"),
    ("entity.furnace_minecart", "Minecart with Furnace"),
    ("entity.hopper_minecart", "Minecart with Hopper"),
    ("entity.killer_bunny", "The Killer Bunny"),
    ("entity.spawner_minecart", "Minecart with Monster Spawner"),
    ("entity.tnt", "Primed TNT"),
    ("entity.tnt_minecart", "Minecart with TNT"),
    ("item.axolotl_bucket", "Bucket of Axolotl"),
    ("item.beef", "Raw Beef"),
    ("item.chest_minecart", "Minecart with Chest"),
    ("item.chicken", "Raw Chicken"),
    ("item.cod", "Raw Cod"),
    ("item.cod_bucket", "Bucket of Cod"),
    ("item.command_block_minecart", "Minecart with Command Block"),
    ("item.cooked_beef", "Steak"),
    ("item.disc_fragment_5", "Disc Fragment"),
    ("item.dragon_breath", "Dragon's Breath"),
    ("item.ender_eye", "Eye of Ender"),
    ("item.experience_bottle", "Bottle o' Enchanting"),
    ("item.filled_map", "Map"),
    ("item.furnace_minecart", "Minecart with Furnace"),
    ("item.hopper_minecart", "Minecart with Hopper"),
    ("item.leather_chestplate", "Leather Tunic"),
    ("item.leather_helmet", "Leather Cap"),
    ("item.leather_leggings", "Leather Pants"),
    ("item.map", "Empty Map"),
    ("item.mutton", "Raw Mutton"),
    ("item.porkchop", "Raw Porkchop"),
    ("item.pottery_shard_archer", "Archer Pottery Shard"),
    ("item.pottery_shard_arms_up", "Arms Up Pottery Shard"),
    ("item.pottery_shard_prize", "Prize Pottery Shard"),
    ("item.pottery_shard_skull", "Skull Pottery Shard"),
    ("item.pufferfish_bucket", "Bucket of Pufferfish"),
    ("item.quartz", "Nether Quartz"),
    ("item.rabbit", "Raw Rabbit"),
    ("item.rabbit_foot", "Rabbit's Foot"),
    ("item.redstone", "Redstone Dust"),
    ("item.salmon", "Raw Salmon"),
    ("item.salmon_bucket", "Bucket of Salmon"),
    ("item.slime_ball", "Slimeball"),
    ("item.sulfur_cube_bucket", "Bucket of Sulfur Cube"),
    ("item.tadpole_bucket", "Bucket of Tadpole"),
    ("item.tnt_minecart", "Minecart with TNT"),
    ("item.tropical_fish_bucket", "Bucket of Tropical Fish"),
    ("item.turtle_helmet", "Turtle Shell"),
    ("item.writable_book", "Book and Quill"),
];

fn title(path: &str) -> String {
    let words = path.split('_').enumerate().map(|(index, word)| {
        if index > 0 && SMALL_WORDS.contains(&word) {
            return word.to_owned();
        }
        let mut letters = word.chars();
        let first = letters.next().map(|first| first.to_ascii_uppercase());
        first.into_iter().chain(letters).collect()
    });
    words.collect::<Vec<String>>().join(" ")
}

fn potion(flask: &str, brew: &str) -> String {
    let (throw, arrow) = match flask {
        "splash_potion" => ("Splash ", false),
        "lingering_potion" => ("Lingering ", false),
        "tipped_arrow" => ("", true),
        _ => ("", false),
    };
    let plain = PLAIN_BREWS.contains(&brew);
    match (brew, arrow) {
        ("empty", true) => return "Uncraftable Tipped Arrow".to_owned(),
        ("empty", false) => return format!("{throw}Uncraftable Potion"),
        ("water", true) => return "Arrow of Splashing".to_owned(),
        ("water", false) => return format!("{throw}Water Bottle"),
        (_, true) if plain => return "Tipped Arrow".to_owned(),
        _ if plain => return format!("{} {throw}Potion", title(brew)),
        _ => {}
    }
    let known = BREWS.iter().find(|(known, _)| *known == brew);
    let effect = known.map_or_else(|| title(brew), |(_, effect)| (*effect).to_owned());
    let held = if arrow { "Arrow" } else { "Potion" };
    format!("{throw}{held} of {effect}")
}

fn regular(path: &str) -> String {
    if let Some(vague) = VAGUE.iter().find(|vague| path.ends_with(*vague)) {
        return title(&vague[1..]);
    }
    if path.starts_with("music_disc_") {
        return "Music Disc".to_owned();
    }
    for (suffix, craft) in LADEN {
        if let Some(wood) = path.strip_suffix(suffix) {
            return format!("{}{craft} with Chest", title(wood));
        }
    }
    match path.strip_suffix("_cake") {
        Some(candle) if candle.ends_with("candle") => format!("Cake with {}", title(candle)),
        _ => title(path),
    }
}

pub(super) fn name_of(key: &str, args: &[Arg]) -> Option<String> {
    let (family, path) = key.split_once(".minecraft.")?;
    if !matches!(family, "block" | "entity" | "item") {
        return None;
    }
    let short = format!("{family}.{path}");
    if let Some((_, name)) = NAMES.iter().find(|(known, _)| *known == short) {
        let mut shown = String::new();
        super::fill(name, args, &mut shown);
        return Some(shown);
    }
    if let Some((flask, brew)) = path.split_once(".effect.") {
        return Some(potion(flask, brew));
    }
    Some(regular(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_like_the_official_ones() {
        for (key, name) in [
            ("item.minecraft.diamond_sword", "Diamond Sword"),
            ("item.minecraft.carrot_on_a_stick", "Carrot on a Stick"),
            ("item.minecraft.oak_chest_boat", "Oak Boat with Chest"),
            ("item.minecraft.bamboo_chest_raft", "Bamboo Raft with Chest"),
            ("item.minecraft.chest_minecart", "Minecart with Chest"),
            ("item.minecraft.music_disc_13", "Music Disc"),
            ("item.minecraft.flow_banner_pattern", "Banner Pattern"),
            ("item.minecraft.cooked_beef", "Steak"),
            ("item.minecraft.potion.effect.water", "Water Bottle"),
            (
                "item.minecraft.potion.effect.swiftness",
                "Potion of Swiftness",
            ),
            (
                "item.minecraft.splash_potion.effect.turtle_master",
                "Splash Potion of the Turtle Master",
            ),
            (
                "item.minecraft.lingering_potion.effect.thick",
                "Thick Lingering Potion",
            ),
            (
                "item.minecraft.tipped_arrow.effect.water",
                "Arrow of Splashing",
            ),
            (
                "block.minecraft.light_blue_candle_cake",
                "Cake with Light Blue Candle",
            ),
            (
                "block.minecraft.potted_lily_of_the_valley",
                "Potted Lily of the Valley",
            ),
            ("entity.minecraft.zombified_piglin", "Zombified Piglin"),
        ] {
            assert_eq!(name_of(key, &[]).as_deref(), Some(name), "{key}");
        }
        let owner = [Arg::Str("Bob".to_owned())];
        let head = name_of("block.minecraft.player_head.named", &owner);
        assert_eq!(head.as_deref(), Some("Bob's Head"));
        assert_eq!(name_of("death.attack.fall", &[]), None);
    }
}
