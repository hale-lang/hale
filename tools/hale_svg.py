#!/usr/bin/env python3
"""Render a Hale source snippet to a syntax-highlighted SVG.

GitHub renders READMEs with its own highlighter (Linguist), which has no
`hale` language and won't run our highlight.js — so a ```hale block shows
plain. This produces a colored SVG of a snippet to embed as an image, with
the same keyword set + theme as the docs site (docs/hale-highlight.js) and
the tree-sitter grammar in pond/heron.

    tools/hale_svg.py <input.hl> <output.svg>

Regenerate the README hero with
`python3 tools/hale_svg.py assets/readme/matchmaker.hl assets/readme/matchmaker.svg`.
The SVG is self-contained (its own dark background), so it reads well on
both GitHub light and dark themes.
"""
import html
import re
import sys

# Keyword set — generated from the compiler's canonical list, not edited
# by hand. Source: crates/hale-syntax/src/keywords.rs.
# BEGIN GENERATED KEYWORDS — regen: `cargo test -p hale-syntax --test keyword_sync` (UPDATE_KEYWORDS=1 to bless).
KEYWORDS = set(
    "accept across adopt always and api approx as as_parent_for at avoiding before bindings birth birth_check block born bound break bubble bus cap capacity captures ceil chunked claims clamp clearable closure concurrent connect conserves const constitution consume continue contract cooperative core cores count cover cross_machine decreases deliver delivered discard dissolve distinct domain drain drop duration during edges else ended epoch eventually except explicit expose extends fail fair fallible fixed_cell fleet floor fn for forbid group half_even half_up heap holds host if import in includes indexed_by inferred inline interface intra_machine intra_process invariant l3 let listen locus main match may_be_empty mut node of on on_failure on_full on_overflow or ordered_by origin params payload pending persists_through pinned placement point pool principal prod projection publish published quantity quarantine raise ran range reaches recognition refuse release reorganize replicas require requires reserve resets_on resets_per_epoch restart restart_in_place return rich ring_layout role round rpc run runs_under seed self sending shared_slab shm_ring slot_count spillover subject subscribe sum summary_only teardown terminate tick tier tokens topic topology trunc type under unit unix until via violate wait where while with within wrap yield zero_copy".split()
)
# END GENERATED KEYWORDS
LITERALS = {"true", "false", "nil"}

# GitHub-dark theme (renders well over the SVG's own dark background on
# both GitHub light + dark).
THEME = {
    "bg": "#0d1117",
    "default": "#c9d1d9",
    "keyword": "#ff7b72",
    "literal": "#79c0ff",
    "type": "#ffa657",
    "string": "#a5d6ff",
    "number": "#79c0ff",
    "comment": "#8b949e",
    "meta": "#d2a8ff",
}

FONT = "ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, monospace"
FONT_SIZE = 13.5
CHAR_W = FONT_SIZE * 0.601  # monospace advance
LINE_H = 21.0
PAD_X = 16.0
PAD_Y = 14.0

TOKEN_RE = re.compile(
    r"""(?P<comment>//[^\n]*)
      | (?P<string>"(?:\\.|[^"\\])*")
      | (?P<meta>@[A-Za-z_][A-Za-z0-9_]*)
      | (?P<number>\b0[xXoObB][0-9a-fA-F_]+\b
                  | \b\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?d?\b)
      | (?P<quantity>(?P<magnitude>\b\d[\d_]*)(?P<unit>[A-Za-z]\w*)\b)
      | (?P<ident>[A-Za-z_][A-Za-z0-9_]*)
      | (?P<ws>\s+)
      | (?P<other>.)""",
    re.VERBOSE,
)

# A unit name is coloured as a type (GH #1076), as in docs/hale-highlight.js.
# No highlighter knows the catalogue, so the rule is positional: a quantity
# literal's suffix (the `quantity` token above), the names of a `unit`
# declaration, a denomination after `in` or an `origin:`, and the target of
# `.in(…)` / `.split(…)`. Each group below names a unit identifier's start.
NAME = r"[A-Za-z_]\w*"
UNIT_POSITION_RES = [
    re.compile(
        rf"^\s*unit\s+(?P<u>{NAME})\s*"
        rf"(?:=\s*(?:\d[\d_]*\s*/\s*)?\d[\d_]*(?:\s*(?P<v>{NAME}))?\s*)?;"
    ),
    re.compile(rf"\b[A-Z]\w*\s+in\s+(?:\d[\d_]*\s+)?(?P<u>{NAME})"),
    re.compile(rf"\borigin\s*:\s*-?\s*\d[\d_]*\s+(?P<u>{NAME})"),
    re.compile(rf"\.(?:in|split)\(\s*(?:\d[\d_]*\s+)?(?P<u>{NAME})\s*\)"),
]


def unit_starts(line):
    """The columns where an identifier in a unit position starts."""
    starts = set()
    for pat in UNIT_POSITION_RES:
        for m in pat.finditer(line):
            for name, value in m.groupdict().items():
                if value is not None:
                    starts.add(m.start(name))
    return starts


def classify(kind, text):
    if kind == "comment":
        return "comment"
    if kind == "string":
        return "string"
    if kind == "meta":
        return "meta"
    if kind == "number":
        return "number"
    if kind == "ident":
        if text in KEYWORDS:
            return "keyword"
        if text in LITERALS:
            return "literal"
        if text[:1].isupper():
            return "type"
    return "default"


def render(src):
    lines = src.rstrip("\n").split("\n")
    max_len = max((len(ln) for ln in lines), default=0)
    width = max_len * CHAR_W + 2 * PAD_X
    height = len(lines) * LINE_H + 2 * PAD_Y

    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width:.0f}" '
        f'height="{height:.0f}" viewBox="0 0 {width:.0f} {height:.0f}" '
        f'font-family="{FONT}" font-size="{FONT_SIZE}">',
        f'<rect width="{width:.0f}" height="{height:.0f}" rx="8" '
        f'fill="{THEME["bg"]}"/>',
    ]
    for i, line in enumerate(lines):
        y = PAD_Y + (i + 1) * LINE_H - 6
        spans = []
        units = unit_starts(line)
        for m in TOKEN_RE.finditer(line):
            kind = m.lastgroup
            text = m.group()
            if kind == "ws":
                spans.append(html.escape(text))
                continue
            if kind == "quantity":
                parts = [("number", m.group("magnitude")), ("type", m.group("unit"))]
            elif kind == "ident" and m.start() in units:
                parts = [("type", text)]
            else:
                parts = [(classify(kind, text), text)]
            for cls, part in parts:
                spans.append(f'<tspan fill="{THEME[cls]}">{html.escape(part)}</tspan>')
        out.append(
            f'<text xml:space="preserve" x="{PAD_X:.0f}" y="{y:.1f}">'
            + "".join(spans)
            + "</text>"
        )
    out.append("</svg>")
    return "\n".join(out) + "\n"


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: hale_svg.py <input.hl> <output.svg>")
    with open(sys.argv[1]) as f:
        src = f.read()
    with open(sys.argv[2], "w") as f:
        f.write(render(src))


if __name__ == "__main__":
    main()
