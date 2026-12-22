#!/usr/bin/env python3
"""Account for every selected Lean declaration and recheck projected statements.

Run in the trusted, built Lake project. The inventory is a JSON object mapping
each selected Lean name to [kind, module]. Each chunk-*.jsonl is a complete
extraction from Expressions.lean --kernel. Use a fresh output directory.
"""
import argparse
import hashlib
import json
import subprocess
from collections import Counter, defaultdict
from itertools import zip_longest
from pathlib import Path


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(items):
    obj = dict(items)
    require(len(obj) == len(items), "duplicate JSON key")
    return obj


def parse(raw):
    return json.loads(raw, object_pairs_hook=unique)


def digest(raw):
    return hashlib.sha256(raw.rstrip(b"\r\n")).hexdigest()


def read_survey(inventory, pairs):
    rows = {}
    for chunk, survey in pairs:
        with chunk.open("rb") as extracted, survey.open("rb") as reports:
            for expr, result in zip_longest(extracted, reports):
                require(expr and result, f"unequal row counts in {chunk.name}")
                r = parse(result)
                name = r["name"]
                require(name not in rows, f"duplicate root {name}")
                require(inventory.get(name) == [r["kind"], r["module"]], f"unexpected root {name}")
                require(digest(expr) == r["expression_sha256"], f"extraction mismatch for {name}")
                require(r["structural_roundtrip"] is True and r["correspondence"] == "unchecked"
                        and r["representation"] in ("syntax", "typed"), f"invalid survey for {name}")
                require("independent_proof" not in r or
                        r["independent_proof"]["verdict"] == "uncertified", f"unverified verdict for {name}")
                if r["kind"] == "theorem":
                    if r["representation"] == "syntax":
                        require(r.get("failure_stage") == "annotation" and not r.get("projected"),
                                f"lost annotation error for {name}")
                    elif not r.get("projected"):
                        require(r.get("failure_stage") == "projection", f"missing refusal for {name}")
                rows[name] = r
    require(rows.keys() == inventory.keys() and rows, "missing selected roots")
    return rows


def checked_batch(rows, names, package):
    """Join by name and exact original extraction, never by a batch ordinal."""
    expected = set(names)
    coverage = parse((package / "coverage.json").read_bytes())
    require(coverage["index_proofs"]["status"] == "complete"
            and coverage["structural_roundtrip"] is True, "incomplete compiled proof run")
    raw = {}
    with (package / "expressions.jsonl").open("rb") as expressions:
        for line in expressions:
            name = parse(line)["name"]
            require(name not in raw, f"duplicate compiled expression {name}")
            raw[name] = digest(line)
    require(raw.keys() == expected, "re-extraction selection changed")
    for result in coverage["declarations"]:
        name = result["name"]
        require(name in expected, f"unexpected compiled proof root {name}")
        expected.remove(name)
        r = rows[name]
        require(raw[name] == r["expression_sha256"] and result["status"] == "typed"
                and result["kind"] == r["kind"] and result["module"] == r["module"],
                f"re-extraction changed {name}")
        if r.get("candidate"):
            pair = result["correspondence"]
            require(pair["name"] == name, f"correspondence identity mismatch for {name}")
            if pair["corresponds"] is True:
                proof = result["independent_proof"]
                require(proof == {"verdict": "holds", "theorem": pair["candidate"]},
                        f"unchecked candidate for {name}")
                r["independent_proof"] = proof
                r["correspondence"] = "matched"
            else:
                require(pair["corresponds"] is False and result["failure_stage"] == "correspondence"
                        and "independent_proof" not in result, f"invalid mismatch for {name}")
                r.update(failure_stage="correspondence", correspondence="mismatch")
            r["pair"] = pair
        else:
            require(r["independent_proof"] == result["independent_proof"]
                    and "correspondence" not in result, f"changed diagnostic for {name}")
        r["package"] = package.name
    require(not expected, "missing compiled proof roots")


def summarize(rows):
    kinds = defaultdict(Counter)
    representations = Counter()
    correspondence = Counter()
    recovery = Counter({k:0 for k in ("holds", "unsupported", "unresolved", "exhausted",
                                     "counterexample", "no_verdict_annotation",
                                     "no_verdict_projection", "no_verdict_correspondence")})
    correspondence.update({"matched":0, "mismatch":0, "unchecked":0})
    refusals = Counter()
    names = []
    for name, r in rows.items():
        kind = kinds[r["kind"]]
        kind["selected"] += 1
        kind[r["representation"]] += 1
        kind["structural_roundtrip"] += 1
        kind["syntax_nodes"] += r["syntax_nodes"]
        kind["scoped_occurrences"] += r["occurrences"]
        if r["kind"] != "theorem":
            continue
        representations[r["representation"]] += 1
        correspondence[r["correspondence"]] += 1
        if "failure_stage" in r:
            stage = r["failure_stage"]
            require(stage in ("annotation", "projection", "correspondence"), "unknown refusal")
            refusals[stage, r.get("reason", "statement mismatch")] += 1
            recovery["no_verdict_" + stage] += 1
        else:
            proof = r["independent_proof"]
            if proof["verdict"] == "holds":
                require(r["correspondence"] == "matched", "proof without correspondence")
                recovery["holds"] += 1
                names.append(name)
            else:
                diagnostic = proof.get("diagnostic", {})
                status = diagnostic.get("kind", proof["verdict"])
                recovery[status] += 1
                refusals["discovery", status] += 1
    selected = kinds["theorem"]["selected"]
    require(sum(representations.values()) == sum(correspondence.values()) ==
            sum(recovery.values()) == selected and sum(refusals.values()) + len(names) == selected,
            "incomplete theorem accounting")
    # These are transparent spelling counts only. Never exempt helper names
    # or identify mathematical equivalence by name.
    markers = ("._proof_", "._simp_")
    def spelling(n):
        return any(m in n for m in markers)

    return dict(kinds=kinds, selected=len(rows), theorems=selected,
                proof_names=dict(private_prefix=sum(n.startswith("_private.") for n in names),
                                 helper_marker=sum(spelling(n) for n in names),
                                 without_helper_marker=sorted(n for n in names if not spelling(n))),
                theorem_representation=representations, statement_correspondence=correspondence,
                projected=sum(r.get("projected", False) for r in rows.values()),
                candidates=sum(r.get("candidate", False) for r in rows.values()),
                proof_recovery=recovery, proved=sorted(names),
                scope="First refusals are upper bounds. A later refusal can still prevent translation.",
                ranked_first_refusals=[dict(stage=k[0], reason=k[1], roots=v)
                    for k, v in sorted(refusals.items(), key=lambda x: (-x[1], x[0]))])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hale", required=True, type=Path)
    parser.add_argument("--module", required=True)
    parser.add_argument("--inventory", required=True, type=Path)
    parser.add_argument("--chunks", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--reuse-survey", type=Path,
                        help="Reuse this trusted survey run after checking the input line digests")
    parser.add_argument("--batch-size", type=int, default=64)
    args = parser.parse_args()
    require(args.batch_size > 0, "invalid proof batch size")
    args.out.mkdir()
    survey = args.reuse_survey or args.out / "survey"
    if not args.reuse_survey:
        survey.mkdir()
    run = [str(args.hale.resolve()), "ingest-lean"]
    pairs = []
    for chunk in sorted(args.chunks.glob("chunk-*.jsonl")):
        dest = survey / chunk.name
        if not args.reuse_survey:
            subprocess.run(run + ["--survey-kernel", chunk, "-o", dest], check=True)
        pairs.append((chunk, dest))
    rows = read_survey(parse(args.inventory.read_bytes()), pairs)
    projected = sorted(n for n, r in rows.items() if r.get("projected"))
    for i in range(0, len(projected), args.batch_size):
        batch = projected[i:i + args.batch_size]
        package = args.out / f"proofs-{i:06d}"
        selection = ["--prove", "--module", args.module, *batch]
        subprocess.run(run + ["--kernel", *selection, "-o", package], check=True)
        subprocess.run(run + ["--check-kernel", package, *selection], check=True)
        checked_batch(rows, batch, package)
    summary = summarize(rows)
    summary["inventory_sha256"] = hashlib.sha256(args.inventory.read_bytes()).hexdigest()
    with (args.out / "declarations.jsonl").open("w", encoding="utf-8") as f:
        for n in sorted(rows):
            print(json.dumps(rows[n], ensure_ascii=False, sort_keys=True), file=f)
    summary["declarations_sha256"] = hashlib.sha256((args.out / "declarations.jsonl").read_bytes()).hexdigest()
    (args.out / "coverage.json").write_text(
        json.dumps(summary, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps({k: summary[k] for k in ("selected", "theorems", "projected",
                                             "candidates", "proof_recovery")}, sort_keys=True))


if __name__ == "__main__":
    main()
