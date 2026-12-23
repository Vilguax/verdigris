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


STEPS = {"float": 1, "double": 2, "int": 1}


def draws(events):
    return sum(STEPS[event.split("(")[0]] for event in events)


def tick_record(line):
    state, _, happened = line.partition(" | ")
    events = [event for event in happened.split(" ; ") if event]
    hits = [event.split() for event in events if event.startswith("coup ")]
    drawn = draws(event for event in events if not event.startswith("coup "))
    record = [state]
    if events:
        record += [drawn, text(f"{rank}:{amount}" for _, rank, _, amount in hits)]
    return record


def thrown(scene):
    if "rot" in scene:
        shooter = scene["tireur"]
        turned = [shooter["yaw"], shooter["pit"], *scene["rot"]]
        drift = [shooter.get(key, 0.0) for key in ("vx", "vy", "vz")]
        return ["look", text(turned), text(drift), shooter.get("sol", False)]
    if "dir" in scene:
        return ["toward", text(scene["dir"])]
    return ["velocity", text(scene["v"])]


def flight_record(flight):
    scene = flight["scene"]
    shooter = scene.get("tireur")
    weapon = scene.get("arme", {})
    flags = ("ok", "eff")
    targets = [[text([one["x"], one["y"], one["z"]]), *(one[flag] for flag in flags)]
               for one in scene.get("cibles", [])]
    return {
        "from": text([scene["x"], scene["y"], scene["z"]]),
        "seed": scene["graine"],
        "shooter": shooter and text([shooter["x"], shooter["y"], shooter["z"]]),
        "thrown": thrown(scene),
        "critical": scene.get("crit", False),
        "weapon": [weapon.get("objet"), weapon.get("ench", {})],
        "targets": targets,
        "blocks": {state: cells.replace(",", " ") for state, cells in scene["blocs"].items()},
        "start": [flight["depart"], draws(flight["tirages_depart"])],
        "ticks": [tick_record(line) for line in flight["ticks"]],
        "left": [" ".join(one.split(" ")[:5]) for one in flight["cibles_a_la_fin"]],
    }


def shot_record(shot):
    keys = ("fleche", "cible", "direction", "vitesse")
    places = [text(shot[key]) for key in keys]
    return [shot["difficulte"], shot["hauteur_cible"], shot["degats_de_base"], *places]


def write(path, name, records):
    lines = ",\n".join(json.dumps(record, separators=(",", ":")) for record in records)
    path.write_text(f'{{"{name}":[\n{lines}\n]}}\n', encoding="utf-8", newline="\n")
    print(path.name, len(records), path.stat().st_size)


def main():
    prose, out = Path(sys.argv[1]), Path(sys.argv[2])
    creeper = json.loads((prose / "creature-creeper.json").read_text(encoding="utf-8"))
    write(out / "creature-blasts.json", "blasts", [blast_record(blast) for blast in creeper["explosions"]])
    flights = json.loads((prose / "projectiles.json").read_text(encoding="utf-8"))["vols"]["fleche"]
    write(out / "arrow-flights.json", "flights", [flight_record(flight) for flight in flights])
    skeleton = json.loads((prose / "creature-squelette.json").read_text(encoding="utf-8"))
    write(out / "skeleton-shots.json", "shots", [shot_record(shot) for shot in skeleton["tirs"]])


main()
