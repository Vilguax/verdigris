import json
import struct
import sys
from collections import Counter
from pathlib import Path

LITERAL, ARGUMENT, EXECUTABLE, REDIRECT, SUGGESTIONS, RESTRICTED = 1, 2, 4, 8, 16, 32
NUMBERS = {"brigadier:float": "f", "brigadier:double": "d", "brigadier:integer": "i", "brigadier:long": "q"}
STRINGS = ["word", "phrase", "greedy"]
REGISTRIES = {"minecraft:resource_or_tag", "minecraft:resource_or_tag_key", "minecraft:resource",
              "minecraft:resource_key", "minecraft:resource_selector"}


class Reader:
    def __init__(self, raw):
        self.raw, self.at = raw, 0

    def byte(self):
        self.at += 1
        return self.raw[self.at - 1]

    def varint(self):
        value = shift = 0
        while True:
            byte = self.byte()
            value |= (byte & 127) << shift
            shift += 7
            if byte < 128:
                return value

    def text(self):
        size = self.varint()
        self.at += size
        return self.raw[self.at - size:self.at].decode("utf-8")

    def number(self, kind):
        size = struct.calcsize(">" + kind)
        self.at += size
        value = struct.unpack(">" + kind, self.raw[self.at - size:self.at])[0]
        if kind != "f":
            return value
        return next(float(f"{value:.{d}g}") for d in range(1, 10)
                    if struct.pack(">f", float(f"{value:.{d}g}")) == struct.pack(">f", value))


def properties(reader, kind):
    if kind in NUMBERS:
        flags = reader.byte()
        bounds = [reader.number(NUMBERS[kind]) if flags & bit else None for bit in (1, 2)]
        return bounds if flags else None
    if kind == "brigadier:string":
        return STRINGS[reader.varint()]
    if kind in ("minecraft:entity", "minecraft:score_holder"):
        return reader.byte()
    if kind == "minecraft:time":
        return reader.number("i")
    if kind in REGISTRIES:
        return reader.text()
    return None


def nodes_of(raw, kinds):
    reader = Reader(raw)
    nodes = []
    for _ in range(reader.varint()):
        flags = reader.byte()
        node = {"flags": flags, "children": [reader.varint() for _ in range(reader.varint())]}
        if flags & REDIRECT:
            node["redirect"] = reader.varint()
        if flags & 3:
            node["name"] = reader.text()
        if flags & 3 == ARGUMENT:
            node["kind"] = kinds[reader.varint()]
            node["properties"] = properties(reader, node["kind"])
            if flags & SUGGESTIONS:
                node["suggestions"] = reader.text()
        nodes.append(node)
    root = reader.varint()
    if reader.at != len(raw) or root != 0:
        raise SystemExit("paquet mal lu")
    return nodes


def paths(nodes, at=0, prefix=()):
    for child in nodes[at]["children"]:
        path = prefix + (nodes[child]["name"],)
        yield path
        yield from paths(nodes, child, path)


def main():
    reports, captures, out = map(Path, sys.argv[1:4])
    registry = json.loads((reports / "registries.json").read_text(encoding="utf-8"))
    kinds = {body["protocol_id"]: name
             for name, body in registry["minecraft:command_argument_type"]["entries"].items()}
    levels = [nodes_of((captures / f"commands-niveau-{level}.bin").read_bytes(), kinds) for level in range(5)]
    seen = [set(paths(nodes)) for nodes in levels]
    nodes = levels[4]
    uses = Counter(child for node in nodes for child in node["children"])

    def described(at, prefix):
        node = nodes[at]
        path = prefix + (node["name"],)
        out = {"n": node["name"]}
        if node["flags"] & RESTRICTED:
            out["l"] = next(level for level in range(5) if path in seen[level])
        if node["flags"] & EXECUTABLE:
            out["x"] = 1
        if uses[at] > 1:
            out["g"] = at
        if "redirect" in node:
            target = node["redirect"]
            if target and target not in nodes[0]["children"]:
                raise SystemExit(f"redirection interne: {path}")
            out["r"] = nodes[target].get("name", "")
        if "kind" in node:
            out["t"] = node["kind"]
            if node["properties"] is not None:
                out["p"] = node["properties"]
            if "suggestions" in node:
                out["s"] = node["suggestions"]
        if node["children"]:
            out["c"] = [described(child, path) for child in node["children"]]
        return out

    lines = ",\n".join(json.dumps(described(child, ()), separators=(",", ":"), ensure_ascii=False)
                       for child in nodes[0]["children"])
    arguments = json.dumps([kinds[i] for i in range(len(kinds))], separators=(",", ":"))
    path = out / "commands.json"
    path.write_text(f'{{"game_version":"26.3","arguments":{arguments},"commands":[\n{lines}\n]}}\n',
                    encoding="utf-8", newline="\n")
    print(path.name, len(nodes), "noeuds", len(nodes[0]["children"]), "racines", path.stat().st_size, "octets")


main()
