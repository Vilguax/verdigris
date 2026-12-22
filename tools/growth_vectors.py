import json
import re
import sys
from pathlib import Path

CELL = re.compile(r"(-?\d+),(-?\d+),(-?\d+),(.*)")
DOUBLE = "double"


def cell(text):
    x, y, z, state = CELL.fullmatch(text).groups()
    return (int(x), int(y), int(z)), state


def grow(cells, corner, end, axis):
    while True:
        spans = [range(corner[i], end[i] + 1) for i in range(3)]
        spans[axis] = range(end[axis] + 1, end[axis] + 2)
        face = {(x, y, z) for x in spans[0] for y in spans[1] for z in spans[2]}
        if not face <= cells:
            return
        end[axis] += 1


def boxes(cells):
    found = []
    while cells:
        corner = min(cells, key=lambda at: (at[1], at[2], at[0]))
        end = list(corner)
        for axis in (0, 2, 1):
            grow(cells, corner, end, axis)
        cells -= {
            (x, y, z)
            for x in range(corner[0], end[0] + 1)
            for y in range(corner[1], end[1] + 1)
            for z in range(corner[2], end[2] + 1)
        }
        found.append([*corner] if list(corner) == end else [*corner, *end])
    return found


def steps(vector):
    log = vector["journal"]
    doubles = sum(entry.startswith(DOUBLE) for entry in log)
    return vector["nb_tirages"] + doubles


def compact(vector):
    placed = {}
    for text in vector["blocs"]:
        at, state = cell(text)
        placed[at] = state
    states = {}
    for at, state in placed.items():
        states.setdefault(state, set()).add(at)
    kept = {
        "family": vector["famille"].removeprefix("divers: "),
        "action": vector["action"],
        "pos": vector["pos"],
        "seed": vector["graine"],
        "blocks": {state: boxes(cells) for state, cells in states.items()},
        "light": [
            vector["lumiere_brute"],
            vector["lumiere_brute_dessus"],
            vector["lumiere_bloc"],
        ],
        "steps": steps(vector),
        "diff": vector["diff"],
    }
    if vector["nb_tirages"] > len(vector["journal"]):
        kept["cut_log"] = True
    renamed = {
        "retour": "accepted",
        "diff_tronquee": "cut_diff",
        "mob": "faller",
        "d": "fall",
        "pluie": "rain",
        "assombrissement": "darkness",
        "pose": "put",
        "face": "face",
        "objets": "drops",
    }
    for source, target in renamed.items():
        if source in vector:
            kept[target] = vector[source]
    return kept


def main(source, target):
    vectors = json.loads(Path(source).read_text(encoding="utf-8"))["vecteurs"]
    lines = [json.dumps(compact(vector), separators=(",", ":")) for vector in vectors]
    text = "[\n" + ",\n".join(lines) + "\n]\n"
    Path(target).write_text(text, encoding="utf-8", newline="\n")
    print(len(lines), "vecteurs,", len(text), "octets")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
