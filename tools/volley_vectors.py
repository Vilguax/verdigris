import json
import sys
from pathlib import Path


def text(values):
    return " ".join(str(value) for value in values)


def grouped(cells):
    last = {(x, y, z): value for x, y, z, value in cells}
    groups = {}
    for cell, value in last.items():
        groups.setdefault(str(value), []).extend(cell)
    return {value: text(cells) for value, cells in groups.items()}


def blast_record(blast):
    given = blast["entree"]
    left = blast["sante_des_voisins"]
    others = [[one["type"], text([one["x"], one["y"], one["z"]]), left.get(str(rank))]
              for rank, one in enumerate(given["autres"])]
    seeds = [blast["graine_niveau_avant"], blast["graine_niveau_apres"]]
    items = [thing.removeprefix("item ") for thing in blast["objets"]]
    return [given["nappe"], grouped(given["b"]), others, blast["charge"], text(blast["centre"]), seeds,
            text(side for cell in blast["blocs_retires"] for side in cell), items]


def write(path, name, records):
    lines = ",\n".join(json.dumps(record, separators=(",", ":")) for record in records)
    path.write_text(f'{{"{name}":[\n{lines}\n]}}\n', encoding="utf-8", newline="\n")
    print(path.name, len(records), path.stat().st_size)


def main():
    prose, out = Path(sys.argv[1]), Path(sys.argv[2])
    creeper = json.loads((prose / "creature-creeper.json").read_text(encoding="utf-8"))
    write(out / "creature-blasts.json", "blasts", [blast_record(blast) for blast in creeper["explosions"]])


main()
