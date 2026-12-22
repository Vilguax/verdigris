import json
import re
import sys
import time
from pathlib import Path

import oracle_items

PORT = 25583
FUEL_BLOCKS = ["furnace", "blast_furnace"]
INPUTS = [("furnace", "furnace_input"), ("blast_furnace", "blast_furnace_input"), ("smoker", "smoker_input")]
LONG = [1, 2, 3, 99, 100, 101, 199, 200, 201]
TOKEN = re.compile(r'\s*(?:"((?:[^"\\]|\\.)*)"|([{}\[\]:,;])|([^\s{}\[\]:,;"]+))')
NUMBER = re.compile(r"-?[0-9.]+(?:E-?[0-9]+)?[bslfd]?$")


def parse_snbt(text):
    tokens = [(m.group(1), m.group(2), m.group(3)) for m in TOKEN.finditer(text)]
    at = 0

    def value():
        nonlocal at
        quoted, mark, word = tokens[at]
        at += 1
        if quoted is not None:
            return quoted
        if word is not None:
            return float(word.rstrip("bslfd")) if NUMBER.match(word) else word
        out = {} if mark == "{" else []
        while tokens[at][1] not in ("}", "]"):
            if mark == "{":
                key = tokens[at][0] or tokens[at][2]
                at += 2
                out[key] = value()
            else:
                out.append(value())
            if tokens[at][1] == ",":
                at += 1
        at += 1
        return out

    return value()


def case(name, block, items, start=(0, 0, 0, 0, 1.0), ticks=(1,), lit=None):
    return {"name": name, "block": block, "items": [list(item) for item in items], "start": list(start),
            "lit": start[0] > 0 if lit is None else lit, "at": list(ticks)}


def handmade():
    iron, coal, posed = (0, "raw_iron", 1), (1, "coal", 2), (0, 0, 0, 200, 1.0)
    out = [
        case("four charbon", "furnace", [iron, coal], posed, LONG),
        case("haut fourneau charbon", "blast_furnace", [iron, coal], posed, LONG),
        case("fumoir porc", "smoker", [(0, "porkchop", 1), coal], posed, LONG),
        case("fumoir sans recette", "smoker", [(0, "cobblestone", 1), coal], posed, (1, 2)),
        case("deux minerais", "furnace", [(0, "raw_iron", 2), coal], (500, 1600, 198, 200, 1.0), (1, 2, 3)),
        case("seau de lave", "furnace", [iron, (1, "lava_bucket", 1)], ticks=(1, 2)),
        case("seau de lave rapide", "blast_furnace", [iron, (1, "lava_bucket", 1)], ticks=(1, 2)),
        case("eponge et seau", "furnace", [(0, "wet_sponge", 1), (1, "bucket", 1)], (500, 1600, 199, 200, 1.0), (1, 2)),
        case("eponge et charbon", "furnace", [(0, "wet_sponge", 1), coal], (500, 1600, 199, 200, 1.0), (1, 2)),
        case("minerai et seau", "furnace", [iron, (1, "bucket", 1)], (500, 1600, 199, 200, 1.0), (1, 2)),
        case("seau seul eteint", "furnace", [iron, (1, "bucket", 1)], (0, 0, 0, 200, 1.0), (1, 2)),
        case("seau seul eteint rapide", "blast_furnace", [iron, (1, "bucket", 1)], (0, 0, 0, 200, 1.0), (1, 2)),
        case("seau seul en cours", "blast_furnace", [iron, (1, "bucket", 1)], (0, 1600, 50, 200, 1.0), (1, 2)),
        case("pierre en combustible", "blast_furnace", [iron, (1, "stone", 1)], (0, 1600, 50, 100, 2.0), (1, 2)),
        case("eteint sans combustible", "furnace", [iron], (0, 1600, 5, 200, 1.0), (1, 2, 3, 4)),
        case("eteint sans entree", "furnace", [coal], (0, 1600, 5, 200, 1.0), (1, 2, 3, 4)),
        case("eteint vide", "furnace", [], (0, 1600, 1, 200, 1.0), (1, 2)),
        case("eteint au dela du total", "furnace", [], (0, 1600, 300, 200, 1.0), (1, 2)),
        case("allume sans entree", "furnace", [coal], (10, 1600, 50, 200, 1.0), (1, 2)),
        case("allume sans recette", "furnace", [(0, "diamond", 1), coal], (10, 1600, 50, 200, 1.0), (1, 2)),
        case("allume sortie pleine", "furnace", [iron, coal, (2, "iron_ingot", 64)], (10, 1600, 50, 200, 1.0), (1, 2)),
        case("allume autre sortie", "furnace", [iron, coal, (2, "gold_ingot", 1)], (10, 1600, 50, 200, 1.0), (1, 2)),
        case("eteint sortie pleine", "furnace", [iron, coal, (2, "iron_ingot", 64)], (0, 1600, 50, 200, 1.0), (1, 2)),
        case("eteint sans recette", "furnace", [(0, "diamond", 1), coal], (0, 1600, 50, 200, 1.0), (1, 2)),
        case("sortie presque pleine", "furnace", [iron, coal, (2, "iron_ingot", 63)], (10, 1600, 199, 200, 1.0), (1, 2)),
        case("dernier tick avec relance", "furnace", [iron, coal], (1, 1600, 50, 200, 1.0), (1, 2)),
        case("dernier tick rapide", "blast_furnace", [iron, coal], (1, 800, 50, 100, 2.0), (1, 2)),
        case("dernier tick sans entree", "furnace", [coal], (1, 1600, 0, 200, 1.0), (1, 2)),
        case("dernier tick sans combustible", "furnace", [iron], (1, 1600, 50, 200, 1.0), (1, 2, 3)),
        case("dernier tick et fin de cuisson", "furnace", [iron], (1, 1600, 199, 200, 1.0), (1, 2)),
        case("avant-dernier tick et fin de cuisson", "furnace", [iron], (2, 1600, 199, 200, 1.0), (1, 2)),
        case("progression au dela du total", "furnace", [iron, coal], (10, 1600, 250, 200, 1.0), (1, 2)),
        case("reprise au total", "blast_furnace", [iron, coal], (0, 1600, 200, 200, 1.0), (1, 2)),
        case("reprise au dela du total", "blast_furnace", [iron, coal], (0, 1600, 250, 200, 1.0), (1, 2)),
        case("reprise sans total", "blast_furnace", [iron, coal], (0, 0, 0, 0, 1.0), (1, 2)),
        case("reprise en cours sans total", "blast_furnace", [iron, coal], (0, 0, 7, 0, 1.0), (1, 2)),
        case("total nul", "furnace", [iron, coal], (10, 1600, 0, 0, 1.0), (1, 2)),
        case("bloc eteint mais chaud", "furnace", [iron, coal], (10, 1600, 0, 200, 1.0), (1, 2), lit=False),
        case("bloc allume mais froid", "furnace", [], (0, 0, 0, 200, 1.0), (1, 2), lit=True),
    ]
    named = '{"minecraft:custom_name":"x"}'
    out.append(case("sortie aux composants differents", "furnace", [iron, coal, (2, "iron_ingot", 1, named)],
                    (10, 1600, 50, 200, 1.0), (1, 2)))
    out.append(case("entree aux composants gardes", "furnace", [(0, "raw_iron", 2, named), coal],
                    (10, 1600, 199, 200, 1.0), (1,)))
    return out


def every_case(crafting, names):
    out = handmade()
    for progress in range(1, 200):
        out.append(case(f"reprise rapide {progress}", "blast_furnace", [(0, "raw_iron", 1), (1, "coal", 1)],
                        (0, 1600, progress, 200, 1.0)))
    for progress in range(1, 100):
        out.append(case(f"reprise lente {progress}", "furnace", [(0, "raw_iron", 1), (1, "coal", 1)],
                        (0, 800, progress, 100, 2.0)))
    for block in FUEL_BLOCKS:
        for fuel in crafting["fuels"]:
            name = names[fuel["item"]]
            out.append(case(f"{block} {name}", block, [(0, "raw_iron", 1), (1, name, 1)]))
    for block, inputs in INPUTS:
        for item in crafting["property_sets"]["minecraft:" + inputs]:
            out.append(case(f"{block} {names[item]}", block, [(0, names[item], 1)], (500, 1600, 199, 200, 1.0)))
    return out


def place(at, entry):
    items = ",".join(f'{{Slot:{item[0]}b,id:"minecraft:{item[1]}",count:{item[2]}'
                     + (f",components:{item[3]}" if len(item) > 3 else "") + "}" for item in entry["items"])
    left, total, progress, duration, speed = entry["start"]
    return (f'setblock {at} minecraft:{entry["block"]}[facing=south,lit={str(entry["lit"]).lower()}]{{Items:[{items}],'
            f"lit_time_remaining:{left},lit_total_time:{total},cooking_time_spent:{progress},"
            f"cooking_total_time:{duration},speed_multiplier:{speed}f}}")


def read_furnaces(server, wanted, label):
    for at, _ in wanted:
        server.send(f"data get block {at}")
        server.send(f"execute if block {at} #minecraft:mineable/pickaxe[lit=true] run say allume {at}")
    server.send(f"say {label}")
    data, lit = {}, set()
    for line in server.until(label + "$", 300):
        found = re.search(r"(-?\d+), (-?\d+), (-?\d+) has the following block data: (.*)", line)
        if found:
            data[" ".join(found.groups()[:3])] = parse_snbt(found.group(4))
        found = re.search(r"allume (-?\d+ -?\d+ -?\d+)$", line.rstrip())
        if found:
            lit.add(found.group(1))
    out = []
    for at, _ in wanted:
        tag = data[at]
        items = [[int(i["Slot"]), i["id"].removeprefix("minecraft:"), int(i["count"])]
                 + ([True] if "components" in i else []) for i in tag.get("Items", [])]
        used = {key.removeprefix("minecraft:"): int(count) for key, count in tag.get("RecipesUsed", {}).items()}
        out.append([int(tag["lit_time_remaining"]), int(tag["lit_total_time"]), int(tag["cooking_time_spent"]),
                    int(tag["cooking_total_time"]), tag["speed_multiplier"], at in lit, sorted(items), used])
    return out


def measure(server, cases):
    for command in ["forceload add -64 -64 63 63", "gamerule spawn_mobs false", "tick freeze"]:
        server.send(command)
    time.sleep(5)
    spots = [(f"{x} -60 {z}", entry) for (x, z), entry in
             zip(((x, z) for x in range(-60, 60, 2) for z in range(-60, 60, 2)), cases)]
    for at, entry in spots:
        server.send(place(at, entry))
        entry["ticks"] = []
    server.send("say pose")
    server.until("pose$", 300)
    now = 0
    for tick in sorted({tick for entry in cases for tick in entry["at"]}):
        server.send(f"tick step {tick - now}")
        time.sleep(0.1 * (tick - now) + 0.3)
        now = tick
        wanted = [spot for spot in spots if tick in spot[1]["at"]]
        for (_, entry), seen in zip(wanted, read_furnaces(server, wanted, f"releve {tick}")):
            entry["ticks"].append([tick, *seen])


def main():
    java, jar, generated, folder, target = sys.argv[1], *map(Path, sys.argv[2:6])
    registry = json.loads((generated / "reports" / "registries.json").read_text(encoding="utf-8"))
    entries = registry["minecraft:item"]["entries"]
    names = {entry["protocol_id"]: name.removeprefix("minecraft:") for name, entry in entries.items()}
    crafting = json.loads(Path("crates/verdigris-protocol/data/26.3/crafting.json").read_text(encoding="utf-8"))
    cases = every_case(crafting, names)
    oracle_items.PROPERTIES = oracle_items.PROPERTIES.replace(str(oracle_items.PORT), str(PORT))
    server = oracle_items.Server(java, jar, folder)
    try:
        server.until(r"Done \(")
        measure(server, cases)
    finally:
        server.stop()
    for entry in cases:
        del entry["at"]
    lines = ",\n".join(json.dumps(entry, separators=(",", ":"), ensure_ascii=False) for entry in cases)
    target.write_text(f'{{"game_version":"26.3","cases":[\n{lines}\n]}}\n', encoding="utf-8", newline="\n")
    print(f"{target}: {len(cases)} cas")


main()
