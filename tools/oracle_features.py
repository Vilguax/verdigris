import calendar
import json
import shutil
import struct
import subprocess
import sys
import time
import zlib
from array import array
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from oracle import GAME_VERSION, HEIGHT, MIN_Y, PACK_FORMAT, SEED, TERRAIN_ONLY, palette_name, region_chunks

DATA = Path(__file__).resolve().parent.parent / "crates/verdigris-protocol/data/26.3"
TARGET_RING = 3
NEVER = [{"type": "minecraft:count", "count": 0}]
PROPERTIES = """level-seed={seed}
generate-structures=false
online-mode=false
white-list=false
server-ip=127.0.0.1
server-port={port}
view-distance=2
simulation-distance=2
max-players=1
pause-when-empty-seconds=-1
"""


def data(name):
    return json.loads((DATA / name).read_text(encoding="utf-8"))


def key(name):
    return name if ":" in name else f"minecraft:{name}"


def children(node):
    kind = node["type"].split(":")[-1]
    if kind in ("sequence", "overlay", "simple_random_selector"):
        return node["features"]
    if kind == "weighted_random_selector":
        return [e["data"] for e in node["features"]]
    if kind == "random_boolean_selector":
        return [node["feature_true"], node["feature_false"]]
    if kind == "random_selector":
        return [node["default"]] + [e["feature"] for e in node["features"]]
    return []


def leaves_and_refs(doc, name):
    leaves, refs, todo = set(), set(), [name]
    while todo:
        node = todo.pop()
        if isinstance(node, str):
            refs.add(key(node))
            node = doc["placed_feature"][key(node)]
        feature = node["feature"]
        feature = doc["feature"][key(feature)] if isinstance(feature, str) else feature
        nested = children(feature)
        todo.extend(nested)
        if not nested:
            leaves.add(feature["type"].split(":")[-1])
    return leaves, refs


def overworld_placed(doc):
    biomes = {e[0] for e in data("worldgen.json")["biome_parameters"]["entries"]["minecraft:overworld"]}
    return sorted({key(p) for b in biomes for step in doc["biome_features"][b] for p in step})


def select(kinds):
    doc = data("features.json")
    return [n for n in overworld_placed(doc) if leaves_and_refs(doc, n)[0] <= set(kinds)]


def datapack(out, enabled):
    doc = data("features.json")
    kept = {r for n in enabled for r in leaves_and_refs(doc, key(n))[1]}
    root = Path(out)
    folder = root / "data/minecraft/worldgen/placed_feature"
    folder.mkdir(parents=True, exist_ok=True)
    for name, body in doc["placed_feature"].items():
        if name not in kept:
            path = folder / f"{name.split(':')[1]}.json"
            path.write_text(json.dumps(dict(body, placement=NEVER), indent=1), encoding="utf-8")
    meta = {"pack": {"description": "Verdigris oracle features",
                     "min_format": PACK_FORMAT, "max_format": PACK_FORMAT}}
    (root / "pack.mcmeta").write_text(json.dumps(meta, indent=2), encoding="utf-8")


def say(server, line):
    server.stdin.write(line + "\n")
    server.stdin.flush()


def wait(server, log, text, limit=900):
    start = time.time()
    while text not in log.read_text(encoding="utf-8", errors="replace"):
        if server.poll() is not None or time.time() - start > limit:
            raise SystemExit(f"serveur arrete ou trop lent, voir {log}")
        time.sleep(0.5)


def world(server_jar, java, folder, enabled, centers, port=25599):
    root = Path(folder).resolve()
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True)
    datapack(root / "world/datapacks/oracle", enabled)
    (root / "eula.txt").write_text("eula=true\n", encoding="utf-8")
    (root / "server.properties").write_text(PROPERTIES.format(seed=SEED, port=port), encoding="utf-8")
    (root / "features.json").write_text(json.dumps(enabled), encoding="utf-8")
    log = root / "console.log"
    with log.open("w", encoding="utf-8") as sink:
        server = subprocess.Popen(
            [java, "-Xmx4G", "-jar", str(Path(server_jar).resolve()), "nogui", "--jfrProfile"],
            cwd=root, stdin=subprocess.PIPE, stdout=sink, stderr=subprocess.STDOUT, text=True)
        try:
            wait(server, log, "Done (")
            say(server, "tick freeze")
            for cx, cz in centers:
                say(server, f"forceload add {cx * 16} {cz * 16}")
            for i, (cx, cz) in enumerate(centers):
                while f"zone {i} prete" not in log.read_text(encoding="utf-8", errors="replace"):
                    if server.poll() is not None:
                        raise SystemExit(f"serveur arrete, voir {log}")
                    say(server, f"execute if loaded {cx * 16} 0 {cz * 16} run say zone {i} prete")
                    time.sleep(1)
            time.sleep(5)
            say(server, "save-all flush")
            wait(server, log, "Saved the game")
            say(server, "stop")
            server.wait(timeout=300)
        finally:
            if server.poll() is None:
                server.kill()


def state_ids():
    table = {}
    for block in data("blocks.json")["blocks"]:
        table[block["name"]] = (block["first_state"], block["default_state"], block.get("properties") or [])
    return table


def state_id(entry, table):
    first, default, properties = table[palette_name(entry)]
    props = {} if isinstance(entry, str) else entry.get("Properties", entry.get("properties", {}))
    if not props:
        return default
    index, rest, stride = 0, default - first, 1
    for p in properties:
        stride *= len(p["values"])
    for p in properties:
        stride //= len(p["values"])
        value = props.get(p["name"])
        index += stride * (p["values"].index(value) if value is not None else rest // stride % len(p["values"]))
    return first + index


def states_of(chunk, table):
    cells = array("H", bytes(2 * HEIGHT * 256))
    for sec in chunk["sections"]:
        base = (sec["Y"] * 16 - MIN_Y) * 256
        if "block_states" not in sec or not 0 <= base < len(cells):
            continue
        pal = [state_id(e, table) for e in sec["block_states"]["palette"]]
        if len(pal) == 1:
            cells[base:base + 4096] = array("H", pal * 4096)
            continue
        bits = max(4, (len(pal) - 1).bit_length())
        mask, shifts = (1 << bits) - 1, range(0, 64 // bits * bits, bits)
        ids = [pal[long >> s & mask] for long in sec["block_states"]["data"] for s in shifts]
        cells[base:base + 4096] = array("H", ids[:4096])
    return cells


def chunks_at(folder, wanted, table):
    found = {}
    regions = Path(folder) / "world/dimensions/minecraft/overworld/region"
    for rx, rz in sorted({(x >> 5, z >> 5) for x, z in wanted}):
        for c in region_chunks(regions / f"r.{rx}.{rz}.mca"):
            place = (c["xPos"], c["zPos"])
            if place in wanted and c["Status"] in TERRAIN_ONLY:
                found[place] = states_of(c, table)
    if missing := sorted(set(wanted) - set(found)):
        raise SystemExit(f"chunks absents ou simules dans {folder}: {missing}")
    return found


def nanoseconds(run):
    day, rest = run["startTime"].split("T")
    clock, fraction = rest[:8], rest[8:].lstrip(".").split("+")[0].split("-")[0].rstrip("Z")
    seconds = calendar.timegm(time.strptime(f"{day} {clock}", "%Y-%m-%d %H:%M:%S"))
    start = seconds * 10**9 + int(fraction.ljust(9, "0"))
    return start, start + round(float(run["duration"][2:-1]) * 1e9)


def around(place):
    return [(place[0] + dx, place[1] + dz) for dz in (-1, 0, 1) for dx in (-1, 0, 1)]


def decorated_order(events):
    doc = json.loads(Path(events).read_text(encoding="utf-8"))
    starts, lit = {}, {}
    for run in (e["values"] for e in doc["recording"]["events"]):
        place = (run["chunkPosX"], run["chunkPosZ"])
        if run["level"] == "minecraft:overworld" and run["status"] == "minecraft:features":
            starts[place] = nanoseconds(run)[0]
        elif run["level"] == "minecraft:overworld" and run["status"] == "minecraft:initialize_light":
            lit[place] = nanoseconds(run)[1]
    never = max(starts.values(), default=0) + 1
    order = []
    for place, start in sorted(starts.items(), key=lambda item: item[1]):
        bright = [all(lit.get(q, never) > start for q in around(p)) for p in around(place)]
        order.append((*place, sum(1 << i for i, b in enumerate(bright) if b)))
    return order


def ring(center, radius):
    cx, cz = center
    span = range(-radius, radius + 1)
    return [(cx + dx, cz + dz) for dz in span for dx in span if max(abs(dx), abs(dz)) == radius]


def export(bare, folder, out_dir, centers):
    table = state_ids()
    order = decorated_order(Path(folder) / "gen.json")
    wanted = {c for center in centers for c in ring(center, TARGET_RING)}
    before, after = chunks_at(bare, wanted, table), chunks_at(folder, wanted, table)
    zones, changes = [], bytearray()
    for cx, cz in centers:
        targets = []
        for place in ring((cx, cz), TARGET_RING):
            old, new = before[place], after[place]
            diff = [i for i in range(len(new)) if old[i] != new[i]]
            for i in diff:
                changes += struct.pack("<IH", i, new[i])
            targets.append({"x": place[0], "z": place[1], "crc32": zlib.crc32(new.tobytes()), "changes": len(diff)})
        near = [step for step in order if max(abs(step[0] - cx), abs(step[1] - cz)) <= TARGET_RING + 1]
        zones.append({"center": [cx, cz], "order": near, "chunks": targets})
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    enabled = json.loads((Path(folder) / "features.json").read_text(encoding="utf-8"))
    index = {"format": 1, "game_version": GAME_VERSION, "seed": SEED, "min_y": MIN_Y, "height": HEIGHT,
             "index": "(y - min_y) * 256 + z * 16 + x",
             "value": "identifiant d'etat u16 ; changes.bin : (index u32, etat u16) par chunk, ordre des zones",
             "order": "decorations du serveur : [x, z, masque], bit (dz + 1) * 3 + dx + 1 du masque si aucun chunk "
                      "autour de (x + dx, z + dz) n'a passe initialize_light : la luminosite y vaut 15 au lieu de 0",
             "enabled_placed_features": enabled, "zones": zones}
    text = json.dumps(index, separators=(",", ":")).replace('{"center"', '\n{"center"')
    (out / "index.json").write_text(text + "\n", encoding="utf-8")
    (out / "changes.bin").write_bytes(zlib.compress(bytes(changes), 9))
    print(f"{len(zones)} zones, {len(changes) // 6} cases modifiees vers {out}")


def centers_of(args):
    return [tuple(int(v) for v in a.split(",")) for a in args]


def main(args):
    if len(args) >= 2 and args[0] == "choix":
        print("\n".join(select(args[1:])))
    elif len(args) >= 6 and args[0] == "monde":
        kinds, names = [], []
        for item in filter(None, args[4].split(",")):
            (kinds if item.startswith("@") else names).append(item.lstrip("@"))
        enabled = sorted({key(n) for n in names} | set(select(kinds) if kinds else []))
        world(args[1], args[2], args[3], enabled, centers_of(args[5:]))
    elif len(args) >= 5 and args[0] == "export":
        export(args[1], args[2], args[3], centers_of(args[4:]))
    else:
        raise SystemExit(
            "usage: oracle_features.py choix <type de feature ...>\n"
            "       oracle_features.py monde <server.jar> <java> <dossier> <placed features ou @types, virgules> <cx,cz ...>\n"
            "       jfr print --json --events minecraft.ChunkGeneration <dossier>/debug/*.jfr > <dossier>/gen.json\n"
            "       oracle_features.py export <dossier sans feature> <dossier> <sortie> <cx,cz ...>")


if __name__ == "__main__":
    main(sys.argv[1:])
