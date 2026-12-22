import json
import re
import sys
import time
from pathlib import Path

import oracle_items
from oracle_currents import channel, column, fill

PORT = 25586
LENGTH = 60
GROUND = -61
KINDS = {
    "tnt": 'summon tnt {} {{Tags:["o{}"],Motion:[{}],fuse:300s}}',
    "falling_block": 'summon falling_block {} {{Tags:["o{}"],Motion:[{}],Time:1,DropItem:0b,'
                     'BlockState:{{Name:"minecraft:sand"}}}}',
}


def scenes():
    spot = lambda block, height=0: [fill(block, (0, height, 0))]
    wide = lambda block: [fill(block, (-1, 0, -1), (2, 0, 2))]
    basin = [fill("stone", (-1, 0, -1), (3, 3, 3)), fill("air", (0, 0, 0), (2, 3, 2))]
    still, across = (0, 0, 0), (0.06, 0.2, 0.03)
    above = (0.5, 4.3, 0.5)
    return [
        ("nu", [], above, still),
        ("nu_lance", [], (0.5, 2.0, 0.5), (0.3, 0.2, 0.1)),
        ("nu_vite", [], (0.5, 1.0, 0.5), (1.4, 0.3, -0.7)),
        *((block, wide(block), above, across) for block in (
            "slime_block", "red_bed", "honey_block", "soul_sand", "ice", "blue_ice", "farmland", "oak_slab",
            "white_carpet", "powder_snow", "oak_fence", "hopper", "magma_block")),
        ("slime_fixe", wide("slime_block"), above, still),
        ("toile", spot("cobweb", 2), above, still),
        ("toile_lance", spot("cobweb", 2), (0.5, 3.3, 0.5), (0.05, 0, 0.02)),
        ("mur", [fill("stone", (2, 0, -2), (2, 5, 2))], (0.5, 2.0, 0.5), (0.5, 0.2, 0.1)),
        ("coin", [fill("stone", (2, 0, -2), (2, 5, 2)), fill("stone", (-2, 0, 2), (2, 5, 2))],
         (0.5, 2.0, 0.5), (0.5, 0.2, 0.4)),
        ("plafond", [fill("stone", (-1, 3, -1), (2, 3, 2))], (0.5, 1.5, 0.5), (0.05, 0.6, 0)),
        ("miel_cote", [fill("honey_block", (1, 0, 0), (1, 6, 0))], (0.51, 6.0, 0.5), (0.02, 0, 0)),
        ("bassin", basin + [fill("water", (0, 0, 0), (2, 2, 2))], (1.5, 5.0, 1.5), still),
        ("bassin_lance", basin + [fill("water", (0, 0, 0), (2, 2, 2))], (1.5, 1.0, 1.5), (0.2, 0.1, 0.05)),
        ("canal", channel("water", [0, 1, 2, 3, 4, 5, 6, 7]), (0.5, 0.4, 0.5), still),
        ("canal_haut", channel("water", [0, 1, 2, 3, 4, 5, 6, 7]), (2.5, 3.4, 0.5), still),
        ("chute", column("water", [(1, 0)]), (0.5, 4.5, 0.5), still),
        ("lave", channel("lava", [0, 2, 4, 6]), (0.5, 0.95, 0.5), still),
        ("bulles_montantes", basin + [fill("bubble_column[drag=false]", (0, 0, 0), (2, 2, 2))], (1.5, 1.0, 1.5), still),
        ("bulles_descendantes", basin + [fill("bubble_column[drag=true]", (0, 0, 0), (2, 2, 2))], (1.5, 4.0, 1.5), still),
        ("bulles_seules", [fill("bubble_column[drag=false]", (0, 0, 0), (0, 3, 0))], (0.5, 0.3, 0.5), still),
        ("echelle", [fill("stone", (1, 0, 0), (1, 5, 0)), fill("ladder[facing=west]", (0, 0, 0), (0, 5, 0))],
         (0.5, 5.5, 0.5), still),
        ("dans_pierre", spot("stone"), (0.5, 0.3, 0.5), still),
        ("escalier", [fill("oak_stairs", (0, 0, 0))], (0.5, 2.0, 0.9), (0, 0, -0.1)),
    ]


def measure(server, placed):
    for command in ["forceload add -32 -32 223 159", "gamerule spawn_mobs false", "gamerule random_tick_speed 0",
                    "tick freeze", "tick rate 200"]:
        server.send(command)
    time.sleep(5)
    for case in placed:
        for *box, block in case["blocks"]:
            server.send("fill {} {} {} {} {} {} {} strict".format(*box, block))
    time.sleep(1)
    for index, case in enumerate(placed):
        motion = ",".join(f"{value}d" for value in case["velocity"])
        server.send(KINDS[case["kind"]].format(" ".join(map(str, case["pos"])), index, motion))
    ticks = [[] for _ in placed]
    for tick in range(LENGTH + 1):
        if tick:
            server.send("tick step 1")
            time.sleep(0.06)
        for index, case in enumerate(placed):
            server.send(f"data get entity @e[type={case['kind']},tag=o{index},limit=1]")
        server.send(f"say releve {tick}")
        for line in server.until(f"releve {tick}$"):
            tag = re.search(r'Tags: \["o(\d+)"\]', line)
            if tag:
                ticks[int(tag.group(1))].append(
                    [tick, *oracle_items.triple(line, "Pos"), *oracle_items.triple(line, "Motion"),
                     "OnGround: 1b" in line])
    return ticks


def main():
    java, jar, generated, folder, target = sys.argv[1], *map(Path, sys.argv[2:6])
    report = json.loads((generated / "reports" / "blocks.json").read_text(encoding="utf-8"))
    state = oracle_items.state_reader(report)
    oracle_items.PROPERTIES = oracle_items.PROPERTIES.replace(str(oracle_items.PORT), str(PORT))
    placed = []
    for kind in KINDS:
        for name, blocks, pos, velocity in scenes():
            index = len(placed)
            corner = (index % 12 * 16 + 4, GROUND + 1, index // 12 * 16 + 4)
            shift = lambda at: [a + b for a, b in zip(at, corner)]
            boxes = [[*shift(box[:3]), *shift(box[3:6]), box[6]] for box in blocks]
            placed.append({"name": name, "kind": kind, "blocks": boxes, "pos": shift(pos), "velocity": velocity})
    server = oracle_items.Server(java, jar, folder)
    try:
        server.until(r"Done \(")
        measured = measure(server, placed)
    finally:
        server.stop()
    for case, ticks in zip(placed, measured):
        case["blocks"] = [[*box[:6], state(box[6])] for box in case["blocks"]]
        case["ticks"] = ticks
    ground = [[-61, state("grass_block")], [-62, state("dirt")], [-63, state("dirt")], [-64, state("bedrock")]]
    document = {"game_version": "26.3", "ground": ground, "cases": placed}
    target.write_text(json.dumps(document, separators=(",", ":")) + "\n", encoding="utf-8", newline="\n")
    print(f"{target}: {len(placed)} cas")


if __name__ == "__main__":
    main()
