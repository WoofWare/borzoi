"""The figures of the last run: per project, the causes, and the members of values."""
import glob
import json
import os
import re
import sys
from collections import Counter, defaultdict

ROOT = sys.argv[1]


def deferrals(path: str):
    """Yield (project file, source file, line, name, kind, reason, shape, count) of each unanswered name."""
    for line in open(path, encoding="utf8"):
        key, _, values = line.rstrip("\n").partition("\t")
        m = re.match(r'(\S+\.fsproj) (.*?):(\d+):\S+ "(.*)"$', key)
        if not m:
            continue
        for v in values.split("\t"):
            q = re.match(r"(.*?)(?: x(\d+))?$", v)
            t = q[1].split(" ")
            if t[0].endswith("-deferral"):
                yield m[1], m[2], int(m[3]), m[4], t[0].split("-")[0], t[1], t[-1], int(q[2] or 1)


def extension_lines(path: str) -> set[int]:
    """The lines of the members of each `type T with` extension."""
    out: set[int] = set()
    try:
        lines = open(path, encoding="utf-8-sig", errors="replace").read().split("\n")
    except OSError:
        return out
    indent = -1
    for i, line in enumerate(lines, 1):
        s = line.lstrip()
        k = len(line) - len(s)
        if indent >= 0 and s and not s.startswith(("//", "#")) and k <= indent:
            indent = -1
        if indent >= 0:
            out.add(i)
        if re.match(r"type\s.*\bwith\s*(//.*)?$", s) and "=" not in s and "{" not in s:
            indent = k
    return out


NAMES = {
    "member_access_on_value": "a member of a value", "member_access_on_expression": "a member of a value", "indexer": "a member of a value",
    "type_parameter": "a type parameter", "qualifier": "a namespace, module or type before a dot",
    "declaration_path": "a name in an `open`, `namespace` or `module` line", "operator": "an operator",
    "field_label": "a record field's label", "named_argument": "a named argument",
    "member_definition_name": "an override's or interface member's own name", "attribute_argument": "an argument of an attribute",
    "unexplained": "no reason recorded",
}


def cause(name: str, reason: str, shape: str, in_extension: bool) -> str:
    base = shape.split("@")[0]
    if base == "signature_file":
        return "a name inside a signature file"
    if in_extension:
        return "inside a member of `type T with`"
    if name in ("(&&)", "(||)"):
        return "`&&` or `||`"
    if base in ("opaque_open", "opaque_value_head") or (reason == "unbound-name" and base == "qualifier"):
        return "after `open` of one of the project's own modules"
    if base == "open_barrier_staled" or (reason == "unbound-name" and base in ("operator", "unexplained")):
        return "an unqualified name or operator (see the signature files)"
    return NAMES.get(base, base)


def binder(kind: str, own: str, rhs: str, chain: list[str]) -> tuple[str, bool]:
    """How the value was bound, and whether its type is written there."""
    if kind == "none":
        return "the front of the path isn't resolved", False
    if own == "false":
        return "a value of an earlier file", False
    if kind in ("Parameter", "PatternLocal"):
        typed = False
        for i, k in enumerate(chain):
            typed = typed or k == "TYPED_PAT"
            if k in ("FUN_EXPR", "LAMBDA_EXPR"):
                return "a lambda's parameter", typed
            if k == "MATCH_CLAUSE":
                return "bound in a `match` case", typed
            if k == "FOR_EACH_EXPR":
                return "a `for … in` variable", typed
            if k == "BINDING":
                member = any(x in ("MEMBER_DEFN", "GET_SET_MEMBER") for x in chain[i : i + 3])
                if kind == "PatternLocal":
                    return "a `let` with a pattern", typed
                return ("a member's parameter, or `this`" if member else "a function's parameter"), typed
            if k in ("IMPLICIT_CTOR", "TYPE_DEFN"):
                return "a class's constructor parameter", typed
        return "another parameter", typed
    if kind.startswith("Value"):
        return "a function" if "true" in kind else "`let x = …`: " + rhs.lower().replace("_expr", "").replace("_", " "), False
    return kind, False


# What inference doesn't walk, so that nothing inside it has a type.
UNWALKED = [
    ("COMPUTATION_EXPR", "a computation expression"), ("ARRAY_OR_LIST_EXPR", "a list or array `[ … ]`"), ("TRY_EXPR", "`try`"),
    ("RECORD_EXPR", "a record `{ … }`"), ("ANON_RECD_EXPR", "a record `{ … }`"), ("OBJ_EXPR", "an object expression"),
    ("ELSELESS_IF_EXPR", "an `if` without `else`"), ("FOR_EACH_EXPR", "a loop"), ("FOR_EXPR", "a loop"), ("WHILE_EXPR", "a loop"),
    ("INTERP_STRING_EXPR", "an interpolated string"), ("MATCH_LAMBDA_EXPR", "`function`"), ("LAZY_EXPR", "`lazy`"),
]


def surroundings(graded: str, around: list[str]) -> str:
    if any(k in ("MEMBER_DEFN", "GET_SET_MEMBER") for k in around):
        return "in a member of a type"
    for k in around:
        for node, words in UNWALKED:
            if k == node:
                return "in " + words
    return "a member of one of the project's own types" if graded == "Project" else "a library's member, in code that inference walks"


def main() -> None:
    total: Counter = Counter()
    causes: Counter = Counter()
    where: dict[str, set[str]] = defaultdict(set)
    bound: Counter = Counter()
    typed: Counter = Counter()
    around: Counter = Counter()
    print("| project | names | right | wrong | no answer | right |\n|---|---|---|---|---|---|")
    for path in sorted(glob.glob(f"{ROOT}/out/*/report.jsonl")):
        name = os.path.basename(os.path.dirname(path))
        r = json.loads(open(path).readline())
        if not r["projects"]["comparable"]:
            print(f"| {name} | not compared | | | | |")
            continue
        right, none = r["matches"]["total"], r["deferrals"]["total"]
        wrong = r["divergences"]["project"] + r["divergences"]["assembly"]
        n = right + wrong + none
        total.update(right=right, wrong=wrong, none=none, n=n)
        print(f"| {name} | {n} | {right} | {wrong} | {none} | {100 * right / n:.0f}% |")
        cache: dict[str, set[int]] = {}
        for project, source, line, use, _, reason, shape, count in deferrals(os.path.join(os.path.dirname(path), "manifest.txt")):
            base = os.path.join(ROOT, "src", source[5:] if source.startswith("root:") else os.path.join(os.path.dirname(project), source))
            if base not in cache:
                cache[base] = extension_lines(base)
            c = cause(use, reason, shape, line in cache[base])
            causes[c] += count
            where[c].add(name)
        for row in open(os.path.join(os.path.dirname(path), "stderr.txt"), errors="replace"):
            m = re.match(r"STUDY member (\S+) (\S+) own=(\S+) nth=\d+ rhs=(\S*) (\S*) (Project|Assembly) (\S*) \|", row)
            if not m:
                continue
            b, written = ("the value is an expression, `f().X` or `xs.[i]`", False) if m[1] != "member_access_on_value" else binder(m[2], m[3], m[4], m[5].split(">"))
            bound[b + (", type written" if written else "")] += 1
            if written:
                typed[surroundings(m[6], m[7].split(">"))] += 1
            around[surroundings(m[6], m[7].split(">"))] += 1
    print(f"| total | {total['n']} | {total['right']} | {total['wrong']} | {total['none']} | {100 * total['right'] / max(1, total['n']):.0f}% |")
    for title, counts, limit in (("Causes", causes, 24), ("Members of values, by how the value is bound", bound, 24),
                                 ("Members of values, by where the use is", around, 16), ("Of those whose type is written at the parameter, by where the use is", typed, 16)):
        s = sum(counts.values())
        print(f"\n{title}: {s}")
        for k, v in counts.most_common(limit):
            print(f"{v:7} {100 * v / max(1, s):4.1f}%  {k}" + (f"  ({len(where[k])} projects)" if counts is causes else ""))


main()
