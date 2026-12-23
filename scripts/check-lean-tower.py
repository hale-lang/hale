#!/usr/bin/env python3
"""Independently check an unfolded audit's dump, Hale source and packed data.

Usage: python3 scripts/check-lean-tower.py APP ROOT PACKAGE

Requires Python 3.10+, standard library only. No compiler, generated helper
program, coverage.json or package code runs. This checks exact correspondence
and the clean, closed, single-root graph fragment. It cannot authenticate an
untrusted dump or manifest, nor does it perform any Lean proof checking.
"""
import hashlib
import json
import sys
from array import array
from bisect import bisect_right
from itertools import chain, islice
from pathlib import Path

EFFECTS = ("sorry", "custom_axiom", "native_decide", "unsafe", "hole")
THEOREMS = {"theorem", "lemma"}
WITH_BODY = THEOREMS | {"def", "opaque"}
KINDS = WITH_BODY | {"axiom", "inductive", "constructor", "recursor", "quotient"}
STANDARD = {"propext", "Classical.choice", "Quot.sound"}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def obj(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate JSON field")
    return result


def read_rows(path, expected):
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for i, line in enumerate(f, 1):
            digest.update(line)
            if line.strip():
                row = json.loads(line.decode("utf-8"), object_pairs_hook=obj)
                require(isinstance(row, dict), f"expected object at row {i}")
                yield row
    require(digest.hexdigest() == expected, f"{path.name} digest mismatch")


def metadata(d):
    name, module, kind = d["name"], d["module"], d["kind"]
    require(isinstance(name, str) and name and isinstance(module, str) and module
            and isinstance(d["signature"], str), "invalid declaration")
    require(kind in KINDS, f"unknown declaration kind for {name}")
    require(all(type(d.get(k, False)) is bool for k in ("hypotheses_incomplete", "signature_omitted"))
            and (d.get("extraction") is None or isinstance(d["extraction"], str)),
            f"invalid extraction metadata for {name}")
    require(all(d[k] is False for k in ("sorry", "unsafe", "native_decide")),
            f"effect flag on {name}")
    require(name != "sorryAx", f"sorry dependency {name}")
    if kind == "axiom":
        require(name in STANDARD, f"nonstandard axiom {name}")
    if kind in WITH_BODY:
        size, present = d.get("body_bytes"), d.get("body_present")
        require((size is None or type(size) is int and size > 0)
                and (present is True or present is None and size is not None),
                f"missing declaration body for {name}")
    slots = []
    if d.get("hypotheses") is not None:
        require(kind in THEOREMS and isinstance(d["hypotheses"], list),
                f"invalid hypothesis list for {name}")
        for h in d["hypotheses"]:
            k = h["index"]
            require(type(k) is int and k >= 0 and (not slots or slots[-1] < k)
                    and isinstance(h["name"], str) and type(h["truncated"]) is bool
                    and (h.get("preview") is None or isinstance(h["preview"], str)),
                    f"invalid hypothesis on {name}")
            slots.append(k)
    return sys.intern(module), kind in THEOREMS, tuple(slots)


def check_bindings(d, rows):
    bindings = d.get("bindings", [])
    require(isinstance(bindings, list), "invalid bindings")
    if bindings:
        require(rows[d["name"]][1], "binding on non-theorem")
        uses = set(d["proof_uses"])
        for b in bindings:
            c, p, i = b["consumer"], b["provider"], b["index"]
            require(c in uses and p in uses and rows[p][1] and type(i) is int
                    and i in rows[c][2], f"invalid binding on {d['name']}")


def finish_times(adj):
    """Iterative first DFS of Kosaraju's algorithm on source modules."""
    seen, order = set(), []
    for first in adj:
        if first in seen:
            continue
        seen.add(first)
        stack = [(first, iter(adj[first]))]
        while stack:
            vertex, children = stack[-1]
            child = next(children, None)
            if child is None:
                order.append(vertex)
                stack.pop()
            elif child not in seen:
                seen.add(child)
                stack.append((child, iter(adj[child])))
    return order


def partition(domains, edges):
    # The output order is (longest downward path, sorted SCC labels).
    # The two DFS traversals need no tie breaking.
    adj = {d: set() for d in domains}
    for domain, outgoing in zip(domains, edges):
        adj[domain].update(domains[t] for t in chain(*outgoing))
    rev = {d: [] for d in adj}
    for d, deps in adj.items():
        for dep in deps:
            rev[dep].append(d)
    part, components = {}, []
    for start in reversed(finish_times(adj)):
        if start in part:
            continue
        todo, group = [start], []
        while todo:
            d = todo.pop()
            if d not in part:
                part[d] = len(components)
                group.append(d)
                todo.extend(rev[d])
        components.append(tuple(sorted(group)))
    deps = [{part[t] for d in group for t in adj[d] if part[t] != i}
            for i, group in enumerate(components)]
    layers = [0] * len(components)
    for i in reversed(range(len(layers))):
        layers[i] = max((layers[t] + 1 for t in deps[i]), default=0)
    order = sorted(range(len(layers)), key=lambda i: (layers[i], components[i]))
    rank = {old: new for new, old in enumerate(order)}
    owners = [rank[part[d]] for d in domains]
    children = [sorted(rank[t] for t in deps[i]) for i in order]
    heights = [layers[i] for i in order]
    for i, kids in enumerate(children):
        require(all(t < i and heights[t] < heights[i] for t in kids),
                f"upward ownership at {i}")
    return owners, children, heights


class Graph:
    def __init__(self, path, root, digest):
        rows = {}
        for d in read_rows(path, digest):
            require(d["name"] not in rows, "duplicate declaration")
            rows[d["name"]] = metadata(d)
        require(root in rows and rows[root][1], "missing theorem root")
        ids = {name: i for i, name in enumerate(sorted(rows))}
        self.root = ids[root]
        self.edges = [None] * len(ids)
        for d in read_rows(path, digest):
            check_bindings(d, rows)
            out = []
            for field in ("type_uses", "proof_uses"):
                require(isinstance(d[field], list), f"invalid {field}")
                # The projection is a set of targets per declaration and relation.
                out.append(array("I", sorted({ids[t] for t in d[field]})))
            self.edges[ids[d["name"]]] = out

        # Check closure on individual declarations, never on the quotient.
        visited, todo = bytearray(len(rows)), [self.root]
        visited[self.root] = 1
        while todo:
            for t in chain(*self.edges[todo.pop()]):
                if not visited[t]:
                    visited[t] = 1
                    todo.append(t)
        require(all(visited), "unreachable rows in dump")
        domains = [rows[name][0] for name in ids]
        if len(ids) > 1 and len(set(domains)) == 1:
            for name, i in ids.items():
                role = "Headline" if i == self.root else "Lemmas" if rows[name][1] else "Definitions"
                domains[i] += "." + role
        self.owner, self.children, self.layers = partition(domains, self.edges)
        self.max_layer = self.layers[-1]
        self.members = [[] for _ in self.layers]
        for i, locus in enumerate(self.owner):
            self.members[locus].append(i)
        self.headline = 3 * len(ids)
        self.main = self.headline + 1
        helpers = sum(bool(out) for pair in self.edges for out in pair)
        self.methods = len(ids) + helpers + 2
        self.type_edges = sum(len(ty) for ty, _ in self.edges)
        self.proof_edges = sum(len(proof) for _, proof in self.edges)
        self.sites = helpers + self.type_edges + self.proof_edges + 2


def block(prefix, items, record=False):
    # Groups and assembly literals use different trailing-comma rules.
    line = prefix + " {" + (" " + ", ".join(items) if items else "") + " };\n"
    if len(line) - 1 <= 100:
        return line
    indent = "    " if record else ""
    entry = "\n" + indent + "    "
    return (prefix + " {" + entry + ("," + entry).join(items)
            + ("," if record else "") + "\n" + indent + "};\n")


def hale(g):
    """Expected bytes, including every guard, receiver, field, group and law."""
    yield "// Generated proof dependency graph. Names and edge kinds are in coverage.json.\n"
    for tag in EFFECTS:
        yield f"effect lean_{tag};\n"
    bounded = "    @bounded_by(depth)\n    fn "
    end = "    }\n"
    for locus, members in enumerate(g.members):
        yield f"@sealed\nlocus Theory_{locus} {{\n    params {{\n"
        for t in g.children[locus]:
            yield f"        dep_theory_{t}: Theory_{t} = Theory_{t} {{ }};\n"
        yield end
        for i in members:
            relations = list(zip(("statement", "proof"), g.edges[i]))
            methods = [f"        self.{kind}_{i}(depth);\n" for kind, out in relations if out]
            yield bounded + f"decl_{i}(depth: Int) {{\n" + ("".join(methods) or "        let _ = depth;\n") + end
            for kind, out in relations:
                if not out:
                    continue
                body = [bounded, f"{kind}_{i}(depth: Int) {{\n", "        if depth <= 0 { return; }\n"]
                for t in out:
                    target = g.owner[t]
                    receiver = "" if target == locus else f"dep_theory_{target}."
                    body.append(f"        self.{receiver}decl_{t}(depth - 1);\n")
                yield "".join(body) + end
        yield "}\n"
    owner = g.owner[g.root]
    yield "@bounded_by(depth)\nfn headline_entry(tower: ProofArchitecture, depth: Int) {\n"
    yield f"    tower.root_theory_{owner}.decl_{g.root}(depth);\n}}\n"
    yield "group headline = { headline_entry };\ngroup horizon_loci = { } may_be_empty;\n"
    names = [f"Theory_{i}" for i in range(len(g.layers))]
    yield block("group theory_loci =", names)
    start = 0
    for k in range(g.max_layer):
        stop = bisect_right(g.layers, k)
        yield block(f"group layer_{k}_loci =", names[start:stop])
        yield block(f"group upper_from_{k+1}_loci =", names[stop:])
        start = stop
    yield "constitution ProofLaw {\n    theories_are_sealed: require sealed(all theory_loci);\n"
    yield "    horizon_is_quarantined: forbid reaches(headline, effects(lean_hole)) avoiding horizon_loci;\n"
    for k in range(g.max_layer):
        yield f"    layer_{k}_no_upward: forbid reaches(layer_{k}_loci, upper_from_{k+1}_loci);\n"
    yield "}\nmain locus ProofArchitecture {\n    claims {\n        adopt ProofLaw;\n"
    for tag in EFFECTS:
        yield f"        no_{tag}: forbid reaches(headline, effects(lean_{tag}));\n"
    yield "    }\n    params {\n"
    yield f"        root_theory_{owner}: Theory_{owner} = Theory_{owner} {{ }};\n"
    yield "    }\n}\nfn main() {\n"
    for i, kids in enumerate(g.children):
        fields = [f"dep_theory_{j}: dep_theory_{j}" for j in kids]
        yield block(f"    let dep_theory_{i} = Theory_{i}", fields, True)
    yield f"    let tower = ProofArchitecture {{ root_theory_{owner}: dep_theory_{owner} }};\n"
    yield "    headline_entry(tower, 1);\n}\n"


def member_rows(g):
    for i, ((ty, proof), locus) in enumerate(zip(g.edges, g.owner)):
        layer = g.layers[locus]
        yield 3 * i, locus, layer
        if ty:
            yield 3 * i + 1, locus, layer
        if proof:
            yield 3 * i + 2, locus, layer


def site_rows(g):
    ranks = [g.layers[o] for o in g.owner]
    for i, pair in enumerate(g.edges):
        base, layer = 3 * i, ranks[i]
        for k, out in enumerate(pair, 1):
            if out:
                yield base, base + k, layer, 0
        for k, out in enumerate(pair, 1):
            for t in out:
                target = ranks[t]
                if target > layer:
                    raise ValueError(f"upward call from {i} to {t}")
                yield base + k, 3 * t, target, layer - target
    free = g.max_layer + 1
    yield g.headline, 3 * g.root, ranks[g.root], free - ranks[g.root]
    yield g.main, g.headline, free, 0


def natural(n):
    alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
    out = ""
    while n >= 32:
        n, digit = divmod(n, 32)
        out += alphabet[32 + digit]
    return out + alphabet[n]


def packed(g):
    enc = [natural(i) for i in range(g.main + 1)]
    yield "import TowerData\n\ndef data : HaleTower.Data := {\n"
    yield f"  layers := {g.max_layer}\n  main := {g.main}\n  headline := {g.headline}\n"
    for label, rows, expected in (
        ("loci", enumerate(g.layers), len(g.layers)),
        ("members", member_rows(g), g.methods - 2),
        ("sites", site_rows(g), g.sites),
    ):
        yield f"  {label} := [\n"
        total = 0
        while batch := list(islice(rows, 8192)):
            total += len(batch)
            encoded = "".join(enc[n] for row in batch for n in row)
            comma = "," if total < expected else ""
            yield f'    "{encoded}"{comma}\n'
        require(total == expected, f"{label} count mismatch")
        yield "  ]\n"
    yield "}\n"


def compare(path, blocks):
    digest, offset = hashlib.sha256(), 0
    with path.open("rb") as file:
        for block_text in blocks:
            expected = block_text.encode("ascii")
            actual = file.read(len(expected))
            if actual != expected:
                delta = next((i for i, (a, b) in enumerate(zip(actual, expected)) if a != b), len(actual))
                raise ValueError(f"{path.name} mismatch at byte {offset + delta}, "
                                 f"expected {expected[delta:delta+50]!r}, found {actual[delta:delta+50]!r}")
            digest.update(actual)
            offset += len(actual)
        require(not file.read(1), f"extra bytes in {path.name}")
    return digest.hexdigest()


def digest_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as f:
        while data := f.read(1024 * 1024):
            digest.update(data)
    return digest.hexdigest()


def replay(app, root, package):
    package = package.resolve()
    manifest = json.loads((package / "MANIFEST.json").read_text("utf-8"), object_pairs_hook=obj)
    require(manifest["root"] == root, "manifest root mismatch")
    g = Graph(app / "declarations.jsonl", root, manifest["dump_sha256"])
    report = {"root": root, "declarations": len(g.edges), "methods": g.methods,
              "sites": g.sites, "loci": len(g.layers), "layers": g.max_layer + 1}
    for key, expected in report.items():
        require(type(manifest[key]) is type(expected) and manifest[key] == expected,
                f"manifest {key} mismatch")
    claims = (["no_" + tag for tag in EFFECTS]
              + ["theories_are_sealed", "horizon_is_quarantined"]
              + [f"layer_{i}_no_upward" for i in range(g.max_layer)])
    runs = [x + "_runs" for x in claims if x != "theories_are_sealed"]
    require(manifest["schema"] == 1 and manifest["mode"] == "closed-unfolded-tower"
            and manifest["derivation"] == "derivation_checked"
            and manifest["claims"] == claims and manifest["execution_theorems"] == runs,
            "incomplete claim inventory")
    require(manifest["statement_edges"] == g.type_edges and manifest["proof_edges"] == g.proof_edges
            and manifest["ownership"] == sum(map(len, g.children)), "wrong edge counts")
    source = compare(app / "main.hl", hale(g))
    require(source == manifest["hale_sha256"], "main.hl digest mismatch")
    files = manifest["files"]
    require(isinstance(files, dict) and {"Data.lean", "Claims.lean", "Tower.lean",
            "TowerData.lean", "HaleCore.lean", "lean-toolchain"} <= files.keys(),
            "missing proof sources")
    for name, digest in files.items():
        rel = Path(name)
        require(not rel.is_absolute() and rel.as_posix() == name and ".." not in rel.parts,
                "invalid manifest file path")
        path = package / name
        require(path.resolve().is_relative_to(package) and path.is_file(), "missing or external package file")
        actual = compare(path, packed(g)) if name == "Data.lean" else digest_file(path)
        require(actual == digest, f"{name} digest mismatch")
    report.update(dump_sha256=manifest["dump_sha256"], hale_sha256=source, data_sha256=files["Data.lean"],
                  package_files=len(files), ownership=sum(map(len, g.children)),
                  type_edges=g.type_edges, proof_edges=g.proof_edges, memberships=g.methods - 2,
                  groups=3 + 2 * g.max_layer, claims=len(EFFECTS) + 2 + g.max_layer, result="matches")
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit("usage: python3 scripts/check-lean-tower.py APP ROOT PACKAGE")
    try:
        replay(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]))
    except (OSError, ValueError, KeyError, TypeError, OverflowError, IndexError) as error:
        sys.exit(f"replay failed: {error}")
