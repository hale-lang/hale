# Dynamic DEFLATE block evidence

[`dynamic_block.hl`](../tests/lean/verification/dynamic_block.hl) reads one
dynamic DEFLATE block. `dynamic` accepts a `Tape` beginning at BFINAL.
`dynBlock` starts at bit zero of the packed `Octets` and uses the low
eight bits of each cell. Both produce a `Plan`. A literal emits a byte.
Each copy reads one byte from the current history at the specified
distance, including any bytes just copied. `dynDecode` returns the bounded
prefix followed by its status.

The parser accepts either final flag and stores the unread suffix at a
successful `Action::Boundary`. The standalone observation stops at that
marker and starts with an empty history. The [framed reader](../tests/lean/verification/zlib.hl)
uses the same [library](../tests/lean/verification/deflate) with the
stricter count check. It resumes from the suffix of a nonfinal block
and shares history across blocks.

## Format and errors

Ordinary fields arrive low bit first. Huffman prefixes arrive high bit
first. The reader uses the count fields and permutation in
[RFC 1951 §3.2.7](https://www.rfc-editor.org/rfc/rfc1951.html#section-3.2.7).
The RFC path accepts up to 32 distance lengths and rejects any attempt
to use symbol 30 or 31. `strict` selects the usual [zlib count check](https://github.com/madler/zlib/blob/develop/inflate.c)
of at most 30 entries. Both validate the code-length tree before
consuming the encoded lengths.

The decoder stores earlier widths in reverse order. Symbol 16 reuses
the last one. Symbols 17 and 18 supply zeros. All three check their
run against the combined remaining count. A run may cross the split
between literal and distance widths. The split occurs only after the
combined count is exhausted.

A nonzero width `w` covers `2^(15-w)` entries in a conceptual 15-bit
table. The total must not exceed 32768. A smaller total is rejected
except for a single one-bit literal or distance symbol, or an empty
distance alphabet. The end symbol must have nonzero width. A match
cannot use the empty distance alphabet. These rules follow the
[table checks in zlib](https://github.com/madler/zlib/blob/develop/inftrees.c).
The dictionary stores only each code's width and left endpoint. The
endpoint counts the area of all shorter codes and all prior symbols of
the same length.

| Terminal | Observation |
| --- | --- |
| End | The end marker was read. |
| Short | More bits were needed. |
| Header | The block type, counts, code-length data or tree validation failed. |
| Reserved | No code matched or the selected symbol is forbidden. |
| Distance | The requested history byte does not exist. |
| Full | The next valid byte exceeds output space. |

A bad history lookup takes precedence over a full buffer on that byte.
A full buffer still permits an end marker. Truncation and failure keep
the already emitted prefix.

## What replay checks

The compiler uses the regular scalar and structural `refines` machinery.
The law names identify observations rather than proof strategies.

| Claims | Checked observations |
| --- | --- |
| `counts`, `limits` | The compact 14-bit field equals the three separate extractions, and the two count constraints agree for every cap. |
| `contribution`, `kraft` | Each four-bit width's weight agrees with the reference table. Accumulator traversal agrees with recursive summation over arbitrary lists. |
| `malformed` | The area, singleton count and alphabet kind determine the same complete, oversubscribed or incomplete status. |
| `checked_runs` | Repeat tags, extra bits, previous width and remaining room determine the same failure or packed count and width for every signed input. |
| `batch_size` | For every prior list and command word, the observed count after inserting the batch is the original count plus the eight-bit count field. |
| `batch_widths` | For every prior list and command word, the number of occurrences of the requested width increases by the same eight-bit count. |
| `shorter_area`, `earlier_symbols` | For every list and queried width, the running area and rank agree with recursive summation over all shorter entries and preceding equal-width symbols respectively. |
| `canonical_entries`, `matched` | Sparse construction agrees with the canonical entry traversal. Lookup preserves the selected symbol, pending prefix or invalid code. |
| `width_limit` | Literal prefix extraction preserves every returned width and is bounded by the requested count. |
| `bounded` | For every packed input, including malformed input, and every room word, streaming agrees with scalar expansion followed by truncation. The output length is bounded by the unsigned room. |

The count law follows the actual call from `prepend` through the eight
conditional emission stages and the helpers that double a run. The
compiler proves each helper's change on arbitrary existing input. The
count field is bits 4 through 11. All eight bits are checked together.
The second batch law uses the four low bits of the same command as
a query. It counts matching widths through the same helpers, requiring
that query to stay fixed in all recursive calls. Both observations use
wrapping word arithmetic. Neither asserts ordered sequence equality or
a bound on the full header.

A separate program, `tests/lean/verification/repeat_runs.hl`, imports
the same builders. Its generated `ordered_` equations describe the
actual sequences. For `prepend`, the compiler proves repetition of
the exact low-four-bit width on the original list, with the eight-bit
count above. For `copies` it proves repetition of the copy constructor
with the supplied distance on the original plan, using the low nine
count bits. These theorems cover arbitrary suffixes. They do not show
that a wire command is legal or that a given history has that distance.

The first capacity theorem concerns emitted output. The second concerns
the literal-width prefix. Neither bounds the size of the plan, the
runtime stack or physical memory. Word arithmetic wraps. For the
dictionary, at most 318 transmitted widths of at most 16384 entries
each fit easily in one word. The general sum theorem itself is a word
identity.

The two decoders share the parser. Their equality cannot detect a
common parsing error. For example, changing the ordering key breaks
`canonical_entries` while the stream comparison can still pass.
The local contracts do not amount to an independently proved full RFC
parser, a proof of every intermediate cursor, or a compressor round trip.
The checked execution starts at the extracted typed equations. Source
extraction and runtime representation remain trusted until separately
validated. Running the block reader on either backend supplies no artifact
proof.

## Reproduction

```sh
source_file=tests/lean/verification/dynamic_block.hl
hale run "$source_file"
hale verify "$source_file" --lean dynamic --lean-derive
hale verify "$source_file" --lean-derive --check-lean dynamic
hale ingest-lean --fold-imports --package dynamic -o dynamic-audit
cargo test --release -p hale-cli --test lean_verify -- structural::dynamic
```

The regression changes eight independent aspects of the reader and
checks the surviving certificates. A further change drops half of a
64-cell run. Both readers continue to agree, while the two batch
observations lose their certificates and the 138-cell runtime check
fails. Changing only the inserted value preserves `batch_size` and
invalidates `batch_widths`.
A separate zlib-produced stream
checks each prefix sum and status against the uncompressed bytes.
`python3 scripts/check-fixed-block.py` also checks mixed frames on native
and Wasm, including distance-one copies from a preceding stored block,
malformed later trees and truncation.
