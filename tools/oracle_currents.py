import json
import re
import sys
import time
from pathlib import Path

import oracle_items

PORT = 25584
LENGTH = 70
GROUND = -61


def fill(block, a, b=None):
    return [*a, *(b or a), block]


def channel(fluid, levels, step=1):
    length = len(levels)
    cells = [fill("stone", (-1, 0, -1), (length, 1, 1)), fill("air", (0, 0, 0), (length - 1, 1, 0))]
    order = levels if step > 0 else levels[::-1]
    return cells + [fill(f"{fluid}[level={level}]", (x, 0, 0)) for x, level in enumerate(order)]


def column(fluid, walls):
    cells = [fill(f"{fluid}[level=8]", (0, 0, 0), (0, 4, 0))]
    return cells + [fill("stone", (x, 0, z), (x, 4, z)) for x, z in walls]


def pool(levels):
    return [fill(f"water[level={level}]", (x, 0, z)) for z, row in enumerate(levels) for x, level in enumerate(row)]


def cases():
    basin = [fill("stone", (-1, 0, -1), (3, 1, 3)), fill("air", (0, 0, 0), (2, 1, 2))]
    spot = lambda block: [fill(block, (0, 0, 0))]
    still, down = (0, 0, 0), (0, -0.2, 0)
    end = [fill("stone", (6, 0, 0), (6, 4, 0))]
    return [
        ("canal", channel("water", [0, 1, 2, 3, 4, 5, 6, 7]), (0.5, 0.4, 0.5), still),
        ("canal_inverse", channel("water", [0, 1, 2, 3, 4, 5, 6, 7], -1), (6.2, 0.9, 0.3), (0.05, 0, 0.1)),
        ("canal_rapide", channel("water", [0, 1, 2, 3, 4, 5, 6, 7]), (4.5, 0.1, 0.5), (-0.4, 0.1, 0)),
        ("canal_faible", channel("water", [5, 6, 7, 7]), (0.5, 0.05, 0.5), still),
        ("diagonale", pool([[x + z for x in range(4)] for z in range(4)]), (0.5, 0.3, 0.6), still),
        ("oblique", pool([[min(7, 2 * x + z) for x in range(3)] for z in range(3)]), (0.9, 0.2, 0.1), still),
        ("contre_courant", channel("water", [0, 1, 2, 3, 3, 2, 1, 0]), (2.6, 0.2, 0.5), (0.1, 0, 0)),
        ("chute_nue", column("water", []), (0.5, 4.5, 0.5), still),
        ("chute_un_mur", column("water", [(1, 0)]), (0.4, 4.5, 0.5), still),
        ("chute_deux_murs", column("water", [(1, 0), (0, 1)]), (0.5, 3.2, 0.4), still),
        ("bord", channel("water", [5, 6, 7])[:-1] + [fill("water[level=8]", (2, -1, 0)), fill("air", (2, 0, 0))],
         (0.5, 0.1, 0.5), still),
        ("deux_couches", basin + [fill("water", (0, 0, 0), (2, 0, 2))]
         + [fill(f"water[level={x + 1}]", (x, 1, 0), (x, 1, 2)) for x in range(3)], (0.4, 1.3, 1.5), still),
        ("dalle_gorgee", [
            fill("stone", (-1, 0, -1), (4, 1, 1)), fill("air", (0, 0, 0), (3, 1, 0)),
            fill("stone_slab[type=bottom,waterlogged=true]", (0, 0, 0)), fill("water[level=1]", (1, 0, 0)),
            fill("water[level=2]", (2, 0, 0)), fill("water[level=3]", (3, 0, 0))], (0.5, 0.6, 0.5), still),
        ("sur_glace", channel("water", [0, 1, 2, 3, 4, 5, 6, 7]) + [fill("ice", (0, -1, 0), (7, -1, 0))],
         (0.5, 0.0, 0.5), still),
        ("panneau", channel("water", [3, 4, 5]) + [fill("oak_wall_hanging_sign", (2, 0, 0))], (1.3, 0.1, 0.5), still),
        ("colonne_montante", [fill("bubble_column[drag=false]", (0, 0, 0), (0, 3, 0))], (0.5, 0.3, 0.5), still),
        ("colonne_descendante", [fill("bubble_column[drag=true]", (0, 0, 0), (0, 3, 0))], (0.5, 3.6, 0.5), still),
        ("lave_canal", channel("lava", [0, 2, 4, 6]), (0.5, 0.95, 0.5), still),
        ("lave_canal_netherite", channel("lava", [0, 2, 4, 6]), (0.5, 0.95, 0.5), still, "netherite_ingot"),
        ("lave_chute_netherite", column("lava", [(1, 0)]), (0.4, 4.5, 0.5), still, "netherite_ingot"),
        ("lave_tombee", basin + [fill("lava", (0, 0, 0), (2, 0, 2))], (1.5, 1.6, 1.5), down),
        ("feu", spot("fire"), (0.5, 0.1, 0.5), still),
        ("feu_tombe", spot("fire"), (0.5, 2.6, 0.5), down),
        ("feu_traverse", spot("fire"), (0.5, 0.7, 0.5), (0.25, 0, 0)),
        ("feu_des_ames", spot("soul_fire"), (0.5, 0.1, 0.5), still),
        ("feu_netherite", spot("fire"), (0.5, 0.1, 0.5), still, "netherite_ingot"),
        ("feu_puis_eau", spot("fire") + [fill("stone", (1, 0, -1), (4, 1, 1)), fill("water", (2, 0, 0), (3, 0, 0)),
                                        fill("air", (1, 0, 0), (1, 1, 0)), fill("air", (2, 1, 0), (3, 1, 0))],
         (0.5, 0.7, 0.5), (0.3, 0.05, 0)),
        ("feu_de_camp", spot("campfire"), (0.5, 0.6, 0.5), still),
        ("magma", [fill("magma_block", (0, -1, 0))], (0.5, 0.1, 0.5), still),
        ("cactus", spot("cactus"), (0.5, 1.2, 0.5), still),
        ("cactus_cote", spot("cactus"), (1.4, 0.0, 0.5), (-0.1, 0, 0)),
        ("chaudron", spot("lava_cauldron"), (0.5, 1.0, 0.5), still),
        ("colonne_basse_murs", column("water", [(1, 0), (0, 1), (-1, 0), (0, -1)]), (0.5, 0.4, 0.5), (0.1, 0.4, 0)),
        ("lave_courant_froid", channel("lava", [4, 6]) + [fill("stone", (0, -1, 0), (1, -1, 0))],
         (0.5, 0.3, 0.5), still, "netherite_ingot"),
        *((f"effleure_{depth}", channel("water", [0, 1, 2]), (1.5, 7 / 9 - depth / 10000, 0.5), still)
          for depth in (12, 20, 28, 31, 32, 36, 41, 42, 50)),
        ("feu_rapide", spot("fire") + end, (-0.4, 0.7, 0.5), (0.9, 0.1, 0)),
        ("feu_franchi", spot("fire") + end, (-0.4, 0.7, 0.5), (1.9, 0.1, 0)),
        ("feu_deux_cases", [fill("fire", (0, 0, 0), (1, 0, 0))], (1.0, 0.1, 0.5), still),
        ("feu_deux_sortes", spot("fire") + [fill("soul_fire", (1, 0, 0))], (1.0, 0.1, 0.5), still),
        ("feu_rapide_eau", spot("fire") + [fill("stone", (1, 0, -1), (6, 1, 1)), fill("air", (1, 0, 0), (5, 1, 0)),
                                          fill("water", (2, 0, 0), (5, 0, 0))], (-0.4, 0.7, 0.5), (0.9, 0.1, 0)),
        ("feu_dans_eau", spot("fire") + [fill("stone", (1, 0, -1), (3, 1, 1)), fill("water", (1, 0, 0), (2, 0, 0)),
                                         fill("air", (1, 1, 0), (2, 1, 0))], (0.6, 0.6, 0.5), (0.9, 0, 0)),
        ("lave_deux_cases", channel("lava", [0, 0]), (1.0, 0.3, 0.5), still),
        ("feu_apres_eau", spot("fire") + [fill("stone", (1, 0, -1), (3, 1, 1)), fill("water", (1, 0, 0), (2, 0, 0)),
                                          fill("air", (1, 1, 0), (2, 1, 0))], (1.6, 0.5, 0.5), (-0.9, 0, 0)),
        ("feu_contre_eau", spot("fire") + [fill("water", (1, 0, 0))], (1.0, 0.5, 0.5), still),
        ("lave_franchie", [fill("lava", (0, 0, 0))] + end,
         (-0.4, 0.5, 0.5), (1.9, 0.1, 0)),
        ("lave_rasee", [fill("lava", (0, 0, 0))], (-0.4, 0.95, 0.5), (0.9, -0.2, 0)),
        ("cactus_deux_cases", [fill("cactus", (0, 0, 0), (1, 0, 0))], (1.0, 1.2, 0.5), still),
        ("cactus_franchi", spot("cactus") + end, (-0.4, 0.95, 0.5), (1.9, 0.1, 0)),
        ("cactus_survole", spot("cactus") + end, (-0.4, 0.95, 0.5), (1.9, -0.2, 0)),
    ]


def number(line, key):
    found = re.search(rf"\b{key}: (-?[\d.]+)", line)
    return float(found.group(1)) if found else 0


def measure(server, placed):
    for command in ["forceload add 0 0 207 95", "gamerule spawn_mobs false", "gamerule random_tick_speed 0",
                    "tick freeze", "tick rate 200"]:
        server.send(command)
    time.sleep(4)
    for index, case in enumerate(placed):
        for *box, block in case["blocks"]:
            server.send("fill {} {} {} {} {} {} {} strict".format(*box, block))
    time.sleep(1)
    for index, case in enumerate(placed):
        motion = ",".join(f"{value}d" for value in case["velocity"])
        position = " ".join(map(str, case["pos"]))
        server.send(f'summon item {position} {{Tags:["o{index}"],PickupDelay:32767s,Motion:[{motion}],'
                    f'Item:{{id:"minecraft:{case["item"]}",count:1}}}}')
    ticks = [[] for _ in placed]
    for tick in range(LENGTH + 1):
        if tick:
            server.send("tick step 1")
            time.sleep(0.06)
        for index in range(len(placed)):
            server.send(f"data get entity @e[type=item,tag=o{index},limit=1]")
        server.send(f"say releve {tick}")
        for line in server.until(f"releve {tick}$"):
            tag = re.search(r'Tags: \["o(\d+)"\]', line)
            if tag:
                ticks[int(tag.group(1))].append(
                    [tick, *oracle_items.triple(line, "Pos"), *oracle_items.triple(line, "Motion"),
                     "OnGround: 1b" in line, number(line, "Fire"), number(line, "Health")])
    return ticks


def main():
    java, jar, generated, folder, target = sys.argv[1], *map(Path, sys.argv[2:6])
    report = json.loads((generated / "reports" / "blocks.json").read_text(encoding="utf-8"))
    state = oracle_items.state_reader(report)
    oracle_items.PROPERTIES = oracle_items.PROPERTIES.replace(str(oracle_items.PORT), str(PORT))
    placed = []
    for index, (name, blocks, pos, velocity, *item) in enumerate(cases()):
        corner = (index % 12 * 16 + 4, GROUND + 1, index // 12 * 16 + 4)
        shift = lambda at: [a + b for a, b in zip(at, corner)]
        boxes = [[*shift(box[:3]), *shift(box[3:6]), box[6]] for box in blocks]
        placed.append({"name": name, "blocks": boxes, "pos": shift(pos), "velocity": velocity,
                       "item": item[0] if item else "stone"})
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
