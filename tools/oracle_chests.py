import json
import random
import shutil
import sys
from pathlib import Path

import oracle_items
from oracle import PACK_FORMAT, region_chunks

PORT = 25584
GROUND = -60
EDGE = 128
REACH = EDGE // 2 + 16
BATCH = 4000
PLAINS = "minecraft:plains"
CAVES = "minecraft:sulfur_caves"
CAVE_TABLE = "chests/abandoned_mineshaft"
CAVE_LAYER = 16
HANDMADE = [1, 2, 3, -1, 42, 2**31, -2**63, 2**63 - 1]


def every_case(tables, usual, dungeon):
    draw = random.Random(20261222)
    out = []
    for name in tables:
        count = dungeon if name == "chests/simple_dungeon" else usual
        seeds = HANDMADE + [draw.getrandbits(64) - 2**63 for _ in range(count)]
        out += [(name, seed, PLAINS) for seed in seeds]
        if name == CAVE_TABLE:
            out += [(name, seed, CAVES) for seed in seeds]
    return out


def spot(index, biome):
    z, x = divmod(index, EDGE)
    return x - EDGE // 2, GROUND + (CAVE_LAYER if biome == CAVES else 0), z - EDGE // 2


def caves():
    low, high = GROUND + CAVE_LAYER - 8, GROUND + CAVE_LAYER + 7
    return [f"fillbiome {x} {low} {z} {x + 15} {high} {z + 15} {CAVES}"
            for x in range(-REACH, REACH, 16) for z in range(-REACH, REACH, 16)]


def datapack(root, cases):
    functions = root / "data/oracle/function"
    functions.mkdir(parents=True)
    meta = {"pack": {"description": "coffres", "min_format": PACK_FORMAT, "max_format": PACK_FORMAT}}
    (root / "pack.mcmeta").write_text(json.dumps(meta), encoding="utf-8")
    (functions / "grottes.mcfunction").write_text("\n".join(caves()) + "\n", encoding="utf-8")
    batches = 0
    for start in range(0, len(cases), BATCH):
        lines = []
        for index in range(start, min(start + BATCH, len(cases))):
            name, seed, biome = cases[index]
            at = "{} {} {}".format(*spot(index, biome))
            lines.append(f'setblock {at} minecraft:chest{{LootTable:"minecraft:{name}",LootTableSeed:{seed}L}}')
            lines.append(f"execute if items block {at} container.* minecraft:stone")
        (functions / f"lot{batches}.mcfunction").write_text("\n".join(lines) + "\n", encoding="utf-8")
        batches += 1
    return batches


def filled(world):
    out = {}
    for region in world.rglob("region/*.mca"):
        for chunk in region_chunks(region):
            for entity in chunk.get("block_entities", []):
                if entity["id"] == "minecraft:chest":
                    out[(entity["x"], entity["y"], entity["z"])] = entity
    return out


def slot(item):
    out = [item["Slot"], item["id"].removeprefix("minecraft:"), item.get("count", 1)]
    return out + [item["components"]] if item.get("components") else out


def main():
    java, jar, generated, folder, target = sys.argv[1], *map(Path, sys.argv[2:6])
    usual, dungeon = map(int, sys.argv[6:8])
    root = generated / "data/minecraft/loot_table"
    tables = sorted(path.relative_to(root).with_suffix("").as_posix() for path in (root / "chests").rglob("*.json"))
    cases = every_case(tables, usual, dungeon)
    shutil.rmtree(folder / "world", ignore_errors=True)
    oracle_items.PROPERTIES = oracle_items.PROPERTIES.replace(str(oracle_items.PORT), str(PORT))
    server = oracle_items.Server(java, jar, folder)
    try:
        server.until(r"Done \(")
        batches = datapack(folder / "world/datapacks/oracle", cases)
        for command in [f"forceload add {-REACH} {-REACH} {REACH - 1} {REACH - 1}", "tick freeze", "reload",
                        "function oracle:grottes"]:
            server.send(command)
        for batch in range(batches):
            server.send(f"function oracle:lot{batch}")
            server.send(f"say lot {batch} pose")
            for line in server.until(f"lot {batch} pose$", 600):
                print(line, end="")
        server.send("save-all flush")
        server.until("Saved the game", 600)
    finally:
        server.stop()
    chests = filled(folder / "world")
    lines = []
    for index, (name, seed, biome) in enumerate(cases):
        entity = chests[spot(index, biome)]
        if "LootTable" in entity:
            raise SystemExit(f"coffre {index} jamais ouvert")
        items = sorted(map(slot, entity.get("Items", [])), key=lambda item: item[0])
        case = [tables.index(name), seed, items] + ([biome] if biome != PLAINS else [])
        lines.append(json.dumps(case, separators=(",", ":"), ensure_ascii=False))
    names = json.dumps(tables, separators=(",", ":"))
    target.write_text(f'{{"game_version":"26.3","tables":{names},"cases":[\n' + ",\n".join(lines) + "\n]}\n",
                      encoding="utf-8", newline="\n")
    print(f"{target}: {len(cases)} coffres")


main()
