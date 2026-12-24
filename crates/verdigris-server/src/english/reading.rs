pub(super) const TEXTS: &[(&str, &str)] = &[
    (
        "argument.anchor.invalid",
        "Invalid entity anchor position %s",
    ),
    ("argument.angle.incomplete", "Incomplete (expected 1 angle)"),
    ("argument.block.id.invalid", "Unknown block type '%s'"),
    (
        "argument.block.property.duplicate",
        "Property '%s' can only be set once for block %s",
    ),
    (
        "argument.block.property.invalid",
        "Block %s does not accept '%s' for %s property",
    ),
    (
        "argument.block.property.novalue",
        "Expected value for property '%s' on block %s",
    ),
    (
        "argument.block.property.unclosed",
        "Expected closing ] for block state properties",
    ),
    (
        "argument.block.property.unknown",
        "Block %s does not have property '%s'",
    ),
    (
        "argument.block.tag.disallowed",
        "Tags aren't allowed here; only actual blocks are",
    ),
    ("argument.color.invalid", "Unknown color '%s'"),
    ("argument.component.invalid", "Invalid chat component: %s"),
    (
        "argument.double.big",
        "Double must not be more than %s: found %s",
    ),
    (
        "argument.double.low",
        "Double must not be less than %s: found %s",
    ),
    ("argument.entity.invalid", "Invalid name or UUID"),
    (
        "argument.entity.options.distance.negative",
        "Distance cannot be negative",
    ),
    (
        "argument.entity.options.inapplicable",
        "Option '%s' isn't applicable here",
    ),
    (
        "argument.entity.options.level.negative",
        "Level shouldn't be negative",
    ),
    (
        "argument.entity.options.limit.toosmall",
        "Limit must be at least 1",
    ),
    (
        "argument.entity.options.mode.invalid",
        "Invalid or unknown game mode '%s'",
    ),
    (
        "argument.entity.options.sort.irreversible",
        "Invalid or unknown sort type '%s'",
    ),
    (
        "argument.entity.options.type.invalid",
        "Invalid or unknown entity type '%s'",
    ),
    ("argument.entity.options.unknown", "Unknown option '%s'"),
    (
        "argument.entity.options.unterminated",
        "Expected end of options",
    ),
    (
        "argument.entity.options.valueless",
        "Expected value for option '%s'",
    ),
    ("argument.entity.selector.missing", "Missing selector type"),
    (
        "argument.entity.selector.not_allowed",
        "Selector not allowed",
    ),
    ("argument.enum.invalid", "Invalid value '%s'"),
    (
        "argument.float.big",
        "Float must not be more than %s: found %s",
    ),
    (
        "argument.float.low",
        "Float must not be less than %s: found %s",
    ),
    ("argument.hexcolor.invalid", "Invalid hex color code '%s'"),
    (
        "argument.integer.big",
        "Integer must not be more than %s: found %s",
    ),
    (
        "argument.integer.low",
        "Integer must not be less than %s: found %s",
    ),
    ("argument.literal.incorrect", "Expected literal %s"),
    (
        "argument.long.big",
        "Long must not be more than %s: found %s",
    ),
    (
        "argument.long.low",
        "Long must not be less than %s: found %s",
    ),
    (
        "argument.message.too_long",
        "Chat message was too long (%s > maximum %s characters)",
    ),
    ("argument.nbt.expected.compound", "Expected compound tag"),
    (
        "argument.player.entities",
        "Only players may be affected by this command, but the provided selector includes entities",
    ),
    ("argument.pos.missing.int", "Expected a block position"),
    (
        "argument.pos.mixed",
        "Cannot mix world and local coordinates (everything must either use ^ or not)",
    ),
    (
        "argument.pos.outofbounds",
        "That position is outside the allowed boundaries",
    ),
    (
        "argument.pos.outofworld",
        "That position is out of this world!",
    ),
    ("argument.pos.unloaded", "That position is not loaded"),
    (
        "argument.pos2d.incomplete",
        "Incomplete (expected 2 coordinates)",
    ),
    (
        "argument.pos3d.incomplete",
        "Incomplete (expected 3 coordinates)",
    ),
    ("argument.range.empty", "Expected value or range of values"),
    (
        "argument.range.ints",
        "Only whole numbers are allowed; not decimals",
    ),
    ("argument.range.swapped", "Min cannot be bigger than max"),
    (
        "argument.resource.not_found",
        "Can't find element '%s' of type '%s'",
    ),
    (
        "argument.resource_tag.not_found",
        "Can't find tag '%s' of type '%s'",
    ),
    (
        "argument.resource_or_id.no_such_element",
        "Can't find element '%s' in registry '%s'",
    ),
    (
        "argument.rotation.incomplete",
        "Incomplete (expected 2 coordinates)",
    ),
    (
        "argument.scoreboardDisplaySlot.invalid",
        "Unknown display slot '%s'",
    ),
    (
        "argument.time.invalid_tick_count",
        "The tick count must be non-negative",
    ),
    ("argument.time.invalid_unit", "Invalid unit"),
    (
        "argument.time.tick_count_too_low",
        "The tick count must not be less than %s: found %s",
    ),
    ("argument.uuid.invalid", "Invalid UUID"),
    ("arguments.block.tag.unknown", "Unknown block tag '%s'"),
    (
        "arguments.item.component.expected",
        "Expected item component",
    ),
    (
        "arguments.item.component.malformed",
        "Malformed '%s' component: '%s'",
    ),
    (
        "arguments.item.component.repeated",
        "Item component '%s' was repeated, but only one value can be specified",
    ),
    (
        "arguments.item.component.unknown",
        "Unknown item component '%s'",
    ),
    ("arguments.item.malformed", "Malformed item: '%s'"),
    (
        "arguments.item.predicate.malformed",
        "Malformed '%s' predicate: '%s'",
    ),
    ("arguments.item.tag.unknown", "Unknown item tag '%s'"),
    ("arguments.nbtpath.node.invalid", "Invalid NBT path element"),
    (
        "arguments.nbtpath.too_deep",
        "Resulting NBT too deeply nested",
    ),
    ("arguments.operation.invalid", "Invalid operation"),
    (
        "arguments.swizzle.invalid",
        "Invalid swizzle: expected combination of 'x', 'y' and 'z'",
    ),
    ("command.exception", "Could not parse command: %s"),
    (
        "command.expected.separator",
        "Expected whitespace to end one argument, but found trailing data",
    ),
    ("parsing.bool.expected", "Expected boolean"),
    (
        "parsing.bool.invalid",
        "Invalid boolean: expected 'true' or 'false' but found '%s'",
    ),
    ("parsing.double.expected", "Expected double"),
    ("parsing.double.invalid", "Invalid double '%s'"),
    ("parsing.expected", "Expected '%s'"),
    ("parsing.float.expected", "Expected float"),
    ("parsing.float.invalid", "Invalid float '%s'"),
    ("parsing.int.expected", "Expected integer"),
    ("parsing.int.invalid", "Invalid integer '%s'"),
    ("parsing.long.expected", "Expected long"),
    ("parsing.long.invalid", "Invalid long '%s'"),
    (
        "parsing.quote.escape",
        "Invalid escape sequence '\\%s' in quoted string",
    ),
    ("parsing.quote.expected.end", "Unclosed quoted string"),
    (
        "parsing.quote.expected.start",
        "Expected quote to start a string",
    ),
    (
        "slot.only_single_allowed",
        "Only single slots allowed: got '%s'",
    ),
    ("slot.unknown", "Unknown slot '%s'"),
    ("snbt.parser.empty_key", "Key cannot be empty"),
    (
        "snbt.parser.expected_binary_numeral",
        "Expected a binary number",
    ),
    (
        "snbt.parser.expected_decimal_numeral",
        "Expected a decimal number",
    ),
    (
        "snbt.parser.expected_float_type",
        "Expected a floating point number",
    ),
    (
        "snbt.parser.expected_hex_escape",
        "Expected a character literal of length %s",
    ),
    (
        "snbt.parser.expected_hex_numeral",
        "Expected a hexadecimal number",
    ),
    (
        "snbt.parser.expected_integer_type",
        "Expected an integer number",
    ),
    (
        "snbt.parser.expected_non_negative_number",
        "Expected a non-negative number",
    ),
    (
        "snbt.parser.expected_number_or_boolean",
        "Expected a number or a boolean",
    ),
    (
        "snbt.parser.expected_string_uuid",
        "Expected a string representing a valid UUID",
    ),
    (
        "snbt.parser.expected_unquoted_string",
        "Expected a valid unquoted string",
    ),
    (
        "snbt.parser.infinity_not_allowed",
        "Non-finite numbers are not allowed",
    ),
    (
        "snbt.parser.invalid_array_element_type",
        "Invalid array element type",
    ),
    (
        "snbt.parser.invalid_character_name",
        "Invalid Unicode character name",
    ),
    (
        "snbt.parser.invalid_codepoint",
        "Invalid Unicode character value: %s",
    ),
    (
        "snbt.parser.invalid_string_contents",
        "Invalid string contents",
    ),
    (
        "snbt.parser.invalid_unquoted_start",
        "Unquoted strings can't start with digits 0-9, + or -",
    ),
    (
        "snbt.parser.leading_zero_not_allowed",
        "Decimal numbers can't start with 0",
    ),
    ("snbt.parser.no_such_operation", "No such operation: %s"),
    (
        "snbt.parser.number_parse_failure",
        "Failed to parse number: %s",
    ),
    (
        "snbt.parser.undescore_not_allowed",
        "Underscore characters are not allowed at the start or end of a number",
    ),
];
