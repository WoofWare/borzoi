"""Summarise the output of the #1254 prototype (`worlds`): what survives in every world, and why the rest is lost."""
import glob
import json
import os
import re
import sys
from collections import Counter

ROOT = sys.argv[1]


def regions(path: str) -> list[tuple[int, int]]:
    """Byte ranges between each `#if` and its `#endif`, outermost only."""
    out: list[tuple[int, int]] = []
    pos = depth = start = 0
    for line in open(path, "rb").read().split(b"\n"):
        s = line.lstrip(b" \t\xef\xbb\xbf")
        if re.match(rb"#if\b", s):
            if depth == 0:
                start = pos
            depth += 1
        elif s.startswith(b"#endif") and depth:
            depth -= 1
            if depth == 0:
                out.append((start, pos))
        pos += len(line) + 1
    return out


rows = []
failed: Counter = Counter()
total: Counter = Counter()
for f in sorted(glob.glob(f"{ROOT}/*/out.jsonl")):
    name = os.path.basename(os.path.dirname(f))
    cost = open(os.path.join(os.path.dirname(f), "cost.txt")).read().split() if os.path.exists(os.path.join(os.path.dirname(f), "cost.txt")) else ["?"] * 3
    for line in open(f):
        r = json.loads(line)
        m = r.get("measured")
        if not m:
            failed[str(r.get("not_measured"))[:80]] += 1
            continue
        cache: dict[str, list[tuple[int, int]]] = {}
        why: Counter = Counter()
        for path, (a, _), _, grades in m["lost"]:
            if path not in cache:
                cache[path] = regions(path)
            inside = any(x <= a < y for x, y in cache[path])
            why["wrong in a world" if "Wrong" in grades else "inside an #if" if inside else "outside"] += 1
        t = dict(real=m["real"]["right"], realwrong=m["real"]["wrong"], realnone=m["real"]["no_answer"], all=m["combined"]["right"], allwrong=m["combined"]["wrong"],
                 everywrong=m["every_world_wrong"], broken=m["combined_right_real_not"], inside=why["inside an #if"], outside=why["outside"], other=why["wrong in a world"])
        total.update(t)
        rows.append((name, m["names"], m["worlds"], t, sum(m["load_seconds"]), cost))
print("| project | names | worlds | right with the real symbols | right in every world | kept | wrong in every world | argument broken | lost inside an `#if` | lost outside | loading | peak memory |")
print("|---|---|---|---|---|---|---|---|---|---|---|---|")
for name, names, worlds, t, load, cost in sorted(rows, key=lambda r: (r[2], r[0])):
    print(f"| {name.split('-', 1)[1]} | {len(names)} | {worlds} | {t['real']} | {t['all']} | {100 * t['all'] / max(1, t['real']):.1f}% | {t['everywrong']} | {t['broken']} | {t['inside']} | {t['outside'] + t['other']} | {load:.1f} s | {cost[2]} |")
print(len(rows), "measured;", dict(total), "; not measured:", dict(failed))
