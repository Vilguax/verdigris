import json
import sys
from pathlib import Path


def main():
    prose, out = Path(sys.argv[1]), Path(sys.argv[2])
    groups = json.loads((prose / "sons-particules.json").read_text(encoding="utf-8"))["groupes"]
    kinds = {}
    for group in groups.values():
        kinds.setdefault((group["pas"], group["volume"], group["hauteur"]), []).extend(group["blocs"])
    lines = ",\n".join(json.dumps([*kind, sorted(filter(None, blocks))], separators=(",", ":"))
                       for kind, blocks in sorted(kinds.items()))
    path = out / "footsteps.json"
    path.write_text(f'{{"game_version":"26.3","footsteps":[\n{lines}\n]}}\n', encoding="utf-8", newline="\n")
    print(path.name, len(kinds), sum(len(list(filter(None, blocks))) for blocks in kinds.values()), path.stat().st_size)


main()
