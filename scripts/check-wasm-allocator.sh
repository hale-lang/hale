#!/usr/bin/env bash
# Replay a validated Wasm32 allocator without running the application.
set -euo pipefail
input=${1:?supply a Wasm32 module}
out=${2:?supply a fresh output directory}
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$(dirname "$out")"
mkdir "$out"
cp "$root/lean/HaleCore/lean-toolchain" "$out/"
head -c 524289 "$input" > "$out/input.wasm"
cd "$out"
n=$(wc -c <input.wasm)
if (( n > 524288 )); then
    echo "module exceeds the 512 KiB replay limit" >&2
    exit 1
fi
{
    for name in Wasm WasmModule WasmAllocator; do
        cat "$root/lean/Verification/$name.lean"
        echo
    done
    printf 'def linkedWasm : HaleWasm.Bytes := ⟨%d, 0x01' "$n"
    od -An -v -tx1 input.wasm | awk '{ for(i=1;i<=NF;i++) a[++n]=$i }
        END { while(n>0) printf "%s", a[n--] }'
    echo '⟩'
} > Artifact.lean
cat Artifact.lean "$root/lean/Verification/WasmCandidate.lean" > Candidate.lean
lean --run Candidate.lean > Body.txt
cat Body.txt "$root/lean/Verification/WasmAllocatorProof.lean" >> Artifact.lean
lean -DwarningAsError=true -o Artifact.olean Artifact.lean
digest() {
    if command -v sha256sum >/dev/null; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}
cat > MANIFEST.json <<EOF
{
  "target": "wasm32",
  "symbol": "lotus_arena_alloc",
  "callee": "lotus_arena_alloc_nolock",
  "sha256": "$(digest input.wasm)",
  "source_sha256": "$(digest Artifact.lean)",
  "toolchain": "$(cat lean-toolchain)",
  "evidence": "instruction-semantics",
  "roots": ["wasm_allocator_binding", "wasm_allocator"],
  "requires": ["validated module", "linker name map", "admitted Wasm semantics",
               "defined stable flag load", "unshared memory", "returning private allocator"],
  "open": ["private allocator body", "shared failure continuation", "caller size and alignment bounds"],
  "whole_program": false
}
EOF
