import json
import sys
import tempfile
import time
from pathlib import Path

import oracle_items
from chunk_client import Client

PORT = 25584
VIEW = 32
DISTANCES = range(2, VIEW + 1)
ANNOUNCED = [None, -128, -1, 0, 1, 2, 33, 127]
SERVER_VALUES = ["-5", "0", "1", "2", "3", "10", "31", "32", "33", "100", "1000", "abc", ""]
MOVES = [[2, [1, 0]], [2, [0, -1]], [2, [-40, 25]], [5, [1, 1]], [5, [-3, 2]], [5, [0, 12]], [10, [2, 0]], [10, [-7, 9]],
         [32, [1, 0]], [32, [-20, 5]]]
CHANGES = [5, 8, 3, 127, 2, 10, -4, 32, 31]
CALM = 2.5


def server(view, simulation, folder, java, jar):
    oracle_items.PROPERTIES = "\n".join([
        f"server-port={PORT}", "server-ip=127.0.0.1", "online-mode=false", "white-list=false",
        "level-type=minecraft\\:flat", "level-seed=1", "generate-structures=false", "pause-when-empty-seconds=0",
        "gamemode=creative", "difficulty=peaceful", f"view-distance={view}", f"simulation-distance={simulation}", ""])
    started = oracle_items.Server(java, jar, folder)
    started.until(r"Done \(")
    return started


def settle(client):
    while True:
        before = len(client.events)
        client.pump(CALM)
        if client.closed:
            raise SystemExit("connexion fermee")
        if not any(name in ("chunk", "forget", "center") for _, name, _ in client.events[before:]):
            return


def taken(client):
    events, client.events = client.events, []
    return [(name, tuple(event) if isinstance(event, list) else event) for _, name, event in events]


def chunks(events, name):
    found = [event for kind, event in events if kind == name]
    if len(set(found)) != len(found):
        raise SystemExit(f"{name} en double")
    return set(found)


def rows(center, found):
    out = {}
    for x, z in found:
        out.setdefault(z - center[1], []).append(x - center[0])
    spans = [[z, min(xs), max(xs)] for z, xs in sorted(out.items())]
    if sum(high - low + 1 for _, low, high in spans) != len(found):
        raise SystemExit("ligne trouee")
    return spans


def summary(events):
    kinds = []
    for name, _ in events:
        if name in ("center", "radius", "simulation", "forget", "chunk") and (not kinds or kinds[-1] != name):
            kinds.append(name)
    return kinds


def values(events, name):
    return [event for kind, event in events if kind == name]


def goto(official, name, at):
    official.send(f"tp {name} {at[0] * 16 + 8} -60 {at[1] * 16 + 8}")


def join(name, distance):
    client = Client(PORT, name, distance, rate=64.0)
    client.loaded()
    settle(client)
    events = taken(client)
    return client, values(events, "center")[-1], events


def views(official):
    out = {}
    for distance in DISTANCES:
        client, center, events = join(f"Vue{distance}", distance)
        out[distance] = rows(center, chunks(events, "chunk"))
        client.close()
    return out


def announced():
    out = []
    for index, distance in enumerate(ANNOUNCED):
        client, center, events = join(f"Annonce{index}", distance)
        out.append({"announced": distance, "login": values(events, "login")[0], "packets": summary(events),
                    "rows": rows(center, chunks(events, "chunk"))})
        client.close()
    return out


def moves(official):
    out = []
    for index, (distance, (dx, dz)) in enumerate(MOVES):
        name = f"Marche{index}"
        client, _, _ = join(name, distance)
        goto(official, name, (100, -100))
        settle(client)
        taken(client)
        goto(official, name, (100 + dx, -100 + dz))
        settle(client)
        events = taken(client)
        out.append({"distance": distance, "from": [100, -100], "centers": values(events, "center"),
                    "packets": summary(events), "forgotten": sorted(chunks(events, "forget")),
                    "loaded": sorted(chunks(events, "chunk"))})
        client.close()
    return out


def changes(official):
    client, _, _ = join("Change", 6)
    goto(official, "Change", (-50, 7))
    settle(client)
    taken(client)
    out = []
    for distance in CHANGES:
        client.see(distance)
        settle(client)
        events = taken(client)
        out.append({"announced": distance, "packets": summary(events), "forgotten": len(chunks(events, "forget")),
                    "loaded": len(chunks(events, "chunk"))})
    client.close()
    return out


def bounds(java, jar, folder):
    out = []
    for value in SERVER_VALUES:
        official = server(value, value, folder, java, jar)
        try:
            client, center, events = join("Borne", 127)
            client.close()
        finally:
            official.stop()
        out.append({"property": value, "login": values(events, "login")[0],
                    "width": rows(center, chunks(events, "chunk"))[-1][0]})
        print(out[-1], flush=True)
    return out


def main():
    java, jar, target = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
    with tempfile.TemporaryDirectory(prefix="oracle-chunks-", ignore_cleanup_errors=True) as root:
        folder = Path(root)
        official = server(VIEW, 5, folder, java, jar)
        try:
            document = {"game_version": "26.3", "server_view": VIEW, "views": views(official), "announced": announced(),
                        "moves": moves(official), "changes": changes(official)}
        finally:
            official.stop()
        document["bounds"] = bounds(java, jar, folder)
        time.sleep(1)
    target.write_text(json.dumps(document, separators=(",", ":")) + "\n", encoding="utf-8", newline="\n")
    print(f"{target}: {len(document['views'])} distances, {len(MOVES)} deplacements, {len(CHANGES)} changements")


if __name__ == "__main__":
    main()
