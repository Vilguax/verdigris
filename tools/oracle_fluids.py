import json
import random
import re
import sys
import time
from pathlib import Path

import oracle_items
from oracle import region_chunks
from oracle_features import state_ids, states_of

PORT = 25583
SEED = 26
SIDE = 12
SIZE = (8, 7, 8)
FLOOR = -50
SNAPSHOTS = [5, 10, 15, 20, 25, 30, 35, 45, 60, 65, 90, 120, 125, 130, 140, 150, 180, 200, 205, 210, 225, 240, 270, 330]
EDIT_TICKS = [0, 120, 200]
INERT = [
    "stone", "stone", "stone", "stone", "glass", "enchanting_table", "end_portal_frame", "honey_block", "soul_soil",
    "blue_ice", "soul_sand", "magma_block", "cobweb", "flower_pot", "powder_snow", "heavy_core", "barrier",
    "light[level=0]", "light[level=0,waterlogged=true]", "copper_grate", "copper_grate[waterlogged=true]",
    "water", "lava", "water[level=8]", "water[level=3]", "lava[level=2]", "lava[level=8]"]
STAIRS = [f"stone_stairs[facing={f},half={h},waterlogged={w}]"
          for f in ("north", "south", "west", "east") for h in ("top", "bottom") for w in ("true", "false")]
SLABS = [f"stone_slab[type={t},waterlogged={w}]" for t in ("top", "bottom") for w in ("true", "false")]
SLABS.append("stone_slab[type=double]")
TRAPDOORS = [f"oak_trapdoor[facing={f},half={h},open={o},waterlogged={w}]"
             for f in ("north", "south", "west", "east") for h in ("top", "bottom") for o in ("true", "false")
             for w in ("true", "false")]


def cells():
    return [(x, y, z) for y in range(SIZE[1]) for z in range(SIZE[2]) for x in range(SIZE[0])]


def draw(rng, density):
    if rng.random() >= density:
        return None
    return rng.choice(rng.choices([INERT, STAIRS, SLABS, TRAPDOORS], [10, 3, 2, 3])[0])


def arena(rng, index):
    corner = (index % SIDE * 16 + rng.choice([4, 10]), FLOOR, index // SIDE * 16 + rng.choice([4, 10]))
    density = rng.choice([0.08, 0.2, 0.35, 0.5])
    blocks = {}
    for x, y, z in cells():
        block = "stone" if y == 0 and rng.random() < 0.75 else draw(rng, density if y < 5 else density / 3)
        beside = [blocks.get((x - 1, y, z), ""), blocks.get((x, y, z - 1), "")]
        if block and not ("stairs" in block and any("stairs" in other for other in beside)):
            blocks[x, y, z] = block
    edits = []
    empty = [at for at in cells() if at not in blocks and at[1] >= 2]
    for at in rng.sample(empty, min(len(empty), rng.randint(1, 3))):
        edits.append([0, *at, "water" if rng.random() < 0.6 else "lava"])
    for tick in EDIT_TICKS[1:]:
        gone = rng.choice(edits)[1:4] if rng.random() < 0.6 else rng.choice(cells())
        edits.append([tick, *gone, rng.choice(["air", "air", "stone", "water", "lava"])])
    return corner, blocks, edits


def gametime(server):
    server.send("time query gametime")
    return int(re.search(r"(\d+)\D*$", server.until(r"game ?time.*\d+|time is \d+")[-1]).group(1))


def advance(server, ticks):
    goal = gametime(server) + ticks
    server.send(f"tick step {ticks}")
    while gametime(server) < goal:
        time.sleep(0.02)


def snapshot(server, folder, arenas, table):
    server.send("save-all flush")
    server.until(r"Saved the game")
    region = folder / "world/dimensions/minecraft/overworld/region/r.0.0.mca"
    chunks = {(c["xPos"], c["zPos"]): states_of(c, table) for c in region_chunks(region)
              if c["xPos"] <= SIDE and c["zPos"] <= SIDE}
    found = []
    for corner, _, _ in arenas:
        states = []
        for x, y, z in cells():
            x, y, z = corner[0] + x, corner[1] + y + 64, corner[2] + z
            states.append(chunks[x >> 4, z >> 4][y * 256 + (z & 15) * 16 + (x & 15)])
        found.append(states)
    return found


def place(server, corner, at, block, mode=""):
    server.send("setblock {} {} {} {} {}".format(*(c + d for c, d in zip(corner, at)), block, mode).rstrip())


def prepare(server, arenas):
    last = SIDE * 16 + 15
    for command in ["gamerule random_tick_speed 0", "gamerule spawn_mobs false", "tick freeze", "tick rate 400",
                    f"forceload add 0 0 {last} {last}"]:
        server.send(command)
    time.sleep(5)
    for corner, blocks, _ in arenas:
        low = [c - 1 for c in corner]
        high = [corner[0] + SIZE[0], corner[1] + SIZE[1] - 1, corner[2] + SIZE[2]]
        server.send("fill {} {} {} {} {} {} stone strict".format(*low, *high))
        inner = [c + d - 1 for c, d in zip(corner, SIZE)]
        server.send("fill {} {} {} {} {} {} air strict".format(*corner, *inner))
        for at, block in blocks.items():
            place(server, corner, at, block, "strict")


def packed(states):
    runs = []
    for state in states:
        if runs and runs[-2] == state:
            runs[-1] += 1
        else:
            runs += [state, 1]
    return runs


def main():
    java, jar, folder, target = sys.argv[1], *map(Path, sys.argv[2:5])
    rng = random.Random(SEED)
    arenas = [arena(rng, index) for index in range(SIDE * SIDE)]
    table = state_ids()
    oracle_items.PROPERTIES = oracle_items.PROPERTIES.replace(str(oracle_items.PORT), str(PORT))
    server = oracle_items.Server(java, jar, folder)
    try:
        server.until(r"Done \(")
        prepare(server, arenas)
        seen = [snapshot(server, folder, arenas, table)]
        now = 0
        for tick in sorted({*SNAPSHOTS, *EDIT_TICKS}):
            if tick > now:
                advance(server, tick - now)
                now = tick
                seen.append(snapshot(server, folder, arenas, table))
            for corner, _, edits in arenas:
                for when, *at, block in edits:
                    if when == tick:
                        place(server, corner, at, block)
    finally:
        server.stop()
    out = []
    for index, (corner, _, edits) in enumerate(arenas):
        history = [states[index] for states in seen]
        changes = [[value for i, (a, b) in enumerate(zip(before, after)) if a != b for value in (i, b)]
                   for before, after in zip(history, history[1:])]
        edits = [[*edit[:4], table["minecraft:" + edit[4]][1]] for edit in edits]
        out.append({"corner": corner, "cells": packed(history[0]), "edits": edits, "changes": changes})
    document = {"game_version": "26.3", "size": SIZE, "snapshots": SNAPSHOTS, "arenas": out}
    target.write_text(json.dumps(document, separators=(",", ":")) + "\n", encoding="utf-8", newline="\n")
    print(f"{target}: {len(out)} arenes, {sum(len(c) // 2 for a in out for c in a['changes'])} changements")


if __name__ == "__main__":
    main()
