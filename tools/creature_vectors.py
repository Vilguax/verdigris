import json
import re
import sys
from pathlib import Path

SOURCES = ["creatures-socle", "creature-vache", "creature-cochon", "creature-mouton", "creature-poule"]
PLAIN = ["x", "y", "z", "vx", "vy", "vz", "lacet", "tangage", "tete", "corps", "sol/collision/eau", "chute",
         "graine_creature", "entree_droite", "entree_avant", "vitesse", "sante", "feu", "graine_niveau",
         "inactivite", "objectifs", "etat"]
KINDS = {"creature-vache": "cow", "creature-cochon": "pig", "creature-mouton": "sheep", "creature-poule": "chicken",
         "creature-zombie": "zombie", "creature-araignee": "spider", "creature-creeper": "creeper",
         "creature-squelette": "skeleton"}
MONSTERS = ["creature-zombie", "creature-araignee", "creature-creeper", "creature-squelette"]
USUAL_BOUND = "3"
DEATH_FLAGS = {"joueur": "p", "feu": "f", "bebe": "y", "selle": "s", "tondu": "t"}
OWN = {"age": 0, "amour": 0, "oeuf": 0}
HUNTING = {"cible": "-", "agressif": 0, "tire": "-", "voisins": "-", "converti": 0}
PROWLING = {"cible": "-", "agressif": 0, "voisins": "-"}
SWELLING = {"gonflement": "0/-1", "cible": "-", "agressif": 0}
LOWEST_LIGHT = 63
MIDNIGHT = 11
PLACES = ["mainhand", "offhand", "feet", "legs", "chest", "head"]
BIRTH_FLAGS = {"petit": "b", "portes": "d", "gaucher": "l", "ramasse": "p"}
BIRTH_TOTALS = ["follow_range", "knockback_resistance", "spawn_reinforcements", "max_health"]
ABSENT = {"total": 0.0}


def text(values):
    return " ".join(str(value) for value in values)


def grouped(cells):
    last = {(x, y, z): value for x, y, z, value in cells}
    groups = {}
    for cell, value in last.items():
        groups.setdefault(str(value), []).extend(cell)
    return {value: text(cells) for value, cells in groups.items()}


def rows(life, columns, names):
    before, nodes = None, None
    for tick in life["ticks"]:
        own = tick[columns.index("propres")] or {}
        special = [own.get(name, usual) for name, usual in names.items()]
        row = [str(tick[columns.index(name)]) for name in PLAIN]
        row += [str(int(value) if value is True else value) for value in special]
        route = tick[columns.index("chemin")]
        shown = [value if before is None or value != before[rank] else "." for rank, value in enumerate(row)]
        if route is None:
            shown.append(".")
        else:
            head, _, rest = route.partition(" ")
            shown.append(head if rest == nodes or not rest else f"{head} {rest}")
            nodes = rest
        before = row
        while shown and shown[-1] == ".":
            shown.pop()
        yield " ".join(shown)


def life_record(source, rank, life, columns):
    given = life["entree"]
    return {
        "name": f"{source} {rank}",
        "kind": given["type"],
        "id": given["id"],
        "pos": text([given["x"], given["y"], given["z"]]),
        "yaw": given["yaw"],
        "on_ground": bool(given.get("sol")),
        "seed": given["graine"],
        "level_seed": given["graineN"],
        "age": given.get("bebe") or 0,
        "love": given.get("amour") or 0,
        "burning": given.get("feu") or 0,
        "egg": given.get("oeuf") or 0,
        "floor": given["nappe"],
        "blocks": grouped(given["b"]),
        "darkness": life["assombrissement"],
        "light": grouped(cell for cell in life["lumiere"] if cell[1] >= LOWEST_LIGHT),
        "players": [[text([one["x"], one["y"], one["z"]]), text(one.get("d") or [0, 0, 0]), one.get("tient")]
                    for one in given.get("joueurs") or []],
        "others": [[one["type"], text([one["x"], one["y"], one["z"]]), one.get("age") or 0, one.get("amour") or 0]
                   for one in given.get("autres") or []],
        "hits": [[hit[0], hit[1], hit[2] if len(hit) > 2 else None] for hit in given.get("coups") or []],
        "removed": life["fin"].startswith("retire"),
        "ticks": list(rows(life, columns, OWN)),
    }


def lights(cells, part, usual):
    return grouped([x, y, z, levels[part]] for x, y, z, *levels in cells if levels[part] != usual(y))


def hunt_record(name, life, columns, own=HUNTING):
    given = life["entree"]
    told = life.get("ticks") or ([life["dernier_tick"]] if "dernier_tick" in life else [])
    return {
        "name": name,
        "kind": given["type"],
        "id": given["id"],
        "pos": text([given["x"], given["y"], given["z"]]),
        "yaw": given["yaw"],
        "on_ground": bool(given.get("sol")),
        "seed": given["graine"],
        "level_seed": given["graineN"],
        "small": bool(given.get("bebe")),
        "health": given.get("sante"),
        "burning": given.get("feu") or 0,
        "helmet": given.get("casque"),
        "held": given.get("objet"),
        "doors": bool(given.get("portes")),
        "calls": given.get("renfort"),
        "difficulty": given.get("difficulte", "normal"),
        "hour": given.get("heure", 6000),
        "floor": given.get("nappe", "stone"),
        "blocks": grouped(given["b"]),
        "darkness": life.get("assombrissement", 0),
        "sky": lights(life.get("lumieres") or [], 0, lambda y: 15 if y > LOWEST_LIGHT else 0),
        "glow": lights(life.get("lumieres") or [], 1, lambda y: 0),
        "players": [[text([one["x"], one["y"], one["z"]]), text(one.get("d") or [0, 0, 0]), one.get("quitte")]
                    + (["creative"] if one.get("mode") == "creative" else [])
                    for one in given.get("joueurs") or [] if one.get("mode") != "spectator"],
        "others": [[one["type"], text([one["x"], one["y"], one["z"]]), one.get("age") or 0, one.get("sante")]
                   for one in given.get("autres") or []],
        "hits": [[hit[0], hit[1], hit[2] if len(hit) > 2 else None] for hit in given.get("coups") or []],
        "turns": [life["conversion_commencee_au_tick"], life["retire_au_tick"]] if "retire_au_tick" in life else None,
        "ticks": list(rows({"ticks": told}, columns, own)),
    } | ({"idle": given["inact"]} if "inact" in given else {})


def fuse_record(name, life, columns):
    given = life["entree"]
    burst = life["fin"] == "retire"
    return hunt_record(name, life, columns, SWELLING) | {
        "lit": bool(given.get("allume")),
        "left": [item.removeprefix("item ") for item in life["reste"]] if burst else None,
    }


def allies(record, columns):
    calls = [{**hunt_record(f"renfort {rank}", life, columns),
              "last": life["entree"]["n"],
              "caller": life["attribut_apres"],
              "ally": life["renfort"] and [text(life["renfort"]), text(life["attribut_du_renfort"])]}
             for rank, life in enumerate(record["renforts"])]
    alarms = [{**hunt_record(f"alerte {rank}", life, columns), "last": life["entree"]["n"], "alarm": life["alertes"]}
              for rank, life in enumerate(record["alerte"])]
    return calls, alarms


def pickup_record(case):
    left = sorted(" ".join(item.split()[1:3]) for item in case["au_sol"])
    found = [[item["objet"], item.get("nombre", 1), item.get("use", 0)] for item in case["ramasse"]]
    return [case["objet"], case["casque"], found, case["porte"], left]


def path_record(case):
    given, found = case["entree"], case["resultat"]
    return {
        "kind": given["type"],
        "pos": text([given["x"], given["y"], given["z"]]),
        "on_ground": bool(given.get("sol")),
        "floats": given.get("flotte"),
        "doors": bool(given.get("portes")),
        "target": given["cible"],
        "reach": given["portee"],
        "blocks": grouped(given["b"]),
        "found": found and {
            "reached": found["atteint"],
            "goal": found["cible"],
            "nodes": [text(node) for node in found["noeuds"]],
        },
    }


def draw_text(draw):
    call, value = draw.split("=")
    bound = re.search(r"entier\((\d+)\)", call)
    return value if call.startswith("Rn") or not bound or bound[1] == USUAL_BOUND else f"{bound[1]}:{value}"


def death_record(death):
    how = death["entree"]
    levels = dict(re.findall(r"(\w+):(\d+)", how.get("arme", "")))
    flags = "".join(letter for name, letter in DEATH_FLAGS.items() if how.get(name))
    drawn = {source: " ".join(draw_text(draw) for draw in death["tirages"] if draw.startswith(source))
             for source in ["Rc", "Rn"]}
    chances = how.get("chances") or {}
    gear = {place: [item, chances.get(place)] for place, item in (how.get("porte") or {}).items()}
    slayer = [gear, how["par"]] if "par" in how else [gear] if gear else []
    return [how["graine"], flags, int(levels.get("looting", 0)), int(levels.get("fire_aspect", 0)),
            how.get("couleur", ""), ",".join(death["sorti"]), drawn["Rc"], drawn["Rn"]] + slayer


def drawn_floats(record):
    return " ".join(draw.split("=")[1] for draw in record["tirages"])


def gesture_record(kind, gesture):
    given, found = gesture["entree"], gesture["resultat"]
    return {
        "kind": kind,
        "held": given.get("tient"),
        "count": given.get("nombre", 1),
        "creative": given.get("jeu") == "creative",
        "sneaking": bool(given.get("accroupi")),
        "before": [given.get("age", 0), 0, given.get("amour", 0), given.get("couleur", "white"),
                   bool(given.get("tondu")), bool(given.get("selle"))],
        "answer": found["resultat"],
        "hand": found["main"],
        "bag": found["sac"].strip(),
        "after": [found.get("age", 0), found.get("force", 0), found.get("amour", 0), found.get("couleur", "white"),
                  found.get("tondu", False), found["selle"]],
        "ridden": found["monte"],
        "dropped": found["sorti"],
        "draws": drawn_floats(found),
    } | ({"lit": found["allume"]} if "allume" in found else {})


def shearing_record(shearing):
    given = shearing["entree"]
    return [given["graine"], given["couleur"], ",".join(shearing["sorti"]), drawn_floats(shearing)]


def worn_text(place, item):
    name, *levels = item.split()
    return " ".join([f"{place}={name}", *sorted(levels)])


def birth_record(group):
    given = group["entree"]
    parts, draws = [], []
    for draw in group["tirages"]:
        if draw.startswith("--"):
            draws.append([])
        elif draw.startswith("Rc "):
            draws[-1].append(draw[3:])
        else:
            parts.append(draw[3:])
    born = []
    for one, own in zip(group["creatures"], draws, strict=True):
        flags = "".join(letter for name, letter in BIRTH_FLAGS.items() if one.get(name))
        totals = text([one["sante"], *(one["attributs"].get(name, ABSENT)["total"] for name in BIRTH_TOTALS)])
        gear = ",".join(worn_text(place, one["equipement"][place]) for place in PLACES if place in one["equipement"])
        born.append([flags, totals, gear, own])
    return [given["graineN"], given["graine"], given["diff"], text([group["m"]]), given["temps"], given["habite"],
            text([given["lune"]]), born, parts]


def brood_record(group):
    given = group["entree"]
    born = [["l" if one["gaucher"] else "", str(one["attributs"]["follow_range"]["total"]),
             " ".join(one["effets"]), [[rider["type"], "l" if rider["gaucher"] else "", rider["arme"]]
                                       for rider in one.get("passagers", [])]] for one in group["creatures"]]
    draws = [draw[3:] for draw in group["tirages"] if not draw.startswith("--")]
    return [given["graineN"], given["diff"], text([group["m"]]), given["temps"], given["habite"],
            text([given["lune"]]), born, draws]


def flock_record(group):
    given = group["entree"]
    born = [["l" if one["gaucher"] else "", str(one["attributs"]["follow_range"]["total"])] for one in group["creatures"]]
    draws = [draw[3:] for draw in group["tirages"] if not draw.startswith("--")]
    return [given["graineN"], given["diff"], group["difficulte_locale"], born, draws]


def heading(names):
    columns = json.dumps(PLAIN + list(names) + ["chemin"], separators=(",", ":"))
    return f'"columns":{columns},'


def hunts(record):
    columns = record["format_ticks"]
    lives = [(f"vie {rank}", life) for rank, life in enumerate(record["vies"])]
    lives += [(name, record[name]) for name in ["porte", "oeuf", "lance"]]
    lives += [(f"noyade {rank}", life) for rank, life in enumerate(record["noyade"])]
    return [hunt_record(name, life, columns) for name, life in lives]


def volleys(record):
    columns = record["format_ticks"]
    lives = [(f"vie {rank}", life) for rank, life in enumerate(record["vies"])]
    lives += [(f"poudreuse {rank}", {"assombrissement": MIDNIGHT, **life}) for rank, life in enumerate(record["poudreuse"])]
    return [hunt_record(name, life, columns) for name, life in lives]


def write(path, head, name, records):
    lines = ",\n".join(json.dumps(record, separators=(",", ":")) for record in records)
    path.write_text(f'{{{head}"{name}":[\n{lines}\n]}}\n', encoding="utf-8", newline="\n")
    print(path.name, len(records), path.stat().st_size)


def main():
    prose, out = Path(sys.argv[1]), Path(sys.argv[2])
    records = {name: json.loads((prose / f"{name}.json").read_text(encoding="utf-8")) for name in SOURCES}
    monsters = {name: json.loads((prose / f"{name}.json").read_text(encoding="utf-8")) for name in MONSTERS}
    base = records[SOURCES[0]]
    lives = [life_record(source, rank, life, base["format_ticks"])
             for source, record in records.items() for rank, life in enumerate(record["vies"])]
    write(out / "creature-lives.json", heading(OWN), "lives", lives)
    write(out / "creature-hunts.json", heading(HUNTING), "lives", hunts(monsters["creature-zombie"]))
    calls, alarms = allies(monsters["creature-zombie"], monsters["creature-zombie"]["format_ticks"])
    write(out / "zombie-calls.json", "", "calls", calls)
    write(out / "zombie-alarms.json", "", "alarms", alarms)
    write(out / "zombie-pickups.json", "", "pickups", [pickup_record(case) for case in monsters["creature-zombie"]["ramassage"]])
    malus = json.dumps(base["malus"], separators=(",", ":"))
    write(out / "creature-paths.json", f'"malus":{malus},', "paths", [path_record(case) for case in base["chemins"]])
    deaths = [{"kind": KINDS[source], "salt": group["graine_sequence"], "deaths": [death_record(death) for death in group["morts"]]}
              for source, record in {**records, **monsters}.items() for group in record.get("butin", [])]
    write(out / "creature-deaths.json", "", "species", deaths)
    gestures = [gesture_record(KINDS[source], gesture)
                for source, record in {**records, **monsters}.items() for gesture in record.get("gestes", [])]
    write(out / "creature-gestures.json", "", "gestures", gestures)
    shearings = [{"salt": group["graine_sequence"], "shearings": [shearing_record(one) for one in group["morts"]]}
                 for group in records["creature-mouton"]["tonte"]]
    write(out / "creature-shearings.json", "", "sequences", shearings)
    births = [birth_record(group) for group in monsters["creature-zombie"]["naissances"]]
    write(out / "zombie-births.json", "", "births", births)
    spider = monsters["creature-araignee"]
    prowls = [hunt_record(f"vie {rank}", life, spider["format_ticks"], PROWLING) for rank, life in enumerate(spider["vies"])]
    write(out / "spider-hunts.json", heading(PROWLING), "lives", prowls)
    write(out / "spider-births.json", "", "births", [brood_record(group) for group in spider["naissances"]])
    creeper = monsters["creature-creeper"]
    fuses = [fuse_record(f"vie {rank}", life, creeper["format_ticks"]) for rank, life in enumerate(creeper["vies"])]
    write(out / "creeper-hunts.json", heading(SWELLING), "lives", fuses)
    write(out / "creeper-births.json", "", "births", [flock_record(group) for group in creeper["naissances"]])
    skeleton = monsters["creature-squelette"]
    write(out / "skeleton-hunts.json", heading(HUNTING), "lives", volleys(skeleton))
    write(out / "skeleton-births.json", "", "births", [birth_record(group) for group in skeleton["naissances"]])
    write(out / "skeleton-pickups.json", "", "pickups", [pickup_record(case) for case in skeleton["ramassage"]])


main()
