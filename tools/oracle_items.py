import json
import queue
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

PORT = 25571
TICKS = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 22, 25, 28, 31, 35, 40, 45, 50, 60, 75, 90]
LENGTHS = [90, 45]
PROPERTIES = f"""server-port={PORT}
server-ip=127.0.0.1
online-mode=false
level-type=minecraft\\:flat
level-seed=1
pause-when-empty-seconds=0
generate-structures=false
view-distance=4
simulation-distance=4
difficulty=peaceful
"""


class Server:
    def __init__(self, java, jar, folder):
        shutil.rmtree(folder / "world", ignore_errors=True)
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "eula.txt").write_text("eula=true\n")
        (folder / "server.properties").write_text(PROPERTIES)
        self.process = subprocess.Popen(
            [java, "-Xmx2G", "-jar", str(jar.resolve()), "nogui"], cwd=folder, text=True, encoding="utf-8",
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.lines = queue.Queue()
        threading.Thread(target=self.pump, daemon=True).start()

    def pump(self):
        for line in self.process.stdout:
            self.lines.put(line)

    def send(self, command):
        self.process.stdin.write(command + "\n")
        self.process.stdin.flush()

    def until(self, pattern, timeout=120):
        seen = []
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            try:
                seen.append(self.lines.get(timeout=1))
            except queue.Empty:
                continue
            if re.search(pattern, seen[-1]):
                return seen
        raise SystemExit(f"attente depassee: {pattern}")

    def stop(self):
        self.send("stop")
        try:
            self.process.wait(30)
        except subprocess.TimeoutExpired:
            self.process.kill()


def triple(text, key):
    found = re.search(key + r": \[([^\]]*)\]", text).group(1)
    return [float(value.rstrip("d")) for value in found.split(", ")]


def measure(server, cases, length):
    for command in ["forceload add -32 -32 47 47", "gamerule spawn_mobs false", "tick freeze"]:
        server.send(command)
    time.sleep(3)
    for index, case in enumerate(cases):
        for command in case["blocks"]:
            server.send(command)
        motion = ",".join(f"{value}d" for value in case["velocity"])
        position = " ".join(map(str, case["pos"]))
        server.send(f'summon item {position} {{Tags:["o{index}"],PickupDelay:32767s,Motion:[{motion}],'
                    'Item:{id:"minecraft:stone",count:1}}')
    ticks = [[] for _ in cases]
    for tick in range(length + 1):
        if tick:
            server.send("tick step 1")
            time.sleep(0.13)
        for index in range(len(cases)):
            server.send(f"data get entity @e[type=item,tag=o{index},limit=1]")
        server.send(f"say releve {tick}")
        for line in server.until(f"releve {tick}$"):
            tag = re.search(r'Tags: \["o(\d+)"\]', line)
            if tag and tick in TICKS:
                ticks[int(tag.group(1))].append(
                    [tick, *triple(line, "Pos"), *triple(line, "Motion"), "OnGround: 1b" in line])
    return ticks


def state_reader(report):
    def read(text):
        name, _, raw = text.partition("[")
        wanted = dict(pair.split("=") for pair in raw.rstrip("]").split(",")) if raw else {}
        states = report["minecraft:" + name]["states"]
        base = next(s for s in states if s.get("default")).get("properties", {})
        return next(s["id"] for s in states if s.get("properties", {}) == {**base, **wanted})
    return read


def boxes(commands, state):
    out = []
    for command in commands:
        words = command.split()
        size = 6 if words[0] == "fill" else 3
        at = list(map(int, words[1:1 + size]))
        low, high = at[:3], at[-3:]
        out.append([*map(min, low, high), *map(max, low, high), state(words[1 + size])])
    return out


def main():
    java, jar, generated, folder, target = sys.argv[1], *map(Path, sys.argv[2:6])
    state = state_reader(json.loads((generated / "reports" / "blocks.json").read_text(encoding="utf-8")))
    every = json.loads(Path("tests-data/item-physics-cases.json").read_text(encoding="utf-8"))
    out = []
    for serie, length in enumerate(LENGTHS):
        cases = [case for case in every if case["serie"] == serie]
        server = Server(java, jar, folder)
        try:
            server.until(r"Done \(")
            measured = measure(server, cases, length)
        finally:
            server.stop()
        for case, ticks in zip(cases, measured):
            out.append({"name": case["name"], "blocks": boxes(case["blocks"], state), "pos": case["pos"],
                        "velocity": case["velocity"], "ticks": ticks})
    ground = [[-61, state("grass_block")], [-62, state("dirt")], [-63, state("dirt")], [-64, state("bedrock")]]
    document = {"game_version": "26.3", "ground": ground, "cases": out}
    target.write_text(json.dumps(document, separators=(",", ":")) + "\n", encoding="utf-8", newline="\n")
    print(f"{target}: {len(out)} cas")


if __name__ == "__main__":
    main()
