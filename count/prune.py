#!/usr/bin/env python3
"""Estimate how many worlds three SDK constraints would rule out, from counts.jsonl.

C1 one family: framework names of two families are never both defined.
C2 ladder: within a family, an _OR_GREATER name at version a implies the
   same family's _OR_GREATER names at lower versions (that are read).
C3 exact: at most one exact-version name is defined; it implies its family's
   _OR_GREATER name at its version, and its family's bare name(s).
Names of another form (TRACE, NULLABLE, a project's own *_OR_GREATER) are free."""
import itertools, json, re, sys, collections

def classify(n):
    """(family, kind, version) or None for a free name."""
    m = re.fullmatch(r"NETCOREAPP(\d+)_(\d+)(_OR_GREATER)?", n)
    if m: return ("core", "ladder" if m[3] else "exact", (int(m[1]), int(m[2])), "NETCOREAPP")
    m = re.fullmatch(r"NETSTANDARD(\d+)_(\d+)(_OR_GREATER)?", n)
    if m: return ("std", "ladder" if m[3] else "exact", (int(m[1]), int(m[2])), "NETSTANDARD")
    m = re.fullmatch(r"NET(\d+)_(\d+)(_OR_GREATER)?", n)
    if m and int(m[1]) >= 5: return ("core", "ladder5" if m[3] else "exact", (int(m[1]), int(m[2])), "NET")
    m = re.fullmatch(r"NET(\d)(\d)(\d?)(_OR_GREATER)?", n)
    if m and int(m[1]) <= 4: return ("fx", "ladder" if m[4] else "exact", tuple(int(x or 0) for x in m.groups()[:3]), "NETFRAMEWORK")
    if n == "NETCOREAPP": return ("core", "bare", None, None)
    if n == "NET": return ("core", "bare5", None, None)
    if n == "NETSTANDARD": return ("std", "bare", None, None)
    if n == "NETFRAMEWORK": return ("fx", "bare", None, None)
    return None

def consistent(world):
    defined = [n for n, v in world.items() if v]
    fams = {classify(n)[0] for n in defined if classify(n)}
    if len(fams) > 1: return False                                   # C1
    exact = [n for n in defined if classify(n) and classify(n)[1] == "exact"]
    if len(exact) > 1: return False                                  # C3
    for n, v in world.items():
        c = classify(n)
        if not c or not v: continue
        fam, kind, ver, _ = c
        for m, w in world.items():
            d = classify(m)
            if not d or w or d[0] != fam: continue
            # C2: a lower ladder name of the same series must be defined
            if kind in ("ladder", "ladder5", "exact") and d[1] in ("ladder", "ladder5") and d[2] is not None and ver is not None:
                same_series = (d[1] == kind) or (kind == "exact" and ((d[1] == "ladder5") == (c[3] == "NET")))
                if same_series and d[2] <= ver: return False
            # C3: an exact or ladder name implies the family's bare name(s)
            if d[1] == "bare" and kind != "bare5": return False
            if d[1] == "bare5" and (c[3] == "NET" or kind == "ladder5"): return False
    return True

rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
proj = collections.defaultdict(list)
for r in rows:
    if "error" not in r and r["unknown"]: proj[r["project"]].append(r)
before = after = 0
dist = collections.Counter()
for p, rs in proj.items():
    r = max(rs, key=lambda r: len(r["unknown"]))
    names = r["unknown"]
    worlds = [dict(zip(names, bits)) for bits in itertools.product([False, True], repeat=len(names))]
    ok = [w for w in worlds if consistent(w)]
    before += len(worlds); after += len(ok)
    dist[(len(worlds), len(ok))] += 1
print("projects", len(proj), "worlds before", before, "after", after)
for k, v in sorted(dist.items()): print(f"  {k[0]:>2} worlds -> {k[1]:>2}: {v} projects")
