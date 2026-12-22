"""Measure a single-root Lean audit and run its project-local word translations.

Requires ijson (tested with 3.4.0.post0). Run inside the same trusted,
built Lake checkout as the audit. Membership is by module path
relative to --src. This script does not evaluate mathematics.
"""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import re
import subprocess

import ijson


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def cuts(graph, root, project):
    """Count other project rows lost when a declaration is removed.

    Immediate dominators by reverse postorder iteration (Cooper et al.).
    A dependency shared through another route is not attributed to a gate.
    """
    post = []
    seen = {root}
    parents = defaultdict(list)
    stack = [(root, iter(graph[root]))]
    while stack:
        node, edges = stack[-1]
        child = next(edges, None)
        if child is None:
            stack.pop()
            post.append(node)
            continue
        parents[child].append(node)
        if child not in seen:
            seen.add(child)
            stack.append((child, iter(graph[child])))
    if len(post) != len(graph):
        raise ValueError("Audit contains unreachable vertices")
    order = post[::-1]
    rank = {name: i for i, name in enumerate(order)}
    dom = {root: root}
    changed = True
    while changed:
        changed = False
        for n in order[1:]:
            ready = (p for p in parents[n] if p in dom)
            a = next(ready)
            for b in ready:
                while a != b:
                    if rank[a] > rank[b]:
                        a = dom[a]
                    else:
                        b = dom[b]
            if dom.get(n) != a:
                dom[n] = a
                changed = True
    counts = Counter()
    for node in post[:-1]:
        counts[dom[node]] += (node in project) + counts[node]
    return counts


def inventory(path):
    """Keep the header and ownership map, streaming the large member array."""
    header = ijson.common.ObjectBuilder()
    owners = {}
    symbols = defaultdict(set)
    layers = {}
    omitted = 0
    with path.open("rb") as f:
        def events():
            for prefix, event, value in ijson.parse(f):
                if not prefix.startswith("declarations."):
                    header.event(event, value)
                yield prefix, event, value

        for row in ijson.items(events(), "declarations.item"):
            name, owner = row["name"], row["locus"]
            if name in owners or layers.setdefault(owner, row["layer"]) != row["layer"]:
                raise ValueError(f"Duplicate name or inconsistent layer for {name}")
            owners[name] = owner
            symbols[owner].add(row["symbol"])
            omitted += bool(row.get("signature_omitted"))
    report = header.value
    if len(owners) != report["reachable_symbols"] or sum(map(len, symbols.values())) != report["projected_nodes"]:
        raise ValueError("Wrong declaration count")
    loci = {locus["symbol"]: locus for locus in report.pop("loci")}
    if set(loci) != layers.keys():
        raise ValueError("Wrong owner set")
    for name, locus in loci.items():
        if set(locus["declarations"]) != symbols[name] or layers[name] != locus["layer"]:
            raise ValueError(f"Inconsistent locus inventory for {name}")
    return report, owners, loci, omitted


def evidence(row):
    # Older dumps may lack proposition slot metadata altogether.
    slots = row.get("hypotheses")
    return Counter(
        hypotheses=len(slots or []),
        hypotheses_missing=int(row["kind"] == "theorem" and slots is None),
        hypotheses_incomplete=int(row.get("hypotheses_incomplete", False)),
        bindings=len({(b["consumer"], b["index"], b["provider"])
                      for b in row.get("bindings", [])}),
    )


def inspect_cone(directory, source):
    report, owners, loci, omitted = inventory(directory / "coverage.json")
    root = report["root"]
    if not root or report["schema"] != 1:
        raise ValueError("Expected a Schema 1 single-root audit")
    dump = directory / "declarations.jsonl"
    if sha(directory / "main.hl") != report["hale_sha256"] or sha(dump) != report["dump_sha256"]:
        raise ValueError("Stale audit files")
    source_modules = {".".join(p.relative_to(source).with_suffix("").parts)
                      for p in source.rglob("*.lean")}
    # An external helper can lead back to a project declaration. Keep
    # every path, sharing compact integer IDs across adjacency lists.
    vertex = {name: i for i, name in enumerate(owners)}
    graph = dict.fromkeys(vertex.values(), ())
    local = {}
    edge_counts = Counter()
    total = Counter()
    project = Counter()
    modules = set()
    calls = defaultdict(set)
    with dump.open("rb") as f:
        for line in f:
            if not line.strip():
                continue
            d = json.loads(line)
            if d["name"] not in owners:
                continue
            owner = owners[d["name"]]
            graph[vertex[d["name"]]] = sorted(
                {vertex[n] for n in d["type_uses"] + d["proof_uses"]}
            )
            modules.add(d["module"])
            if d["kind"] == "lemma":
                d["kind"] = "theorem"
            counts = evidence(d)
            total.update(counts)
            for key in ("type_uses", "proof_uses"):
                edge_counts[key] += len(set(d[key]))
                calls[owner].update(owners[n] for n in d[key] if owners[n] != owner)
            if d["module"] in source_modules:
                local[d["name"]] = d
                project.update(counts)
    if (report["type_edges"], report["proof_edges"]) != (
            edge_counts["type_uses"], edge_counts["proof_uses"]):
        raise ValueError("Edge counts differ from the original declarations")
    for name, locus in loci.items():
        layer = max((loci[c]["layer"] + 1 for c in calls[name]), default=0)
        if set(locus["callees"]) != calls[name] or layer != locus["layer"]:
            raise ValueError(f"Inconsistent direct edges for {name}")
    if root not in local:
        raise ValueError("Root module not found in --src")
    dominated = cuts(graph, vertex[root], {vertex[n] for n in local})
    waists = sorted(
        (-dominated[vertex[n]], n) for n, d in local.items()
        if n != root and d["kind"] == "theorem" and dominated[vertex[n]]
    )
    local_roots = {n: (d["kind"], d["module"]) for n, d in local.items()
                   if d["kind"] in ("def", "theorem")}
    shared = Counter(n for d in local.values() for n in set(d["proof_uses"])
                     if n != d["name"] and n in local and local[n]["kind"] == "theorem")
    result = {key: report[key] for key in ("root", "mode", "fold_imports", "dump_sha256",
              "hale_sha256", "reachable_symbols", "projected_nodes", "type_edges", "proof_edges",
              "holes", "flagged", "closed_over_dump")}
    result.update(
        modules=len(modules),
        layer_sizes=Counter(locus["layer"] for locus in loci.values()), loci=len(loci),
        horizon_loci=sum(locus["kind"] == "horizon" for locus in loci.values()),
        merged_clusters=sum(len(locus["domains"]) > 1 for locus in loci.values()),
        ownership_edges=sum(map(len, calls.values())),
        omitted_previews=omitted, project_rows=len(local),
        project_modules=len({d["module"] for d in local.values()}),
        project_kinds=Counter(d["kind"] for d in local.values()),
        root_bindings=local[root].get("bindings", []),
        project_shared_theorems=sum(n > 1 for n in shared.values()),
        most_reused_project_theorems=[
            dict(theorem=k, consuming_declarations=v)
            for k, v in sorted(shared.items(), key=lambda x: (-x[1], x[0]))[:10] if v > 1
        ],
        narrow_waists=[dict(theorem=n, other_project_rows_cut_off=-c) for c, n in waists[:10]],
    )
    result.update(total)
    result.update({"project_" + key: value for key, value in project.items()})
    return result, local_roots, local[root]["module"]


def batches(roots):
    """Separate compiler-generated private names, but submit both sets."""
    for prefix, private in (("batch", False), ("private", True)):
        names = sorted(n for n in roots if n.startswith("_private.") == private)
        for i in range(0, len(names), 4096):
            yield f"{prefix}-{i // 4096:04}", names[i:i + 4096]


def blocker(reason, expression):
    # Describe only nodes at the declaration's own outer type. A refusal
    # during helper expansion may use an index local to another declaration.
    match = re.fullmatch(r"expected a constant at node (\d+)", reason)
    if match:
        index = int(match[1])
        ty = expression["type"]
        nodes = expression["nodes"]
        if ty == index or (nodes[ty]["op"] == "forall" and nodes[ty]["type"] == index):
            node = nodes[index]
            if node["op"] == "sort":
                return "expected a constant, found sort " + node["level"]["op"]
            return "expected a constant, found " + node["op"]
    return re.sub(r" at node \d+$", "", reason)


def outcome(proof):
    verdict = proof["verdict"]
    if verdict == "violated":
        return "counterexample"
    if verdict == "uncertified":
        return proof.get("diagnostic", {}).get("kind", verdict)
    return verdict


def translations(roots, module, out, hale, replay):
    selected = set()
    tools = set()
    batch_count = 0
    lowered = Counter()
    failures = Counter()
    reasons = Counter()
    outcomes = Counter()
    for label, batch in batches(roots):
        batch_count += 1
        path = out / label
        if replay:
            command = ["--check-translation", path, "--module", module, *batch]
        else:
            command = ["--translate", "--module", module, *batch, "-o", path]
        subprocess.run([hale, "ingest-lean", *command], check=True)
        report = json.loads((path / "coverage.json").read_text())
        if (report["schema"] != 1 or report["module"] != module or report["mode"] != "translation"
                or report["roots"] != len(batch)):
            raise ValueError(f"Translation inventory mismatch in {path}")
        actual = []
        refused = {}
        for d in report["declarations"]:
            if not d["root"]:
                continue
            name = d["name"]
            actual.append(name)
            if roots[name] != (d["kind"], d["module"]):
                raise ValueError(f"Kind or module changed for {name}")
            if d["status"] == "unsupported":
                failures[d["failure_stage"]] += 1
                refused[name] = d["reason"]
            elif d["status"] == "translated":
                lowered[d["kind"]] += 1
                if d["kind"] == "theorem":
                    outcomes[outcome(d["independent_proof"])] += 1
            else:
                raise ValueError(f"Unknown translation status for {name}")
        if (report["unsupported_roots"] != len(refused)
                or report["translated_roots"] != len(batch) - len(refused)):
            raise ValueError(f"Translation totals differ in {path}")
        expressions = []
        with (path / "expressions.jsonl").open("rb") as f:
            for line in f:
                expression = json.loads(line)
                if expression["root"]:
                    n = expression["name"]
                    if roots[n] != (expression["kind"], expression["module"]):
                        raise ValueError(f"Expression ownership changed for {n}")
                    expressions.append(n)
                    tools.add((expression["lean_version"], expression["lean_revision"]))
                    if n in refused:
                        reasons[blocker(refused[n], expression)] += 1
        if sorted(actual) != batch or sorted(expressions) != batch:
            raise ValueError(f"Root inventory mismatch in {path}")
        selected.update(actual)
    if selected != roots.keys() or len(tools) != 1:
        raise ValueError("Missing selection or inconsistent Lean toolchains")
    version, revision = tools.pop()
    return dict(lean_version=version, lean_revision=revision, batches=batch_count,
                selected=Counter(kind for kind, _ in roots.values()),
                translated={k: lowered[k] for k in ("def", "theorem")},
                failure_stages=failures, independent_claims=sum(outcomes.values()),
                independent_proof=outcomes,
                ranked_first_blockers=[dict(reason=why, candidates=count)
                                       for why, count in sorted(reasons.items(),
                                                               key=lambda x: (-x[1], x[0]))])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audit", type=Path)
    parser.add_argument("translations", type=Path)
    parser.add_argument("--src", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--hale", default="hale", help="Path to the Hale executable")
    parser.add_argument("--replay", action="store_true",
                        help="Recheck existing batches against the compiled project")
    args = parser.parse_args()
    audit, roots, module = inspect_cone(args.audit, args.src)
    if not args.replay:
        args.translations.mkdir(parents=True, exist_ok=False)
    results = translations(roots, module, args.translations, args.hale, args.replay)
    data = dict(architecture=audit, translation=results)
    args.output.write_text(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + "\n")


if __name__ == "__main__":
    main()
