# Memory model

This document specifies Hale's memory model: how regions are
allocated, organized, and freed; how locus structure constrains
memory layout; how access between loci is mediated.

> **Naming note:** The language is **Hale**; the runtime
> substrate is called **lotus** ("lotus structure provides the
> memory hierarchy" below refers to the substrate concept, not
> the language). C-runtime symbols stay `lotus_*`.

## Foundational rule

**A locus owns a region. The region's lifetime is the locus's
lifetime. When the locus dissolves, the region is freed
wholesale.**

There is no garbage collector. There is no borrow checker. The
lotus structure provides the memory hierarchy for free; the
allocator just respects it.

## Hierarchy

Regions form a tree. The runtime root locus has a top-level
region. Each child locus's region is a *sub-region* of its
parent's region.

```
  root region
  ├── main's implicit-locus region
  │   ├── coordinator region
  │   │   ├── leaf-1 region
  │   │   ├── leaf-2 region
  │   │   └── leaf-3 region
  │   └── attribution-service region
  │       └── ...
  └── runtime services regions
```

A region's allocations are bounded above by its own size; sub-
regions allocated within count against the parent's budget.

Regions cannot escape their hierarchy: a value allocated in
leaf-1's region cannot be referenced by leaf-2 (lateral access
is blocked at the type system level; physical layout makes it
moot anyway since wholesale dissolution would invalidate cross-
region references).

## Per-projection-class allocation

A locus's projection class (rich / chunked / recognition) is
a **perspective-resolution commitment** — a declaration of
what observation granularity the locus serves to perspectives
one tower up. Rich serves named-child observation (fine
resolution); chunked serves chunk-level observation (mid
resolution); recognition serves population-level observation
(aggregate resolution — "represent as a curve," "as a
histogram," "as a count"). The allocator strategy below is a
*consequence* of the resolution commitment, not the
commitment itself — same syntactic source, three generated
implementations chosen to make observation at the declared
resolution cheap:

| Projection class | Allocator | Coordinatee model |
|---|---|---|
| **Rich** (proj_rich, N≈4–10) | Per-locus bump arena. | Coordinatees attached as small array; full state per coordinatee; freed wholesale on locus dissolution. Low churn expected. |
| **Chunked** (proj_chunked, N≈10–30) | Per-locus arena with **per-coordinatee sub-regions**. Each accept allocates a sub-region; each dissolution frees one wholesale. Bookkeeping slots reclaimed via free-list. | Typed-message-header per coordinatee; moderate churn supported. |
| **Recognition** (proj_recognition, N≈100–500) | Sub-mode-typed recpool selected at the locus declaration site (`fixed_cell`, `shared_slab`, `spillover`, or `summary_only`). v1 ships `fixed_cell` (bitmap-tracked fixed cells; child's arena lives inline in the cell) and `shared_slab` (one bump arena shared across all children; per-child release is a no-op). See **Recognition sub-modes** below. | Summary-only per coordinatee; many supported; minimal per-coordinatee state. |

The `N≈…` figures are the *expected* coordinatee counts each
class is tuned for, not hard caps. The `for child in
self.children` iteration handle list — the codegen-level array
of accepted child `self_ptr`s, distinct from where coordinatee
state lives above — is a heap buffer that grows geometrically
(`lotus_children_push`), so a parent may accept arbitrarily many
children regardless of class. (Before 2026-05-29 this was a
fixed 16-slot inline array with no bounds check; accepting a
17th child while iterating `self.children` corrupted adjacent
struct memory.) Recognition's `fixed_cell` cap is the one real
hard limit, and it is an explicit, declared budget enforced as a
runtime error — not an implementation ceiling.

The compiler picks based on the locus's declared projection
class. A locus with no explicit `projection` annotation defaults
to `chunked` if it accepts coordinatees, `rich` if it doesn't.
Recognition is **explicit-only** — there is no implicit
recognition fallback, and v1.x-3 made the sub-mode commitment
required at the declaration site (bare `: projection recognition`
is a parse error). Same forcing-function discipline as the
2026-05-12 two-channel rule: the substrate doesn't pick a default
for you.

### Recognition sub-modes (v1.x-3)

A locus annotated `: projection recognition(cap=N, <sub_mode>)`
commits to a storage discipline for its accepted children at
the declaration site. The cell stride (`K` in the table below)
is *not* a user knob — it is derived at codegen time from the
union of accept-method param types on the parent locus, taken
as the max. The contract the author writes is "how many
children, what discipline"; the layout is the compiler's job.
v1 ships two sub-modes; the other two parse + typecheck but
reject at the resolver with a "v1.x pending" diagnostic.

| Sub-mode | Commitment | Backing | Per-child release |
|---|---|---|---|
| `fixed_cell` | "Each child fits in a cell sized for the accept-type union. Cap of N children. Overflow is a hard runtime error." | `lotus_recpool_fixed_*`. One contiguous block of `N × stride` bytes; each cell holds an inline `lotus_arena_t` + chunk header + payload. Bitmap-tracked acquire/release. The cell IS the child's arena. | Clears the bitmap bit. Slot is reusable. |
| `shared_slab` | "All children share a single bump arena sized for the accept-type union × cap. The whole slab frees at parent dissolve." | `lotus_recpool_slab_*`. One `lotus_arena_t` with a single fixed-size chunk; `fixed_size=1` so it never grows. Every acquire returns the SAME arena pointer — sibling allocations interleave. | No-op. Slab freed wholesale at parent dissolve. |
| `spillover` *(v1.x pending)* | "Each child fits in a cell; overflow malloc-fallback with one-time warning. Graceful degradation under load." | Future: `lotus_recpool_spillover_*`. Per-cell `fixed_cell` plus a heap-allocated fallback. | TBD. |
| `summary_only` *(v1.x pending)* | "Children carry zero per-instance state; all allocations live in the parent's arena." | Future: type-system rule prohibiting child arena allocation; parent's `__arena` is the only storage. | No-op. |

The arena handle returned by `lotus_recpool_fixed_acquire` /
`lotus_recpool_slab_acquire` is a `lotus_arena_t*` so child
body code stays projection-class-agnostic per the F.22
architectural invariant. Overflow on the child's
`arena_alloc` returns NULL (the arena's `fixed_size=1` flag is
honored); v1.x-3 wires that to a hard NULL return — routing
through `lotus_root_panic` for value-error escalation is a
future polish.

The codegen dispatch at child dissolve picks the matching
`release` fn via a synthetic `__recpool_release_kind: i64`
discriminator on every locus struct (0 = regular
`lotus_arena_destroy`, 1 = `lotus_recpool_fixed_release`, 2 =
`lotus_recpool_slab_release`). Set at the parent's accept
step; consumed at child dissolve. Uniform layout so the
dissolve path doesn't branch on whether the locus opted into
the recognition surface.

## Capacity slots (F.22)

A locus's storage discipline is an **N-tuple of capacity slots**.
Slot 0 is the locus's own Arena (everything above this section).
Slots 1..N are user-declared in a `capacity { ... }` block:

```
locus Foo {
    capacity {
        pool entries of Int;        // slot 1: cell-recycling of Int-sized
        heap registry of Command;   // slot 2: growable, individual free
    }
}
```

Each non-Arena slot kind is a commitment the locus makes about
its own state, not a hidden implementation detail:

| Slot kind | Commitment | Backing | Lifetime |
|---|---|---|---|
| **Arena** (slot 0, implicit) | "I'm scratch — everything I touch dies with me." | Single bump arena per locus. | Wholesale-free at locus dissolve. |
| **Pool of T** (slots 1..N) | "I hold a bounded shape of recyclable state." | Chunked free-list (`lotus_pool_*`). Cells acquired / released; chunks grow geometrically (16 → 32 → 64, capped at 4096) when the free-list empties. | Wholesale-free at locus dissolve. |
| **Heap of T** (slots 1..N) | "I hold growable state bounded by my own lifetime." | Doubly-linked live list with intrusive header (`lotus_heap_*`). Cells alloc / free individually. | Wholesale-free at locus dissolve (live list walked, every still-live cell freed). |

Slot init runs in declaration order after slot 0; slot destroy
runs in reverse declaration order before slot 0. Cell alignment
is 8 bytes (the v0 substrate's universal scalar alignment); cell
size comes from T's LLVM struct layout. Restriction: a cell
type cannot be a `LocusRef` — locus membership goes through
`accept(c: Child)`, not slots. See `spec/semantics.md`
"Capacity slot lifecycle and dispatch (F.22)" for the user-
facing method-shaped surface and full restriction list.

**Slot 0 parent-override** is governed by projection class
(table above): Chunked / Recognition parents sub-region-allocate
their accepted children's slot 0; Rich parents do not. F.22
names this existing v0 behavior so future **slot 1..N parent-
override** (`pool entries of Int as_parent_for Child;`) sits
on consistent vocabulary. Slot 1..N parent-override is deferred
to v1.x — the first workload that demands a parent-owned Pool
shared across accepted children will unlock the syntax.

**Naming note.** The Recognition projection class's recpool
(see § "Recognition sub-modes (v1.x-3)" above —
`lotus_recpool_fixed_*` / `lotus_recpool_slab_*` per the chosen
sub-mode) is the *slot 0 storage strategy for recognition-
classed loci*. F.22's `pool` slot is a user-declared slot at
1..N with chunked-+-free-list backing and no projection-class
entanglement. The two systems may unify in v1.x once F.22
slots 1..N stabilize; until then they are structurally
distinct mechanisms that happen to share the word "pool."

## Lifetime rules

### Bound handles

```
let h = Locus { ... };
// h is bound. Locus lives until `h` goes out of scope.
// Then: drain() runs (cascades), dissolve() runs, region freed.
```

A locus a free `fn` RETURNED follows the same rule, in either
spelling of the call:

```
let h = make_locus();                    // factory result
let c = std::process::spawn(argv) or raise;   // fallible factory
// Both are bound, and both live until the binding goes out of
// scope. Then: drain() runs (cascades), dissolve() runs, region
// freed — exactly as for a literal.
```

What makes that sound is that the binding is the only place such a
result can come to rest: storing a locus VALUE into a locus-typed
field is refused (see spec/semantics.md § "Reassigning a locus-typed
field", GH #383), so no second owner can appear behind the frame's
back. Two positions hand the handle on instead of consuming it, and
there the frame contributes no teardown: a result written directly
as a **field of a locus literal**, which that literal owns (F.17),
and a binding the fn **returns**, which the caller owns. "That
literal owns it" is a transfer the owner honours: the field's value
goes with the owner's teardown cascade, exactly as a nested literal
does, at the param's default site as well as the call site, and
under a diverging `or` as well as bare (GH #836), and under `or
<substitute>` on both branches, where the field holds whichever
branch ran and owns it (GH #853). A call that hands back a locus it
did not build — one of its arguments, a handle it was given —
transfers nothing, in that position or on either branch of an `or`,
and is left to the value's real owner.

The consequence a caller can rely on: a locus that holds an
**external** resource (a file descriptor, a child process) releases
it in `dissolve`, so a `let`-bound `std::process::spawn` closes its
pipes and reaps its child when the binding's scope exits (GH #793).
Retaining such a handle *past* that scope still needs an owner that
outlives it — a module that publishes a transfer moving the handle's
state into an instance the owner reclaims (`std::process::adopt`) —
because the resource's teardown follows the instance, and the
instance follows its binding.

Until GH #793 a factory-returned locus went to a program-lifetime
arena and was never reclaimed at all. That leak is retired; a
factory result is reclaimed by whatever consumes it.

### Unbound expressions

Per design-rationale §A:

- **Ephemeral** (only `birth` + `params`, no ongoing-work surface):
  dissolves at the enclosing statement boundary.
- **Long-lived** (has `run`, bus subscriptions, or any post-birth work surface):
  becomes anonymous child of enclosing scope; lives until scope
  dissolves.

### Lifecycle methods

Lifecycle methods (`birth`, `accept`, `run`, `drain`, `dissolve`,
`on_failure`) **do not have their own implicit locus** (per F.6).
They run *as the locus*. Locals in their bodies are bound to the
lifecycle method invocation; child loci instantiated in their
bodies attach to the enclosing locus, not to the lifecycle
method's scope.

### Free `fn` functions

`fn main()`, `fn helper()`, etc. — every free function has its
own implicit locus (per §D). Bound handles and anonymous
children are children of that implicit locus; the function
returns when:

- Body's last statement completes, AND
- All children of the implicit locus have dissolved.

### Value allocations vs. the free-fn implicit locus

The free-fn implicit locus governs the lifetime of **child loci
and bound handles** instantiated in the body — those dissolve at
the function's return. It does **not** give the function a
value-allocation arena of its own.

Ordinary **value allocations** (struct / record literals,
`String` concatenation, array and `Bytes` literals) made in a
free `fn` body bump into the nearest enclosing **locus's** region
and are reclaimed only when that locus dissolves — **not** when
the function returns. A value allocated inside a helper `fn`
called from a hot loop therefore accumulates in the caller's
region exactly as if it had been written inline; the function
boundary is not a reclamation boundary for values.

The practical consequence: a value allocation inside an
unbounded loop (a `run()` / bus-handler loop, a `while true`)
grows the locus region without bound for the locus's lifetime —
the recurring leak class behind several past OOMs. To bound it,
either bound the loop, route the value over the bus (the payload
arena reclaims per dispatch), or move the allocating work into a
child locus that dissolves per iteration. The compile-time
analysis that surfaces this is GitHub issue #18 item 1
(memory-bound proofs); see `spec/verification.md`.

### Non-escaping fixed arrays are frame locals

One value allocation is exempt: a fixed-size array literal
(`[c; N]`) bound to a `let` whose every use inside the function
is an element read (`t[i]`) or an element write (`t[i] = v`) is
a **stack local** in that function's frame, not an arena
allocation. It costs nothing at the arena and is gone when the
function returns, so a fixed scratch table inside a helper is no
longer per-call churn in the caller's region.

The rule is deliberately narrow and one-sided — a literal `[c;
N]` only, a `let` only, and any other use of the name
(passing it to a function, returning it, storing it in a field
or a form, publishing it, aliasing it with a second `let`,
iterating it with `for`) puts the array back on the arena path.
Two further limits keep the frame bounded: the element must be
a scalar (`Int`, `Float`, `Bool`, `Duration`, `Decimal`, an
enum), and one function's array literals may take at most
**8 KiB** of frame in total. 8 KiB is one eighth of a
cooperative-pool coroutine stack, and whether a given function
runs on one is not knowable at its definition, so the cap holds
everywhere. An array past the cap keeps the arena.

The same cap holds for the frame copies the compiler makes of a
`bounded` list's storage — the list a `for` walks when the place it
came from may be written in the loop's body, and the old list when
a locus field holding one is assigned — which take the arena past
8 KiB (a `bounded[Row; 4096]` of a three-field row is about 98 KiB,
more than a coroutine stack). A cooperative-pool coroutine stack has
a guard page below it: a frame that outgrows it faults at once rather
than writing into the heap beneath.

This is a placement rule, not a semantic one: the values, the
indexing, and the reclamation order a program can observe are
unchanged.

## Bookkeeping reclamation (per-arena defrag)

Per F.3: within a parent's arena, dissolved-coordinatee
bookkeeping slots are reclaimed via a **per-arena free-list**
(chunked-class loci) or **periodic defrag** (high-churn).
Reclamation is:

- **Per-arena** — never crosses arena boundaries.
- **Bounded** — reclamation work is O(slots-being-reclaimed),
  not O(heap).
- **Deterministic** — no stop-the-world, no opaque tracing.

Coordinatee sub-regions remain pristine arenas freed wholesale
on dissolution; only the parent's *bookkeeping* about
coordinatees (registry slot, dispatch entry) needs free-list
reclamation.

## Drain cascade

Per F.4: `drain()` always cascades depth-first.

1. Recursively call `drain()` on each child first.
2. Wait for all children to finish draining.
3. Drain self.

There is no separate `drain_cascade()` syntax — `drain()` is
*always* cascading. SIGINT triggers `drain()` on the runtime
root, cascading through the whole process tree.

This implies that during drain:
- New child accepts are refused.
- In-flight messages on bus subscriptions are delivered;
  no new messages accepted.
- Any in-flight handler invocations complete.
- After in-flight work completes, dissolve runs; region freed.

## Inter-locus access

### Vertical-only at the memory level

A locus L can read into a coordinatee C's region via the
contract surface (per F.7, F.8, F.11, F.14). C cannot read
into L's region except via the contract's `consume` declarations.
Siblings cannot read each other (vertical-only flow expressed
at the memory layer).

Practically:

- L → C: typed contract field access (`c.greeting`); routed
  through C's translation function (per F.14); cost reflects
  C's projection class.
- C → L: only what L declares in `consume`; goes back through
  the contract; never direct address.
- C1 ↔ C2 (siblings): not permitted. Lateral coordination
  flows through the parent (typed message via bus, or
  contract-mediated).

### Cross-locus copies, not pointers

A typed message crossing a locus boundary is a **copy**, not a
pointer. The bus message arrives in the receiver's arena; the
sender's state is independent. This is required because:

- Sender and receiver may be in different schedulers (per the
  cooperative scheduler model in `runtime.md`).
- Sender may dissolve before receiver finishes processing the
  message; pointer-based access would dangle.

The framework's vertical-only-flow expresses itself at the
memory level as: pointers don't cross loci; values do.

## Region escape rules (forbidden patterns)

The compiler rejects these at compile time:

1. **Returning a sub-region pointer from a longer-lived scope.**
   `let r = make_region_in_child(); use(r);` where `r` outlives
   the child is a region-escape error.
2. **Storing a child reference in a parent or sibling that
   outlives the child.** Triggers a region-lifetime check.
3. **Sibling-to-sibling reference.** No type rule permits this;
   the compiler emits a clear "vertical-only flow" error.

## Edge cases

### Failure during birth

If a locus's `birth()` panics or otherwise fails, the region is
freed wholesale; no `dissolve` runs (since dissolve assumes
birth completed). The parent's `on_failure` receives the
failure event.

### Failure during accept

Per F.7, `accept()` runs before child region allocation. If
accept rejects (panics, returns error), the child region is
never allocated — no cleanup needed.

### Failure during run

Mid-`run()` panic triggers the parent's `on_failure(self,
StructuralFailure { ... })`. Parent decides recovery
(`restart`, `quarantine`, `bubble`, `dissolve`); region is
freed per the recovery primitive's rules.

### Closure violation at dissolve

Per F.9, a closure violation at the `dissolve` epoch is an
**audit failure** (explosion), not a structural failure. The
locus's region is freed regardless; the parent receives
`on_failure(self, ClosureViolation { ... })` with typed event
data.

### Quarantine

A quarantined coordinatee retains its region (the parent has
chosen to preserve it for inspection). Region is freed only
when explicitly `dissolve(child)`d or `restart`ed. Quarantine
is the one case where a "dissolved-from-the-system" coordinatee
keeps its region alive.

## Allocator implementation outline

(Informative; specifies expected behavior, not the literal
implementation.)

### Rich

```
struct RichArena {
    bump_ptr: *mut u8,
    end_ptr: *mut u8,
    coordinatees: [Option<Coordinatee>; MAX_RICH_N],
}
```

Single bump arena. Allocations are pointer-bumps. Dissolution
resets bump_ptr to start.

### Chunked

```
struct ChunkedArena {
    parent_bump: BumpAllocator,
    coordinatee_subregions: Vec<SubRegion>,
    bookkeeping_freelist: FreeList<usize>,
}

struct SubRegion {
    bump_ptr: *mut u8,
    end_ptr: *mut u8,
    coordinatee_id: u32,
}
```

Each accepted coordinatee gets a sub-region (pristine bump
arena). Bookkeeping (`coordinatee_id`, dispatch slot) lives in
the parent's bump area; reclaimed via free-list when
coordinatee dissolves.

### Recognition

Sub-mode-typed at the locus declaration site
(`recognition(cap=N, <sub_mode>)`); v1 ships two sub-modes:

```c
/* fixed_cell — bitmap-tracked cells; the cell IS the child's
 * arena. Per-child release clears the bit. The compiler
 * computes cell_bytes from the parent's accept-method type
 * union; user code only spells cap. */
struct lotus_recpool_fixed {
    size_t cap_count, cell_bytes, cell_stride, bitmap_words;
    uint64_t *bitmap;
    char *cells;   /* cap_count * cell_stride bytes;
                    * each cell holds an inline arena
                    * header + chunk header + payload */
};

/* shared_slab — one shared arena; every acquire returns the
 * same pointer; per-child release is no-op. Slab size also
 * derived from the accept-type union × cap. */
struct lotus_recpool_slab {
    size_t cap_count, slab_bytes;
    lotus_arena_t *slab_arena;   /* fixed_size=1 */
};
```

Allocation is a bitmap search (fixed_cell) or a regular arena
bump (shared_slab); no dynamic memory in steady state for
either. See `crates/hale-codegen/runtime/lotus_arena.c` for
the canonical implementation and § "Recognition sub-modes
(v1.x-3)" above for the per-sub-mode contract.

## What the compiler emits

For each locus, the compiler generates:

1. A region-allocation function (per projection class) called
   at birth.
2. A drain handler that walks children depth-first.
3. A dissolution handler that releases the region wholesale.
4. Per-mode implementations that read/write the locus's region
   in-place.
5. Translation function entries (per F.14) accessible through
   the arena.

The runtime provides the underlying bump allocators, free-list
machinery, scheduler integration, and lifecycle dispatcher.

**Arena alignment contract.** `lotus_arena_alloc(a,
size, align)` returns a pointer whose address (not the within-
chunk offset) is aligned to `align`. The chunk header
(`{next, used, cap}` = 24 bytes on x86_64 LP64) sits before the
data region, so a naive "align the offset" approach yields
8-byte-aligned pointers even when callers ask for 16. The
correct shape: align the cursor address `(c+1) + c->used` to
`align`, then convert back to a within-chunk offset. The codegen
side passes `align = 16` from `arena_alloc` to cover the widest
scalar type (i128 / Decimal) — earlier the codegen passed 8 and
the C side only aligned the offset, leading to `movaps` segfaults
on Decimal stores into struct fields (i128-alignment segfault,
root cause for two downstream repros). Both layers are necessary: the codegen
must ask for the natural alignment of the widest scalar it can
emit, and the C arena must honor that alignment at the pointer
level, not the offset level.

The same discipline governs the **bus payload path**, which uses
distinct allocation sites. (a) The mailbox cell
`lotus_bus_cell_t.payload_inline` is forced to 16-byte alignment
via a struct attribute: a *pinned* subscriber is handed
`&cell.payload_inline` directly (unlike a cooperative drain, which
copies into a 16-aligned scratch), so an 8-aligned cell — its
widest natural member is a pointer — traps a whole-`Decimal`-payload
copy (an aligned `vmovaps`) even though at `-O3` LLVM scalarizes
individual i128 *field* ops into misalignment-tolerant paired
64-bit moves. (b) The wire *deserialize* allocations for nested
`TypeRef` (struct) fields request `align = 16`, matching the
fixed-size-array element path, since a nested struct may carry a
`Decimal`. A payload/cell allocation must request the natural
alignment of the widest scalar the struct can hold — never a
hardcoded 8.

## Codegen ABI (v0)

The native-codegen path (`hale build`) lowers each locus to an
LLVM struct one field per declared param, and each lifecycle
method to an LLVM function whose first parameter is a pointer to
that struct. Field reads / writes via `self.X` lower to
`getelementptr` + `load` / `store` against the `self_ptr`. This
is the substrate the region allocator + scheduler will sit on top
of when they land — the ABI is the load-bearing contract; the
allocator and dispatcher refine *where* the struct is allocated
and *how* methods get scheduled, not the struct's shape.

```
locus Greeter {
    params { greeting: String = "hi"; }
    contract { expose greeting: String; }
}
locus Coord {
    params { factor: Int = 1; }
    contract { consume greeting: String; }
    accept(g: Greeter) { ... }
    run()              { ... }
}
```

lowers to:

```
%locus.Greeter = type { ptr }              ; greeting
%locus.Coord   = type { i64 }              ; factor

declare void @Coord.accept(ptr %self, ptr %child)
declare void @Coord.run(ptr %self)
```

Statement-level instantiation `T { ... };` lowers to: `alloca`
on the caller's stack, store each field (call-site override or
declared default), then dispatch lifecycle methods in the F.7
order:

1. **If we're inside a parent locus's lifecycle method AND that
   parent has an `accept(child: T)` method matching the locus
   being instantiated** → call `parent.accept(parent_self, child_ptr)`.
2. Call `T.birth(child_ptr)` if declared.
3. Call `T.run(child_ptr)` if declared.
4. Call `T.drain(child_ptr)` if declared.
5. Call `T.dissolve(child_ptr)` if declared.

`accept` runs *before* the child's own `birth`, per F.7. This
is how `02-parent-child`'s `Coord.accept(g: Greeter)` fires for
each `Greeter { ... }` instantiated in the coordinator's `run()`
body. Inside `accept`, `self.X` GEPs through the parent's struct
and `g.X` GEPs through the child's struct — different `getelementptr`
chains, same lowering machinery.

`drain` / `dissolve` run last, in that order, before the alloca
dies. The F.4 depth-first cascade is implicit in v0's
synchronous-instantiation model: any descendants instantiated
inside this locus's `run()` body have already gone through their
own full birth → run → drain → dissolve sequence (each via this
same lowering, recursively) before `run()` returns. So when this
locus's `drain()` fires, all descendants are already gone — no
explicit cascade walk is needed at the substrate level. When the
cooperative scheduler lands and loci can be long-lived, the
cascade becomes explicit; the lifecycle-method ABI doesn't
change.

v0 codegen is **ephemeral-only**: every alloca is on the caller's
stack and freed when the enclosing fn returns. Long-lived loci
and the parent-child region hierarchy described above (each
child's region nested in the parent's) wait on the cooperative
scheduler + region allocator work.

Constraints v0 codegen enforces (will relax as more lands):

- Lifecycle methods supported: `birth`, `accept`, `run`,
  `drain`, `dissolve`.
- `birth`, `run`, `drain`, `dissolve` take no user-declared
  params (only implicit `self`); `accept` takes exactly one
  param, the typed child reference. All lifecycle methods
  return `void`.
- Locus param defaults must be literals (Int / Float / Bool /
  String / Duration). Non-literal defaults are rejected.
- Contracts are typecheck-only at this layer — they're accepted
  in the AST and skipped by codegen. The expose / consume
  surfaces are still type-checked across coordinator / coordinatee
  per F.8 by the typechecker pass.
- Locus members beyond `params`, `contract`, the five-method
  lifecycle set, `bus { subscribe / publish }` declarations, and
  `fn` members (used as bus handlers) are rejected at declare
  time. Modes, closures, failure handlers, and nested
  consts/types wait on later milestones.

The struct ABI + accept + drain/dissolve dispatch is what makes
`01-locus-with-run`, `02-parent-child`, `10-stateful-locus`, and
`11-drain-dissolve` compile to native ELF.

### Bus router (m12)

The bus router lowers as **one global subscription table per
program**, sized at compile time from the total `bus subscribe`
declaration count. Layout:

```
%lotus.bus_entry = type { ptr, ptr, ptr }   ; subject, self, handler
@bus.entries = internal global [N x %lotus.bus_entry] zeroinitializer
@bus.count   = internal global i64 0
```

Each `bus subscribe "S" as h ...` declaration on a locus
contributes one slot; registration happens when the locus is
instantiated, BEFORE its `birth()` runs:

```
@bus.entries[bus.count] = { @.str.S, %self_ptr, @<Locus>.h }
bus.count += 1
```

`<-` lowers to a call into the generated dispatch fn:

```
define void @lotus.bus_dispatch(ptr %subject, ptr %payload) {
   ; for i in 0..bus.count:
   ;   if strcmp(bus.entries[i].subject, %subject) == 0:
   ;     bus.entries[i].handler(bus.entries[i].self, %payload)
}
```

Subject equality uses libc `strcmp` (subjects are NUL-terminated
global strings). Handler functions are called through a
type-erased function pointer — every bus handler has the same
LLVM signature `void (ptr self, ptr payload)`, with payload
typing enforced by the typechecker upstream.

#### Long-lived locus deferral

A locus with any `bus subscribe` declaration is **long-lived**:
its drain/dissolve must NOT fire at the end of its instantiation
expression (which would dangle its `self_ptr` in the bus table
before later publishes can reach it). Instead, each fn body /
lifecycle method body opens a deferred-dissolve frame; long-lived
loci instantiated inside push their `(self_ptr, locus_name)` onto
the frame; at body exit (just before `ret`) the frame is flushed
in reverse instantiation order, calling drain → dissolve on each.

Ephemeral loci (no subscribe) at *statement-position* keep the
original semantics: drain → dissolve fires at end of
`lower_locus_instantiation`, inside the same lifecycle body
that instantiated them. m82 changed the *let-bound* case:
`let h = LocusName { ... }` now defers dissolve to the
enclosing fn's scope-exit flush instead of the struct-literal
boundary, so the user-visible binding stays valid for
subsequent method calls. GH #710, then GH #711 / #812, extend
the same deferral to a literal in any *expression* position —
receiver (`LocusName { ... }.method()`), call argument
(`serve(LocusName { ... })`), field read
(`LocusName { ... }.field`), operand. The expression consuming
the literal is its handle, so the eager path destroyed the
arena before the method it is the receiver of ran, before the
field it is read for was loaded, and before a callee that
retained it was done with it. Long-lived loci (with `bus subscribe`)
continue to defer regardless of binding shape. See
`spec/semantics.md` "Dissolve timing rules" for the full rule.

A deferred entry's slot is one entry-block alloca per
instantiation *site*, and so is the locus struct it points at,
so a site inside a **loop** rewrites both every iteration. The
instantiation therefore reclaims the slot's previous occupant
before overwriting it — the same per-entry spine the flush
emits, guarded by the slot's NULL sentinel so the first pass is
a no-op — and the flush still owns the last instance. A loop's
residency is one instance, not one per iteration (GH #815). The
same applies to a `let` bound to a locus-returning factory,
whose binding alloca *is* its dissolve slot, and to the
fallible spelling `let h = make(...) or raise;`, whose slot is
written on the `or`'s ok branch only (GH #793) — except where
the binding is returned or `=`-moved: those keep the leak rather
than risk freeing a value another name still holds.

The F.4 cascade still falls out structurally — children
dissolve before their parent, regardless of which mechanism
handles each.

### Region allocator substrate (m19)

The codegen path links a small C arena runtime
(`crates/hale-codegen/runtime/lotus_arena.c`, bundled into
the compiler via `include_str!`) into every emitted binary.
Public ABI:

```
ptr  lotus_arena_create(void)                              // new arena
ptr  lotus_arena_alloc(ptr arena, i64 size, i64 align)     // bump
void lotus_arena_destroy(ptr arena)                        // wholesale free
```

An arena is a linked list of bump chunks (default 64 KiB each;
oversized requests get a fresh chunk sized to fit). Allocation is
a pointer-bump in the head chunk; on overflow, a new chunk is
malloc'd and pushed to the front. Destruction walks the list and
frees every chunk wholesale — no per-object free, ever.

### Locus-owned arenas + bus copy semantics (m20)

Every locus struct carries a synthetic `__arena: ptr` field at
**struct slot 0**. Initialized at instantiation time (right after
the `alloca`) via `lotus_arena_create()` and torn down via
`lotus_arena_destroy(self.__arena)` after the user's `dissolve`
method runs (in both the ephemeral path and the deferred
long-lived-locus flush at body exit). Per spec: "A locus owns a
region. The region's lifetime is the locus's lifetime."

The arena field's fixed-offset placement is load-bearing for the
bus path: `lotus.bus_dispatch` is type-erased — it sees only
`ptr self` from the subscription table — so its only way to find
the subscriber's arena at runtime is a fixed-offset load. Slot 0
makes that a constant GEP.

Allocation routing inside codegen has three tiers, in order:

1. **`current_arena_override`** — set during locus-instantiation
   field init so composite-literal defaults / overrides land in
   the new locus's arena (rather than the parent's arena where
   the default expression literally executes).
2. **`current_self`'s arena field** — when we're inside a
   lifecycle method body (or any fn with a `current_self`
   binding), allocations go to the locus's own arena.
3. **`@lotus.arena.global`** — fallback for `main` and free fns,
   which have no enclosing locus. Initialized in main's prelude;
   destroyed at every `ret` from main.

The three tiers above route *value* allocations (composite
literals, strings, payload copies). The **locus-struct**
allocation (where a freshly-instantiated locus's own struct
lives) is a separate dispatch in `lower_locus_instantiation`,
ordered: returned/payload-routed → lazy global payload arena;
`parent_accepts_us` → the accepting parent's arena;
**`parent_owns_via_field`** → the owning locus's arena (see
below); otherwise → entry-block stack alloca.

#### Owned param-field child allocation

An F.29 owned param-field child (`parent_owns_via_field` — e.g.
`locus PerConn { params { reader: ConnReader = ConnReader { }; } }`)
allocates its struct in the **owner locus's arena**, taken from
`current_arena_override` (which the owner's instantiation set to
its own arena before running params-init, where the field
default is constructed). The alignment passed is **16** (the
widest scalar — i128 / `Decimal`), per the Arena alignment
contract above.

Before this, such children fell through to a stack alloca in the
instantiating method's frame. That was a latent dangle on any
cross-lifecycle read of `self.children[i].<field>` (owner
birthed in one method, the field read in another) and became a
hard crash once an owner's `run()` is posted to a cooperative
pool (`spec/runtime.md` § "Runtime pool inheritance"): the
posted `run()` executes after the instantiating frame returns,
so the field-child's stack slot is gone — garbage field reads,
or a segfault on the first parking `recv` in a field-child
method one locus-boundary deep. Allocating in the owner's arena
makes the whole owned subtree share the owner's lifetime
(wholesale-freed with the owner's arena), fixing the dangle
without leaking into a longer-lived parent arena.

(Per-child reclamation, 2026-05-30. An `accept`'d child whose
type is a **flow** — some parent declares `release(c: Child)` —
is reclaimed when its `run()` completes (or it calls
`terminate;`): drain → `release(owner, child)` → dissolve →
`__arena` reclaim, on the child's own pool worker while the
parent lives. So a daemon that accepts one flow child per
connection reclaims each as its connection ends — bounded, no
per-instance accumulation. A **resident** child — a type no
parent `release`s — still lives until the parent dissolves (it
is meant to: e.g. a fixed cohort of subscribers). The earlier
"a daemon accepting many children leaks until process exit" held
only when neither reclamation trigger applied; declaring the
flow's `release` closes it. See spec/semantics.md § "release(c)
and flow children".)

A message already queued for a locus that ends before it is
dispatched — a `terminate;` from a handler with a second message
for the same locus behind it, a parent that publishes to its
accepted child and terminates in the same handler — reaches
nobody, exactly as a publish after the dissolve does: the cell is
dropped at materialization, on its consumer's thread, before
anything is deserialized into the reclaimed arena or the handler
runs. (GH #703; the registry quarantine alone only stopped
messages published *after* the locus ended.)

#### Accept'd-child struct recycling

The child's **locus struct** (as opposed to its `__arena`
contents) lives in the OWNER's arena — that's what keeps
`owner.__children` reads valid cross-lifecycle. Arena
allocations are never individually freed, so per-child
reclamation alone left ~sizeof(child struct) pinned in the
owner's arena per child ever accepted: a churn daemon grew
O(total children), violating F.3's O(peak-alive) intent
(measured ~110 B/child; 443 MB at 4M children).

The substrate closes this with an intrusive per-owner free-list
of dead child structs, threaded through the owner's arena
struct (`child_struct_free`, guarded by `subregion_lock` under
multithreading):

- `lotus_child_struct_release(owner_self, child, size)` — called
  from the teardown chokepoint (`emit_locus_arena_destroy`)
  after the `__arena` NULL-latch, exactly once per reclaimed
  child (the latch gates it). Node layout inside the dead
  struct: offset 0 is never written (it is the child's own
  NULL'd latch), offset 8 holds `next`, offset 16 the block
  size. Covers subregion-owning children AND arena-elidable
  (empty-lifecycle) children, which share the parent's arena
  pointer and latch on their (otherwise unused) `__arena` field.
- `lotus_child_struct_alloc(owner_arena, size, align)` — the
  instantiation front: pops a size-matched block (bounded
  first-fit, ≤8 probes) before falling back to the bump
  allocator. Alignment is **16** per the Arena alignment
  contract (was 8 — a latent `Decimal`-param `movaps` trap).

**An elided arena borrows its frame's.** A locus whose bodies allocate
nothing (no `birth()` that writes its arena, the elision row of
`hale_types::alloc_routing`) gets no arena of its own: `__arena` is the
arena current where it is built (its parent's, for a child), so a fresh
heap value it is built with (`W { name: f"made {i}" }`) lives in that
frame's arena until the frame ends, not until the instance is reclaimed.
Built in a loop inside one long call, such instances accumulate their
fresh fields as any value the loop body builds does (frame
accumulation, returned at the frame's end), and an arena per instance
to avoid it would cost every user (ruled 2026-10-17).

Steady-state churn (accept → run → reclaim per event) therefore
reuses one struct slot per concurrent child, per type. Resident
children don't route through mid-life reclaim and are unaffected.

Bus dispatch implements the spec's copy-not-pointer semantic:

```
void lotus.bus_dispatch(ptr subject, ptr payload, i64 size):
   for i in 0..bus.count:
     if strcmp(bus.entries[i].subject, subject) == 0:
       sub_self  = bus.entries[i].self
       sub_arena = load (sub_self + 0)
       copy      = lotus_arena_alloc(sub_arena, size, 16)
       memcpy(copy, payload, size)
       bus.entries[i].handler(sub_self, copy)
```

Each `<-` call site passes the payload's compile-time-known
struct size as a third arg. The subscriber's handler receives a
pointer into the subscriber's own arena, valid until that
subscriber dissolves — independently of when the publisher's
locus dissolves. This unblocks `self.current_kernel = msg`
patterns where the subscriber stores a payload reference across
multiple bus events (fitter-applier-demo's central pattern).

m20 deliberately keeps free fns + main on the program-wide arena
(no per-call arena yet) and doesn't yet specialize per projection
class — chunked-class per-coordinatee sub-regions land in m22,
the recognition-class fixed pool in m23.

**Phase-3 hard byte-cap on `g_bus_payload_arena` (2026-05-19;
safety net).** The arena refuses to grow past
`LOTUS_BUS_PAYLOAD_ARENA_CAP` (default 64 MiB, env-overridable
for capacity-planning experiments). An allocation that would pass
the cap stops the process: one report goes to stderr naming the
arena, the bytes it holds, the cap, the size asked for and the
frames that asked, and the process aborts (SIGABRT). What the arena
holds was deposited by a producer no owner reclaims, so reaching the
cap is a leak's end, and the report is where its producer is named.
Until 2026-11 the allocation returned NULL instead, meant as a
degraded service mode; most of the arena's callers (a `String`
clone, a codec's encode, a deserializer) never checked, and a capped
process died later in a SIGSEGV that blamed one of them
(hale-lang/voice: an api server, after ~6.5 h). This is the floor for
a long-running program leaking into the payload arena, not the fix;
the fix is per-subscriber arena routing for m70 + `__caller_arena`
threading for the stdlib primitives that land here.

**The operating system refusing memory is not a NULL.** The two
NULLs above are contracts: a `fixed_size` cell that is full, and an
arena at its byte cap, are answers the caller is written to route.
`malloc` or `mmap` refusing a chunk (an address-space or cgroup limit, an
exhausted machine) is neither, and nothing downstream is written to
take NULL from an allocator: it used to surface later, as a SIGSEGV in a
`memcpy` or a store that had done nothing wrong. `lotus_arena_alloc`
now aborts at the failing call. It writes one line to stderr with
`write(2)` (composed on the stack; a process just refused memory cannot
count on `malloc`) naming the arena by the name it was created with
(the locus, for a locus arena), its address, the size the call asked
for, the chunk it needed, the bytes the arena already holds, and the
address the call came from — on glibc followed by that address resolved
to `binary(symbol+offset)`. An arena that cannot be created is reported
the same way. The process ends with SIGABRT.

**Phase-3 Task 11 intra-process bus per-subscriber routing
(2026-05-20).** Extends Task 9's per-sub arena pattern to the
intra-process `<-` path. Previously `lotus_bus_dispatch` enqueued
the publisher's struct bytes verbatim into each subscriber's
queue cell — payload String / Bytes pointers stayed aliased to
the publisher's locus arena. For long-running publishers (a high-rate
normalizer class) that meant an unbounded leak in the publisher's
locus arena (the per-arena cap from Task 10 doesn't apply to
locus-owned arenas), bounded only by the publisher's eventual
dissolve — which for a daemon's root locus never happens.

The fix: when the codegen has synthesized a wire codec for the
payload type (the common case — every `<-` payload type gets
one), the dispatcher serializes the publisher's struct to wire
bytes once, then routes through `lotus_bus_dispatch_wire`. The
wire path's per-subscriber TLS routing rebuilds the struct in
each subscriber's own `__arena`; payload pointers end up bounded
by the subscriber's lifecycle. Cost: one serialize + N
deserializes per publish (N = matching subscribers). For
cooperative-only programs with no remote subs, the
previously-skipped serialize work is now paid on every publish.
For programs with both local and remote subs, the serialize cost
is amortized (same wire_buf feeds both).

A payload-typeless subject (no codegen-synthesized wire codec —
the `serialize_fn` arg is NULL) falls back to the legacy
verbatim enqueue, preserving the pre-Task-11 v1 behavior. This
escape hatch is intentional: it lets a hot-path subject opt out
of the round-trip cost when the publisher controls all
subscribers and can guarantee the payload's pointer-aliasing
discipline.

**Phase-3 Task 9 m70 per-subscriber arena routing.**
`lotus_bus_dispatch_wire` no longer parks deserialized String /
Bytes pointers in the program-lifetime g_bus_payload_arena.
Instead it iterates the matching subscribers, sets the TLS
caller-arena (Task 8 indirection) to each subscriber's own
`__arena` (via the m20 fixed-offset slot-0 GEP), and deserializes
the wire bytes per-subscriber into that arena. The payload
pointers in the enqueued struct_buf now alias the subscriber's
own arena, bounded by the subscriber's lifecycle — no
program-lifetime deposit, no eventual OOM.

**Adapter `send` bytes are transient (GH #1038).** The outbound
half had the deposit this paragraph removed from the inbound one:
`lotus_bus_remote_fanout` built each adapter `send`'s `bytes` in
`g_bus_payload_arena`, one copy of the wire payload per publish,
kept until the arena's cap made the copy fail — after which
`send` was silently no longer called. The copy now lives in a
**per-call** arena (`lotus_bus_call_arena_open` / `_close`), freed
when `send` returns. Uses nest (a `send` that publishes, a loopback
relay) and cooperative coroutines interleave on one thread; each use
owning its own arena makes both safe with no bookkeeping. (A first
cut shared one per-thread scratch behind a depth count, freed only
when the outermost use ended: a `send` that parks on an `async_io`
pool while other publishes overlap it never let the count reach
zero, and the scratch grew at the full per-message rate.) Nothing is
malloc'd per call: the arena struct is carved from the head of a
pooled default-size chunk, which is also its first bump space, the
inline layout recpool's `fixed_cell` uses, and every chunk goes back
to the thread's chunk pool at close — so memory tracks the sends in
flight, one chunk each, not the messages. The call arena is not a
residency target; `LOTUS_BUS_CALL_ARENA_STATS=1` reports what call
arenas held (opened / live / peak bytes) at exit. Adapter inbound's
key derivation (GH #1041) decodes into a call arena the same way.

**A codec's encode is transient too (2026-11).** A topic bound
through a codec (`codec(L { })`, and every topic bound to a
`ws::Hub`, whose codec the compiler writes) is serialized by the
codec's `encode`, whose `Bytes` the publish copies into its wire
buffer and never reads again. The encode inherited whatever caller
arena the publishing thread had published, and that is often none: a
free fn's return destroys its frame's arena, and the caller-arena
TLS with it, so a publish whose payload a free fn built last
encoded into `g_bus_payload_arena`, one encoded payload per publish,
never reclaimed. A served hub carrying a node's state on every
heartbeat reached the cap that way (hale-lang/voice). The encode
now runs in a call arena of its own (`lotus_bus_codec_arena_enter` /
`_leave`, the per-call arena above), published as the caller arena
for the call and freed when the serializer returns. The same sweep
moved `std::io::tls::recv_bytes` (and the deadline-bounded read the
https client uses) and `std::crypto::ecdsa_p256_sign` onto the
caller's arena, as the plain-tcp read already was: each TLS read had
carved its `max_bytes` from the payload arena, so a long-running
https client kept every read it made.

Cost: deserialize is invoked once per matching subscriber rather
than once total. Acceptable for typical fan-out (1–3 subs per
subject); high-fan-out subjects pay a real bill that could be
optimized via deserialize-once-then-clone-per-sub if a workload
demands it.

Closes the original Phase-2 (4) investigation's finding ("not
reclaimable under current semantics"): the answer was never to
reclaim the global arena but to skip it entirely — the m20 spec
("each subscriber's arena outlives the payload pointer") now
holds by construction because the deserialize-time allocator IS
the subscriber's arena.

**Cross-thread wire cell per-delivery reclaim (2026-07-15;
refines Task 9 for the owner-routed path).** Task 9 deserializes
into the subscriber's arena on the *publisher's* thread. When the
target subscriber lives on a *different* thread (a `pinned`
publisher fanning out to a `where async_io` pool subscriber),
that write races the subscriber's own unlocked arena mutations —
so the owner-routed dispatch instead posts a *wire cell* carrying
the payload's wire bytes plus its deserializer, and the
subscriber's own thread deserializes it just before invoking the
handler (`lotus_bus_cell_materialize`). The first cut of that
path deserialized directly into the subscriber's locus arena —
correct for lifetime, but a per-delivery **leak**: on a
long-lived subscriber whose `run()` is parked (the canonical
server loop — an accept / recv that never returns), the locus
arena never dissolves, so every delivery's payload fields
(String / Bytes) piled up unboundedly (~one payload's heap per
message; measured ~320 MiB over 20k 16-KiB deliveries). The fix
deserializes each wire cell into a fresh **per-delivery region**,
destroyed the instant the handler returns (alongside the existing
per-cell payload free): alive for the handler, reclaimed after.
That is safe for the `self.current_kernel = msg` retention pattern
because a locus-field store deep-copies nested String / Bytes
fields into the *locus* arena (the only way user code can retain
payload data: address-taking is disallowed, so the payload pointer
itself never escapes the handler). The region is its own arena
(on the subscriber's NUMA node), not a subregion of the
subscriber's: a handler may end its own locus (`terminate;`),
freeing that arena before the drain destroys the region.

**Every wire delivery takes the wire cell (2026-10-11).** A
subscriber on its publisher's thread kept the deserialize-at-
dispatch path, and that path deserialized straight into the
subscriber's locus arena — the same per-delivery leak, on the
thread it was thought absent from. A served exposure, whose
transport publishes each request's ingress to it on the same
thread, kept every request's raw bytes for good (~240 B a call).
Now every subscriber of a wire-format publish (`dispatch_wire`,
its keyed variant, the static devirt path) gets a wire cell and a
per-delivery region, on any thread. A payload with no owned
fields (the flat paths) is unaffected (no wire cell, no region).

**A region is reused, not rebuilt (2026-10-16).** Reclaiming a
region at the handler's return no longer means destroying it: one
that comes back clean (a single ordinary chunk, nothing retired into
it, no slots) is rewound to empty and kept for the next delivery on
the same thread, a few per thread, drained at the thread's exit.
What the handler could see of the payload is gone either way. A
region in any other state is destroyed as before. With chunk
recycling off (`LOTUS_NO_CHUNK_POOL`, the ASan default) every region
is destroyed, so a payload read past its handler is still a
use-after-free the sanitizer reports.

**"The instant the handler returns" includes parks (GH #781,
2026-09-19).** On a `where async_io` pool the handler runs on a
coroutine, so its return may come after any number of parks — and
until this fix the delivery's payload was only sound up to the point
the coro *first yielded*, not to the point the handler returned: the
drain's stack cell (which the handler's pointer aimed into) was
overwritten by the next dequeue, while the spilled heap payload and
the subregion were never reclaimed at all on that path. All of a
delivery's payload storage — the cell's inline bytes, a spilled heap
payload, and the per-delivery region above — therefore belongs to
the coro, is released exactly once when the handler returns, and is
never shared with another delivery. The single-owner rule (§ cell
stores) is what makes that sufficient: a handler that keeps payload
data past its own return has deep-copied it into the locus arena, so
reclaiming the delivery's storage at return can never orphan
retained state.

**Phase-2 (4) `g_bus_payload_arena` reclaim investigation
(2026-05-19; superseded by Phase-3 Task 9).**
The handoff posed: "should `lotus_bus_dispatch_wire`'s
`g_bus_payload_arena` deposit reclaim per dispatch since m20
memcpy's into subscriber arena anyway?" The answer is no, and
the reason exposes a load-bearing constraint.

m20's `memcpy(copy, payload, size)` is a flat struct copy: the
publisher's payload bytes (size = compile-time-known struct size)
land in the subscriber's arena. The struct's String / Bytes /
TypeRef fields are POINTERS inside that struct; the memcpy copies
the pointers, not the pointed-to bytes. For cross-process wire
dispatch (`lotus_bus_dispatch_wire` → deserialize → struct_buf →
`lotus_bus_local_dispatch`), the deserialized String / Bytes data
lives in `g_bus_payload_arena`. After m20's struct memcpy, the
subscriber's copy still aliases that arena.

Handler-side assignment (`self.foo = payload.string_field`) is a
pointer store — `lotus_str_clone` is invoked only at *free-fn
return* boundaries, not at struct-field assignment. So if the
handler retains payload fields on its own struct, the retention
extends the `g_bus_payload_arena` deposit's lifetime to the
subscriber's entire lifetime. Reclaiming per dispatch would dangle
the subscriber's retained pointers.

Enabling per-dispatch reclaim requires changing handler-side
String / Bytes assignment to clone-on-store from payload, OR
introducing a per-dispatch arena that's reset only after every
subscriber's handler has run — neither is a small change. For
v1 the arena grows unbounded for high-message-rate cross-process
subscribers; bounding it is forward work, not a follow-up to F.28
/ F.29 / F.27. Documented here so the next surface that asks
"can we reclaim per dispatch?" finds the previously-investigated
answer.

**Phase-4 per-method scratch reclaim.** Locus
method bodies (lifecycle `birth` / `run` / `accept` / `drain` /
`dissolve`, user-fn members) open a per-call
scratch subregion of `self.__arena` on entry, route transient
allocations through it via `current_arena_ptr()`, and destroy
the subregion at every return point — except a body proven to
allocate nothing that returns a by-value scalar (or Unit), where
the scratch is elided entirely. Eliding is sound
because there is nothing to reclaim and no return value to
deep-copy: it removes a `malloc`/`free` per call with no
observable change to lifetimes or bounds. A payload-less `violate`
counts as allocating nothing: its one fixed-size
`ClosureViolation` record, made once per failure (the violation
latches the locus failed), lands in `self.__arena` when the body
has no scratch — longer-lived than the scratch, never per call. So
does a call to a `BytesBuilder` primitive
(`std::bytes::builder::__append*`, `__len`, `__clear`,
`__shift_front`, `__xor_mask_into`), which grows the builder's own
malloc'd buffer and touches no arena: the builder's `append*`
methods, which guard such a call with `violate alloc_failed`, run
with no scratch, and a byte appended costs a call instead of a
subregion create, destroy and bus drain. Before this, every
allocation made by a long-running `run()` loop (JSON parse
strings, format-string concats, metric-label entries, every
stdlib primitive that lands on `lotus_caller_arena_or_global`)
landed in `self.__arena` directly — bounded only by the
locus's lifetime, which for a daemon's root locus or any
event-loop service is the entire process. A real workload
measured multi-MB/sec growth on a hot message-dispatch path
before the fix, OOM-killed at a typical container cap within
minutes. Post-fix the scratch resets each method call so
transient allocations have a bounded lifetime matching the
call's frame.

A closure check on a `@form` locus gets a scratch of its own the
same way: its operands are scalars, so what computing them
allocates — chiefly a cell read in the assertion
(`len((self.get(k) or Cell { }).s) ~~ …`), which every synced
map copies out — is freed once they are computed. Before, a
closure body had no scratch, and those copies landed in the
cell arena itself: 20 000 tick checks reading a 400-byte String
and Bytes grew a striped map's arena 64 KiB → 31 MiB. (Closures
on other loci still evaluate in `self.__arena`.)

Two correctness invariants make this safe:

  1. Heap-typed `self.X = expr` stores deep-copy `expr` into
     `self.__arena` BEFORE the store, so the persisted
     pointer outlives the scratch destroy. `String`, `Bytes`,
     `TypeRef`, `Tuple`, `Array`, `Interface`, and
     payload-bearing `Enum` are heap-typed; `BytesView` /
     `StringView` / `LocusRef` / scalars / cells pass through.
     The copier reuses `emit_return_value_deep_copy`. Bytes
     now uses `lotus_bytes_clone` (was a pass-through under
     the previous program-lifetime assumption — broken once
     payloads can live in scratch).
  2. Heap-typed return values from a method are deep-copied
     into the caller's arena before the scratch destroy. Only the
     value crosses: a returned call (`return m.stream(self.open +
     "]")`) is built in the method's scratch, its arguments with it,
     and its result is deep-copied out at the boundary as a
     `let`-bound value's is, so the arguments are gone with the scratch
     (GH #2459: the whole call was built in the caller's arena, so a
     long-running caller kept one conversation-sized temporary per
     call). A returned call is not routed into the caller's arena the
     way a returned literal is: the callee may keep an argument by
     reference at any depth of what it returns (a text in an element of
     a `bounded` it fills), which a value already in the caller's arena
     is not walked for (v0.45.1; v0.45.0 moved only the arguments and
     left such a text naming freed scratch). Only a returned record
     literal whose fields are constants, names, field reads, operators
     over those, or record literals of the same kind is built in the
     caller's arena, where populating each field deep-copies a value
     from another arena. Any other returned value, one with a call, a
     tuple or an array anywhere in it included
     (`return Wrap { inner: make(g) }`, `return (make(g), 1)`), is built
     in scratch and deep-copied out at the boundary. The
     caller publishes its `current_arena_ptr()` via
     `lotus_set_caller_arena` immediately before each method
     call (mirroring the stdlib primitive contract). The
     callee snapshots `lotus_caller_arena_or_global()` at the
     method's entry block into a fn-local alloca and uses
     THAT snapshot — NOT a fresh TLS read at exit — as the
     deep-copy destination. The snapshot dance avoids a
     subtle bug where any nested method call inside the body
     would clobber TLS, leaving the epilogue to deep-copy
     into the wrong arena (whichever nested callee was
     called last).
  3. A record, array or tuple parameter of a method (a
     `fallible(E)` one as much as any other) is the
     caller's storage, passed by pointer, so a heap value
     stored under it (`x.b = p`, `x.inner.b = p`, `a[i] = p`,
     a `bounded` field assigned whole) is deep-copied into
     the same entry snapshot of the caller's arena, never
     into the scratch, as a free fn's store lands in its
     `__caller_arena`. The store stands when the method then
     fails. A call the method hands a place under
     such a parameter (`self.put(x, p)`, `put_free(x.inner,
     p)`) publishes that snapshot as the callee's caller
     arena instead of the scratch when the callee may write
     through the parameter it lands in (the owned-view
     column's hand-offs, whose write summaries forward a
     parameter a relay hands on through a carrier as one
     handed by name), so a chain of methods handing the
     record on stores into the arena of the frame that owns
     it; a callee that only reads it keeps the scratch. The
     rule goes by provenance, not spelling: any argument
     handed to such a callee that is not fresh (a literal, a
     constructor, a fresh call result, a local holding one)
     is a hand-off, through a block, an `if`, a `match` or an
     `or` (`self.put({ x }, p)`) as much as by name. One that
     may only be a place under a field of `self`
     (`put_free(self.bag, p)`, `self.o.put({ self.bag }, p)`)
     publishes the locus's own arena instead, which owns the
     record; the write is a clone into it, so a String it
     replaces is not recycled as a `self.bag.b = p` store
     recycles it. **One owner per call:** a call publishes one
     arena, so a call that hands such a callee both a place
     under a field of `self` and (a part of) one of the
     method's parameters, in two arguments
     (`self.put_two(self.held, x, p)`) or in one carrier
     (`self.put(if c { self.held } else { x }, p)`), is
     refused by the check, which names both owners. Copy one
     into a local record first (`let mine = Bag { b: x.b };`)
     and hand that, or write the held record through `self`. A
     member the bus dispatch invokes is published no arena
     (its snapshot is the payload-arena fallback) and keeps
     its scratch. A shadowing `let` or binder of the name is
     a local of the method's own. The allocation survey
     places these writes where they land, never in the
     scratch (`spec/verification.md` § "A write through a
     parameter is the owner's"): a value stored through such
     a parameter escapes as `param-store`, judged by the
     calls that hand the record, and a call handing a writer
     a record `self` holds stores as `held-store`, kept until
     the locus dissolves, so a `run()` loop or a handler
     doing so is reported at the call.

Cost: two mallocs (subregion arena struct + initial 64 KiB
chunk) and two frees per method call. For typical short
methods this is roughly 100–400 ns of overhead per call; at a
typical hot-path rate of dozens of methods per dispatched
frame at ~70 frames/sec, that's ~7 µs per second of aggregate
overhead — invisible next to the JSON parse / decimal
arithmetic the methods do.
An `lotus_arena_reset` primitive (subregion reuse: keep
chunks, set `used=0`) could amortize this to ~5–10 ns per
call but is deferred — the leak's the load-bearing bug; the
fast-path optimization can follow.

**Per-iteration reclaim.** A loop body in a frame with a
method scratch (a locus method, a lifecycle hook, a bus
handler), in a free fn or in `fn main` allocates into a region of its
own for each iteration:
the iteration's region is a subregion owned by the arena the loop
runs in, made at the body's entry
(`lotus_arena_iteration_enter`, which first frees the previous
iteration's, or empties it in place when it holds one chunk and
nothing else, and never with the chunk pool off), freed where the
loop is left
(`lotus_arena_iteration_leave` at the loop's exit, which every
`break` and the header's false edge reach), and owned by the
scratch, so a `return`, a `fail` or a violation from inside the
body frees it with the scratch (an arena's destroy frees what it
owns first). A `return`'s or `fail`'s value is computed in the
scratch, not the iteration's region, so the epilogue copies it out
as before. Without this a `run()` that loops for its locus's life
kept every iteration's values until the locus dissolved
(`buf.snapshot()` per iteration over a 1 GiB file held 1 GB; a
`BodyReader` drained by `chunk()` held the whole 5 GB body), while
the same body moved into a method was flat.

Free fns and `fn main` take the same rule (GH #2094); only the owner
of their iteration regions differs. A free fn's are owned by the
per-call subregion every allocating fn opens at entry (even one whose
body allocates into its caller's arena), which its epilogue destroys
after copying the returned value or the failure out, as a method's
scratch is. `main` allocates into the program's arena, which lives
until the process exits, so it owns main's: a loop left by `break` or
its condition frees its last region at its exit, and one left any
other way (a `return` from `main`, a failed assertion, the drain, a
signal) leaves that one region to the program's arena, which goes with
the process. Without this a main loop kept every iteration's values
until `main` returned: 20,000 rounds of a helper building records held
306 MB, 200,000 `to_json` encodes 36 MB, 500,000 `@display` renders
67 MB; each is flat at under 5 MB with it.

A call hands its callee the iteration's region as the caller arena,
which keeps the region open for that iteration, except a call of a fn
that allocates nothing (`non_allocating`, returning no `bounded` list),
which never reads it; a call through a fn value whose type only
such fns are named as values for; a call of an infallible fn taking and
returning only scalars whose allocations are a scalar `@form(vec)`'s it
makes, fills and dissolves (an empty literal of a `@form(vec)` whose
only members are `heap` slots of a scalar, and that vec's synthesized
ops, `or raise` included), which leaves nothing in the arena it is
handed (GH #2163); and a call of a locus method that
returns nothing or a scalar and takes only scalars, Strings, Bytes,
views and locus references (its allocations are its scratch's, carved
from its own locus's arena, and its caller's arena takes only the
heap value it returns and what it anchors through a record
parameter). Those are handed the frame's arena, which outlives the
iteration whatever the callee does. The error
payload a fallible primitive builds for an `or raise` or `or fail` is
made outside the region too, as a `fail`'s value is, since the error
leaves the frame; an `or` that handles the error in place keeps it in
the iteration. So a loop that keeps nothing in its iteration (only
scalar work, such calls, `v.get(j) or raise`) opens no region, and its
body holds no call LLVM must keep.

The rule is `hale_types::iteration_reclaim`, read by lowering and
by the allocation summary alike. A body reclaims per iteration
unless it can hand a value to the next iteration through the frame:

  1. it assigns a binding declared before the loop (whole, through
     a field or through an index) whose type is not a scalar (Int,
     U64, Float, Decimal, Bool, Duration, Time) or a locus or
     interface reference;
  2. it names an outside `bounded[T; N]` or `BytesMut` at all (a
     `bounded` write into a field or record is a call, rule 3);
  3. it hands a call (any but a builtin that only reads, by a name
     no fn can take: `len`, `println`, `to_string`, …, or a native
     `std::` function that reads its arguments and keeps none: one
     taking only scalars and texts, returning a scalar or nothing,
     that cannot fail and does no more than a system call, a block,
     the clock or a standard stream, such as
     `std::io::fs::file_exists`, GH #2457) an argument
     that is neither owned nor a locus passed whole. A value is
     *owned* (a literal, a scalar, a value this iteration made, a path
     into one, a call's result when every argument was owned), *whole*
     (`self`, an outside locus reference, or a body binding of one: as
     an argument it is the locus, but any path through it, `alias.bag`,
     is that locus's storage), or *outside* (an outside record and any
     path into it, any path through a locus, an element of an outside
     array or tuple, a match binder, a call's result handed anything
     not owned). The kinds are computed in the one walk that judges
     the body, keyed by declaration, never by spelling: a use is the
     declaration the snapshot resolved it to under lexical scoping
     (`Snapshot::binding_of`), a declaration inside the body is the
     body's (its kind installed by the walk, or outside when the walk
     installs none), one before it is classified by the reader, and a
     use resolving to no local binding is outside. A `let`, a tuple
     `let`, a `for` binder and a match-arm binder (the scrutinee, or a
     part of it inside a constructor or tuple pattern) take their
     value's kind,
     an assignment joins it in, and a carrier (its tail read inside
     its own scope), an `or` and a container literal join their arms
     and parts. Handed outside
     storage, the callee could write into
     it from its caller arena, which is the iteration's: a free fn
     through its parameter whatever its name (`push` included), a fn
     value held in a field (`self.callback(outer, p)`), a method
     through a record parameter;
  4. it makes a locus (a literal or a fresh factory call: the
     instance, its slot and its GH #815 teardown outlive the
     iteration);
  5. it holds a recovery op, a `violate` or a shared-memory write.

Everything else an iteration hands on keeps the lifetime it has
without the rule: a store into `self` or any locus copies into that
locus's arena (invariant 1 above), a send into the payload arena, a
return into the caller's (invariant 2). Names resolve lexically: a
`let` or `for` binder in the body shadows the outside binding. A
body whose allocations never reach the region keeps no trace of it
(the enter call is removed after the body is lowered). The allocation
summary marks a site of such a body `per-iteration-reclaim`; a site in
a loop the rule refuses, whose frame's scratch is freed when the frame
returns, is `per-activation-reclaim` (GH #2457): bounded, but by the
activation, so a member that runs long holds every iteration's value
until it returns; and one in a refused loop nested in a loop the rule
reclaims is `per-outer-iteration-reclaim`: it lives in the enclosing
loop's iteration arena and goes when that iteration ends. The summary
surveys the fresh String or Bytes a call in a locus member's loop
returns (`AllocKind::CallResult`): a loop that still keeps one per
iteration is reported at the call.

**A local's `bounded` field stored whole (GH #2105).** `q.tags =
r.tags` copies every element (spec/types.md § `bounded[T; N]`), and a
loop repeating it over a local declared before the loop assigns a
binding from outside the iteration, so it gets no iteration region:
each copy stayed in the frame's arena until the frame ended (117 MB
over 200,000 stores of four nested-record elements). A store the
column admits (`OwnedViews::retires_field`, from
`hale_types::field_retire`) makes its copy in a region of the field's
own instead, through `lotus_arena_iteration_enter` on a slot per
local and field: the call frees (or empties in place) the region the
previous such store copied into and makes the next. The region is
owned by the frame's arena outside any iteration region, so it ends
with the frame at the latest, and a local declared in a loop's body
keeps it across iterations, where the next store frees it. Only those
stores allocate in it, so it holds nothing another binding was handed
some other way; the column admits a store only when no name in scope
there may hold a block of an earlier copy (spec/types.md lists the
conditions). The same shapes stay at 4.5 MB.

Locus instantiation routing is unchanged. Child locus structs
allocate via their own routes (parent arena if parent accepts
them, lazy-global if the fn returns the child type, otherwise
stack alloca) — `lower_locus_instantiation` doesn't read
`current_arena_ptr()`. So a method body that does `let _w =
ChildLocus { };` still gets the child instantiation routed to
the parent's arena, not scratch, and the deferred-dissolve
mechanism continues to govern child teardown.

The free-fn path (`lotus_arena_create_subregion(__caller_arena)`
at entry, destroyed at exit, with allocations routed to
`__caller_arena` directly post-cross-seed-segv-fix) is
unchanged. Free fns called from inside a method body get
`__caller_arena = method's scratch` (or, handed a place under one of
the method's record parameters, the method's caller's arena: invariant
3 above) — anything they alloc
lives in the same scratch and gets reclaimed at the outer
method's exit. The cross-seed-segv test pattern (foreign
vec push from inside a free fn) continues to work because
those tests call from `main`, not from a method body. A
method body that pushes a heap value into a foreign locus's
vec without the wrapping locus owning it would still
dangle — same boundary the cross-seed-segv fix originally
documented; the fix here doesn't widen or narrow it.

**Free-fn prologue publish (GH #375, gated per GH #522).** The
caller-arena TLS is a set-and-forget channel, so a callee chain
that exited down an error edge could leave it pointing at a
destroyed method scratch; the next TLS reader without its own
preceding publish then allocated out of freed memory. Free-fn
prologues therefore publish their `__caller_arena` param to the
TLS, re-healing it on entry and giving TLS readers the lifetime an
inlined body would have used.

The publish is emitted only when the body could actually observe
the TLS. Two conditions must BOTH hold:

  1. the body syntactically contains a call or a struct/locus
     instantiation — every direct TLS-reading lowering lives under
     one of those, and a scalar-only leaf fn skips the publish
     (emitting it measured +86% on the `fn_call` microbench);
  2. the fn is not classified `non_allocating`. The TLS is read by
     allocation sites, so a body that provably never allocates has
     no reader to heal.

Condition 2 exists because condition 1 alone is a syntactic test
that cannot see through a function pointer: a two-deep helper
chain calling through an opaque `fn` value armed the publish
inside the caller's loop and cost 29% on the `fn_modular`
microbench from v0.14.0 until it was gated.

Neither condition weakens the #375 guarantee, which concerns a
use-after-free reachable only FROM an allocation. The other two
layers of that fix — `lotus_arena_destroy` clearing the TLS when
it points at the dying arena, and method epilogues restoring their
entry-time snapshot — are unconditional.

**Phase-4 perf follow-ons.** Three substrate
tunings that fell out of profiling the per-method scratch
reclaim on a real-world long-running workload:

  1. **Lazy initial chunk.** `lotus_arena_alloc_struct`
     leaves `head = NULL`; `lotus_arena_alloc` falls through
     to its existing fresh-chunk path on the first call.
     The dominant scratch shape on a hot dispatch path is
     "open scratch → do non-allocating work → close
     scratch" (e.g. a method body that only reads / does
     arithmetic). Eagerly mallocing a 64 KiB chunk for
     those scratches was pure waste — the lazy variant pays
     zero mallocs end-to-end for non-allocating bodies.

  2. **Thread-local chunk pool, 256 slots.** Bumped from 16
     after observing ~99.6% miss rate at hot-path scratch-
     churn rates. Each scheduler thread holds up to 256 ×
     64 KiB = 16 MiB of recycled chunks ready for the next
     scratch open. Pool predicate: only default-sized
     chunks (`c->cap == LOTUS_ARENA_CHUNK_BYTES`) recycle;
     larger one-off chunks bypass the pool and free via
     libc directly. `LOTUS_CHUNK_POOL_STATS=1` dumps the
     per-thread counters at exit.

     **Recycling hides use-after-free, so instrumented
     builds turn it off.** A recycled chunk hands the SAME
     bytes back out, so a load from an arena that was
     destroyed reads memory the process still owns:
     AddressSanitizer never sees a `free` and reports
     nothing. `LOTUS_NO_CHUNK_POOL=1` makes
     `lotus_arena_destroy` really `free()` each chunk and
     every chunk request really `malloc()`, so an arena
     use-after-free surfaces as a `heap-use-after-free`
     with the free stack and the read stack. It covers the
     coroutine free-list on the same grounds — a released
     coro keeps its 64 KiB stack for the next handler — and
     is the state the ASan corpus oracle runs in. A
     sanitizer build (`LOTUS_ASAN=1`, `LOTUS_UBSAN=1`)
     defaults it ON via `-DLOTUS_NO_CHUNK_POOL_DEFAULT=1`
     in the runtime cflags, so no instrumented run has to
     ask; the env var overrides that default in both
     directions (`=1` on an ordinary build, `=0` under a
     sanitizer). Ordinary builds are unaffected: recycling
     is the shipped allocator behavior, and turning it off
     costs a `malloc`/`free` pair per arena chunk.

  3. **`lotus_str_clone` / `lotus_bytes_clone` skip
     optimizations.** Two cases pass through without
     allocating:

     * Static-literal skip — `src` is in the binary's
       `[__executable_start, _edata)` range (text + rodata
       + initialized data). String literals (`"foo"`)
       lower to globals in .rodata; cloning them into an
       arena is pointless since the original pointer is
       already program-lifetime. Glibc-only via
       `__GLIBC__` ifdef; other platforms pay the clone.
     * Same-arena skip — `src` is already inside one of
       the destination arena's chunks. Catches the
       dominant `Counter.inc` / `Gauge.set` pattern where
       the caller reads `e = store.get(key)` and writes
       back `store.set(MetricEntry { key: e.key, ... })`
       — the fields are already in the store's arena, so
       re-cloning them is wasted memcpy. O(chunks); typical
       arenas have 1–10 chunks so the walk is single-digit
       ns. A sortable chunk index would tighten the bound
       for very-long-running arenas; deferred until a
       workload surfaces the cost.

  4. **Outer-struct same-arena skip at pointer-storage
     containers.** @form(vec).push / @form(vec).set /
     @form(ring_buffer).push slots hold an 8-byte pointer to
     a struct allocated separately. The deep-copy path runs a
     runtime `lotus_arena_contains_ptr(dest_arena, src)` check
     before allocating a fresh outer struct: if `src` is
     already in dest, the existing pointer is stored and the
     allocation is skipped. Catches read-modify-write shapes
     where the value flows through dest's arena.

  5. **Anchor-in-place at inline-storage containers.**
     @form(hashmap) cells live inline in the slots buffer
     (`value_size = sizeof(Cell)`) — the runtime memcpys the
     value's bytes directly into the slot, so the deep-copy's
     outer struct allocation is wasted work. Instead, walk
     the source struct's fields and rewrite each heap-typed
     field to a `dest_arena`-anchored version; leave scalars
     untouched. The runtime's memcpy reads from the now-
     anchored source struct. Net for the canonical
     `Counter.inc()` / `Gauge.set()` RMW pattern (same-pointer
     heap fields carried through from `e = store.get(key)`):
     zero new allocations per call.

     The per-field deep-copy routes through the same
     `lotus_arena_contains_ptr` gate as #4 — implemented by
     `emit_cross_arena_store_deep_copy_ptr`. For String/Bytes
     fields the gate degenerates into `lotus_str_clone` /
     `lotus_bytes_clone`'s own same-arena skip; for pointer-
     shaped compound fields (`Array`, nested `TypeRef`, `Tuple`,
     `Interface`, `Enum`) the gate is a runtime arena-membership
     check on the loaded field pointer — identity-store when
     the field already lives in `dest_arena`. Until 2026-05-25
     the compound-field path went straight through the
     unconditional deep-copy: cells with a fixed-size array
     field (e.g. `BookSignalState`'s two `[BookLevel; 100]`)
     allocated a fresh element buffer on every `set` of the
     same key. A downstream market-data app's long-burn surfaced
     this as ~3 KB / set × ~100 sets/sec → OOM at the
     container cap in ~20 min; the field-level gate folded the
     RMW back to zero allocations once the previously-stored
     buffer is already in the hashmap's arena.

     Cell single-owner (2026-07-18): the String/Bytes leaves of
     the walk no longer use the plain clones' same-arena SKIP —
     they route through `lotus_str_clone_cell_owned` /
     `lotus_bytes_clone_cell_owned`, which force-copy a
     same-arena input (statics still pass through; cross-arena
     values clone exactly as before). And the walk operates on a
     stack *snapshot* of the value struct rather than the source:
     anchoring in place used to rewrite a self-storage source
     (`m.set(self.rec)`) so the locus field and the cell ended up
     pointing at the same blob — an in-place field overwrite then
     mutated the cell silently, and anchor retirement could free
     a blob the other owner still held. With snapshot +
     owned-clone, a cell's top-level String/Bytes fields are
     always exclusively owned.

     Nested-block single-owner (2026-10-12): a retiring map
     (any `sync =` discipline) retires a replaced cell's
     nested records, tuples and out-of-line arrays too
     (forms.md § Cell reclamation), so those fields can no
     longer identity-skip on arena membership — a block another
     cell held would be freed under it. On such a map the walk
     copies a nested-block field unless it is the very block the
     same key's current cell holds at that field
     (`lotus_hashmap_peek`, `sync = none` only; a synced map
     always copies): the get-modify-set of a cell with a large
     nested field still allocates nothing, and the retire sees
     the block survive. Interface and payload-enum fields keep
     the identity-skip; they are not retired.

     Reads in place (2026-10-13): what a map that reads in place
     (`sync = none`, or no `sync =`) or an LRU cache hands a
     reader is the cell's bytes copied into the reader's frame, its
     nested blocks still the cell's. A write under a LOCAL root
     replaces a pointer in the block it writes into (rule #7), so a
     write into a nested part of such a value would land in the
     cell's block. The language rule is that it never does
     (forms.md § Reading a cell): the first write into a nested part
     copies the part into the frame (`own_viewed_value`, behind a
     per-local, per-part flag), unless the write is part of a
     get-modify-set no one can observe — then it stays in the
     cell's block and the set above keeps that block, and the
     idiom allocates nothing. The decision is
     `hale_types::view_bindings`'s, computed once per checked program
     over the checker's types (the owned-view column, which lowering
     reads), and each copy it adds is an allocation-survey site.

     Any place (2026-10-13): the same holds for a local bound from
     any place without a copy — an array, a tuple's element, a
     `match` payload, a `for` element read from a field, an element,
     a local or a parameter is the place's own block, and a write
     under the local root would land there. The first write copies
     the whole value into the frame (`emit_local_cow`, behind a
     per-local flag), unless it is a self field's get-modify-store
     no one can observe: `self.f = v` keeps the block the field
     already holds at each place, so `let mut v = self.f; v.x[i] =
     y; self.f = v;` allocates nothing (types.md § A local bound
     from a place is yours). Nor does a `bounded` slot's: `let mut
     x = xs.at(i) or …; x.f = y; xs.set(i, x) or …;` writes the
     element `at` handed back, and the `set` stores it again — a
     locus's list copies it in and then retires the element it
     replaced, which only `x`, done with, held; a local's list keeps
     it as it is, with no copy of the `set`'s own (types.md lists when
     a local's list holds its elements alone).

     The same holds for a retiring form's OWN fields (a
     `@form(vec)`, or a `@form(hashmap)` that retires — rule #6's
     `self.X = ...` in the form locus's methods): they live in
     the arena the cells' nested blocks are retired from, so a
     compound store into one copies every nested block (and the
     String / Bytes inside) instead of skipping a same-arena one,
     and walks a stack snapshot of the rhs, never the rhs itself —
     `self.saved = self.get(k)` used to leave the field sharing
     the cell's nested record, and `for x in self.items {
     self.saved = x; }` rewrote the element it visited so the two
     shared one block, which the next replace freed under the
     field.

     Scalar-cell fast path (2026-08-03): the snapshot and the
     owned-clone walk exist solely to keep heap-pointer leaves
     un-aliased, so a cell with no String / Bytes field and no
     field pointing at a block of its own (a nested record, a
     tuple, an out-of-line array — 2026-10-12: a nested record
     of scalars used to count as scalar, and its pointer into
     the setting method's scratch was stored as-is) skips both
     at compile time and takes the pre-single-owner codegen —
     the aliasing hazard cannot arise where there is no pointer
     to alias. Unrecognized field types conservatively keep the
     snapshot. (The snapshot's store-to-load round trip had
     serialized scalar-cell insert loops: +30% on the Int-keyed
     1M-insert bench.) Note the RMW zero-allocation
     claim above narrows accordingly: same-pointer String/Bytes
     fields carried through a get-then-set now cost one owned
     copy per set, served by the retire freelist (the replaced
     generation recycles into the next), so steady-state memory
     stays flat while a compound field carried over from the
     same key's cell keeps the zero-copy skip.

  6. **In-place mutation at `self.X = Struct{...}` and
     `self.X[i] = Struct{...}` assigns.** Locus self-fields
     (and elements of self-array-fields) are pre-allocated at
     instantiation time — every field has either a default or
     an instantiation-supplied value, so by the time any
     method body runs the slot's pointer is non-null and points
     to a struct in `self.__arena`. Assignment to such a slot
     anchors the rhs's heap fields in `self.__arena` (same
     mechanism as #5), then memcpys the rhs's bytes over the
     existing struct's bytes via the slot's pointer. The slot's
     pointer doesn't change.

     Since 2026-07-17 the store also runs a per-String-field
     replace fixup (`lotus_str_field_replace_fixup`): each old
     field pointer the memcpy overwrites is *retired* (pending
     until the user-method activation-boundary flush, then
     reusable — the same anchor-retirement machinery as
     @form(hashmap) set/remove), and a same-arena rhs pointer
     that the anchor walk passed through unchanged is force-
     copied so two self-storage slots never share a blob
     (single-owner; see #7's aliasing note). RMW round-trips
     (`self.X = self.X`, a scratch copy with untouched fields)
     keep their pointers and retire nothing. Net: repeated
     whole-struct replaces with fresh String contents hold
     `self.__arena` flat — previously each replace orphaned the
     old clones for the locus lifetime. String and Bytes fields
     (Bytes since GH #1033, `lotus_bytes_field_replace_fixup`:
     before it, a replaced Bytes blob — 8 bytes even for an
     empty payload — was orphaned on every whole-struct write).
     Fields of @form vec / bounded cells and stores from
     boundary-less contexts (a `run()` loop) do not retire.

     Nested blocks (2026-10-12): a field pointing at a block of
     its own — a nested record, a tuple, an out-of-line array, a
     payload enum — retires too, with everything under it. The
     store snapshots the field's block before the memcpy, and
     after it `lotus_self_field_retire_replaced` walks the old
     snapshot and the new block with the form retire descriptor
     (forms.md § Cell reclamation; for a record, its nested-block
     fields only, the fixups above owning its top-level String /
     Bytes) and retires, pending until the same flush, every block
     the old value reached that the new one does not. A tuple or
     array field is replaced the same way, every slot walked, and
     the fresh copy its value was built in — garbage once its
     bytes are copied over the field's block — retires as well.
     Before, each replace left the old nested blocks (and, for a
     tuple or array field, that copy) in `self.__arena` for the
     locus's lifetime: ~6 MiB over 200 000 replaces of a record
     holding a record of one String.

     A record's `bounded[T; N]` field of Strings, Bytes or records
     (2026-11-11) is inline storage, `{ i64 len, [N x T] }`, not a
     block, but its live elements are the record's: the descriptor
     carries an entry for it (`LOTUS_RETIRE_OFF_BOUNDED`: the
     storage's offset, slot 0's offset in it, the capacity, the
     slot stride and one slot's descriptor), and the walk reads the
     field's `len` and visits slots `[0, len)` only — `clear` and
     `truncate` leave stale pointers past `len`, which a walk over
     every slot would retire a second time. Such an entry always
     takes the nested walk, never the flat one. The same entry
     serves every holder of the field: a `@form(vec)` element, a
     `@form(hashmap)` or `@form(lru_cache)` cell (a synced map's
     reads copy the elements out, as they copy a cell's other
     blocks), a nested record. A `set` on a bounded place a locus
     holds retires the element it replaces, `clear` and `truncate`
     the ones they drop (`lotus_bounded_retire_tail`), and a whole
     assignment of the place the ones it held; every element such a
     place stores is its own copy (`types.md` § bounded). Before,
     every one of these stayed in `self.__arena` for the locus's
     lifetime: 167 MB of peak RSS over 20 000 stores of a record
     holding one 8 KB String.

     A payload-enum field itself (`self.e = E::A(s)`) is replaced
     the same way: the field points at the enum's storage block,
     the value is deep-copied into a fresh block (owned Strings and
     Bytes) whose bytes are copied over it, and
     `lotus_self_field_retire_replaced_enum` walks the old snapshot
     with its own variant's descriptor and the new block with the
     new one's (the enum's variant table, picked by each value's
     tag), retiring the payload only the old value reached and the
     fresh copy. Before, both stayed for the locus's lifetime (~32
     bytes a replace of a short String payload). The small-block
     freelist those blocks return to pops best fit within its
     probe window, as the general one does (GH #1037): first fit
     handed the replace's String the enum's 12-byte block and left
     the enum's request only the String's, stranding a block and a
     shell per replace.

     Retiring a nested block is sound only if nothing else holds
     it, so such a store follows the retiring form's rule below
     for its own fields: the walk runs over a stack snapshot of
     the rhs, every nested block is copied in (its Strings and
     Bytes owned clones), and the only block passed through is
     the one the field already holds at that same place — `self.f
     = F { n: i, inner: self.f.inner }` keeps `inner`, copies
     nothing, and retires nothing. A `let` of a compound read
     from a field is already a deep copy in the method's scratch,
     so it never points into a block the store retires. A String,
     Bytes, tuple, array or payload-enum binding of a field (a
     `let`, a `match` payload, a `for`'s array, an argument) is the
     field's own pointer unless a write that may replace the field
     comes before a use of it — a callee's store retires the block
     and flushes at the callee's return, which the caller's frame
     outlives — and then it is an owned copy (`spec/types.md` §
     "Any binding of a place keeps its value"). Which writes may
     replace the field is read over the checker's resolved types and
     callees, the same answer the allocation survey reports; a value
     or a callee the checker could not type costs the copy. A locus
     with such a field flushes its arena at each method's
     activation boundary, as one with a String field does.

     The fields a store replaces must have owned their leaves from
     the start, so the same rule holds where a locus's fields are
     first written: a param's value at construction (default or
     literal override) and the params a restart in place
     snapshots and restores are stored by a deep copy that owns
     every String and Bytes in it (`emit_owned_deep_copy`), its
     records, tuples and arrays fresh. Those values are evaluated
     in the locus's own arena, and the plain copy passed a
     same-arena String through: `o: Outer = Outer { s: self.text,
     inner: Inner { s: self.text } }` made `text`, `o.s` and
     `o.inner.s` one blob, which replacing `o.inner` retired under
     the other two (and the restart snapshot shared every restored
     field's). The cost is one copy of each String / Bytes leaf a
     construction builds in the locus's arena, freshly built or
     not (~20 ns per construction for three such leaves, measured
     on a 1M-construction loop).

     A record value is walked as a stack snapshot whenever it has a
     field the walk rewrites (a String, Bytes, a nested block, a
     payload enum), not only when the store retires nested blocks
     (GH #1561): walked in place, a parameter's record (`fn set(x:
     R) { self.r = x; }`) was left pointing at the clones the field
     now owned, which the next store into the field retired under
     the caller (its String read back empty).

     A store into a locus's field from outside its methods
     (`types.md` § A store into a locus's field is the locus's own:
     `l.name = s` through a handle, `h.loc.f = v`, `ls[i].f = v`,
     `self.loc.f = v`) is this store, and #7's, with the locus that
     owns the field — the last on the lvalue's path — in place of
     `self`. Its arena is the destination, whatever arena the caller
     allocates in. The store then flushes that arena's pending
     retires, as the method call it stands for would at its
     activation boundary. Before, the slot took the caller's block
     itself: a free fn storing 4M Strings into one locus left every
     one in place, and a copy made in the arena of the path's root
     was freed under a child that outlived it.

  7. **In-place String / Bytes reassignment at `self.X =
     heap_value`.** `lotus_str_assign_in_place(arena, old, new)`
     reuses the existing slot's buffer when `strlen(new) ==
     strlen(old)`: memcpy the new bytes into `old`'s buffer and
     return `old` unchanged. `lotus_bytes_assign_in_place` is
     the Bytes companion — same shape against the `[int64 len]
     [payload]` Bytes header, in place when `new_len ==
     old_len`. Static-literal `old` falls through to the clone
     path (`.rodata` isn't writable). At any OTHER length the
     abandoned buffer is *retired* (String since 2026-07-17,
     Bytes since 2026-07-18) — reusable after the
     activation-boundary flush instead of leaking — and the slot
     takes a fresh block from the retire freelist, or no block at
     all when the new value is a literal (stored as is) or empty
     (a static empty value). The retire freelist mixes align-1
     String blocks and align-8 Bytes blocks; pops are
     alignment-aware (a String request reuses either kind, a
     Bytes request only 8-aligned blocks) and best-fit within their
     8-block probe window (GH #1037): first fit let a String
     request take a Bytes-sized aligned block and left the Bytes
     request only a smaller one, stranding a block per cycle when
     an element freed one of each.

     Single-owner rule (2026-07-17): on every path that stores
     a replacement pointer, an incoming pointer that is already
     inside `a` is another self-storage slot's blob (fresh
     values live in method scratch; only self-storage reads
     produce same-arena pointers here) and is force-copied
     rather than shared. Pre-fix, `self.g = self.f` on the
     non-fitting path stored `f`'s own pointer into `g`'s slot,
     and `f`'s next in-place overwrite silently mutated `g` —
     a value-semantics violation, and unsound to combine with
     retirement. The codegen emits the right helper at every
     `self.X = String|Bytes` site inside a method-with-scratch,
     and at a deeper self-rooted path (`self.a.b = s`). A slot
     under a LOCAL root (`c.id = s`, `c.inner.id = s`) is never
     assigned in place: a `let` copy of a struct may share an
     unchanged String with its source, so the new value is cloned
     into the frame's arena and stored over the pointer (GH #993).
     Closes the per-update heap-field-reassignment leak class
     — measured against a per-frame `self.last_ts = ts` pattern
     in a long-running daemon: the receiver locus's arena
     dropped from ~+1-3 chunks per instance per 4 min to flat.
     A block is never shrunk in place (GH #1033). The
     length-tracking field — `strlen`, the Bytes prefix — is the
     block's only size record, so an in-place shrink lost the
     block's size: the next longer write retired it under the
     shrunk size, which no request of the real size matches, and
     allocated afresh. A field alternating between a heap value
     and an empty one leaked a block per cycle (~32 bytes for a
     5-byte String, until the locus dissolved). Keeping the
     record exact makes every retire reusable.

     That exact record was still only the VALUE's size: once the
     general freelist handed a block to a shorter value (best fit
     within `size + size/4 + 16`), the block's next retire recorded
     the shorter length, so a block only ever shrank and a field
     whose length varied kept bump-allocating (~31 B per replace at
     lengths 6–55). Field blocks (GH #1490): once a locus replaces a
     String field, the field's values take blocks of size classes of
     their own (`lotus_slot_alloc`: 16-byte steps to 128 bytes, then
     four classes per power of two, to 16 MiB), each its class's
     whole capacity, recorded in the arena's capacity table (block →
     class, allocated with the arena's first replace and freed with
     the arena; one entry per field value it keeps). The retire
     (`lotus_slot_retire`) takes the block's class from the table, so
     the flush files it whole on that class's list, and the next
     value of the class takes it from the head. A field's memory is
     bounded by its largest value, however its length varies; a block
     the table does not know (a field's first values, a value above
     16 MiB) is retired at its strlen+1 through the general freelist,
     as before. The compound store of #6 clones a struct's top-level
     String fields into field blocks too (`lotus_str_clone_slot`), and
     its fixup retires them the same way. A Bytes field's values take
     field blocks by the same rules (`lotus_slot_copy_bytes`,
     `lotus_bytes_clone_slot`) since v0.52.0, sized by the prefix and
     the payload; every field block is 8-aligned, so the two kinds
     share the class lists. Until then they kept the general freelist,
     and a Bytes field whose payloads varied in length grew without
     bound (about 500 B per replace at 560 to 2,800 bytes). Replacing a
     field's block begins the scheme even when the new value needs none
     (`self.f = ""`), so a field cleared before each write is held flat
     too, of either kind. A value in
     a record nested inside the replaced one, or in a payload enum's
     block, joins at its first replace too: the walk that retires a
     nested block begins the scheme (GH #2516; until then such a value
     kept the general freelist and grew in the same way). A form cell's Strings and Bytes join the scheme at the
     map's first replace (`spec/forms.md` § `@form(hashmap)`) and at a
     vec's first `set` of an existing element (GH #2421; a `pop`
     begins nothing): the
     cell-owned clone takes a field block once the arena has a table,
     and every retire in such an arena (the deferred one,
     `lotus_arena_retire_sized_cls`, and the immediate one,
     `lotus_arena_free_block_now`) looks the block up first, so a
     field block goes back to its class whole whichever path retires
     it and the table keeps no record of a block it gave back.

  8. **m49 sret-pattern return-arena routing.** When a method-
     with-scratch is about to return a heap-typed value, the
     codegen sets `current_arena_override = caller_arena` for
     the duration of the return-expression lowering. Fresh
     allocations during that lowering (struct literals, nested
     call results) route through `current_arena_ptr` which
     honors the override, landing directly in caller storage
     instead of the method's scratch subregion. The boundary
     deep-copy in `emit_method_return_deep_copy` then contains-
     checks the value via `emit_cross_arena_store_deep_copy_ptr`
     and passes it through unchanged — no second memcpy.
     `populate_user_type_fields` conditionally deep-copies each
     heap field when the override is active (the
     `BookSignalSnapshot { buys: let_bound_buy_res, ... }` alias-
     field case anchors `buy_res` in caller_arena at field-init);
     the populate gate flips on `current_arena_override.is_some
     ()` so ordinary struct construction (`hashmap.set`'s Cell
     argument, locus param defaults) stays on the pre-rework
     path and downstream anchor same-arena skips remain intact.
     Closes the SweepResult / BookSignalSnapshot return-value
     leak class.

**m49 closes the free-fn gap.** Every non-main free fn takes
an implicit `__caller_arena: ptr` first param at the LLVM ABI.
`main` keeps the program-wide `arena.global` it always had —
it's the single fn without a caller. Heap-typed returns of
Array, TypeRef-struct, or has-payload-Enum are rejected at
v0.1 — none currently appear as free-fn returns; ship as a
follow-up when a workload demands.

**Allocation routing (post-2026-05-18 cross-seed-segv fix,
commit 907837a).** Free-fn-body allocations now route to
`__caller_arena` directly. The earlier m49 design routed them
through a per-call subregion (`lotus_arena_create_subregion(
__caller_arena)`); that proved unsound because the codegen has
no escape analysis, so any value alloc'd in the subregion and
stored on a longer-lived structure (canonically: pushed onto a
`@form(vec)` on a foreign locus arg) dangled at fn-exit. The
fix routes allocations directly to `__caller_arena`. The
subregion is still created / destroyed at entry / exit so the
cleanup hooks for `fail E { ... }` payloads still have a
short-lived arena to anchor in, but the per-call performance
tier the subregion was meant to provide is deferred — it
needs escape analysis to ship safely. The fn-exit deep-copy
into `__caller_arena` is now a same-arena memcpy in the common
case (correct, marginally wasteful; can be elided in a
follow-up).

**Subregion elision for non-allocating bodies (FORM-3).** Codegen classifies each user fn at declare time
via a conservative syntactic walk
(`fn_body_definitely_non_allocating`). A body is non-
allocating iff every expression in it lowers to a known-non-
arena-touching shape: literals (incl. String — global static),
identifier reads, KwSelf, field/index reads (excluding
range-index slices), numeric/bool/bitwise Binary (Add excluded
since it could be String concat without type info threaded
in), Unary, If with non-allocating arms. For fns that pass the
classifier, the subregion `create` + `destroy` are skipped
entirely and the return-value memcpy epilogue is skipped — the
return value is either a primitive or a pointer to a region
stable across the fn frame (String-literal global, caller-passed
pointer, field read of one of those). Closes the bench's
per-call cost for leaf fns (`fn_call` went 188 ms → 37.1 ms =
5×, ratio vs Go 0.04× → 0.21×; `form_vec_push` reached 1.00× =
Go parity). The `__caller_arena` LLVM param is still passed
even to non-allocating fns (kept uniform per-fn ABI); the
optimization is purely on the body side. Fallible fns always
pay the full subregion lifecycle because `fail E { ... }`
allocates the payload struct into the subregion. Post-907837a
the elision benefit is narrower than its m49-era framing: with
allocating-body allocations now routed to caller-arena directly
(see "Allocation routing" above), the deep-copy epilogue is a
same-arena memcpy and the subregion lifecycle is mostly
overhead for cleanup hooks — the optimization still skips
both, just with a smaller per-call cost being avoided.

**Scratch-local free fns (GH #1148).** The escape analysis the
routing above waits for exists for one narrow class, and that
class allocates into its own subregion again. A free fn is
*scratch-local* when nothing it allocates can be reachable after
it returns except its return value:

- its signature is not fallible, `@ffi` or `@export`, has no
  generics, every parameter is a by-value scalar (`Int`, `U64`,
  `Float`, `Bool`, `Duration`), a `String`, or a *plain record* — a
  non-generic `type` record whose every field is one of those or a
  `bounded` list of them, with literal defaults (GH #2090; a locus,
  `Bytes`, an array, a tuple and a fn pointer are not plain) — and the
  return (if any) is a scalar or a `String`: nothing that can carry a
  pointer to a longer-lived structure in, and nothing but a value the
  epilogue copies cheaply out. A returned record keeps the caller-arena
  routing: built in the fn's own arena it would be deep-copied whole at
  every return;
- its body holds no locus literal, no method call, no publish and no
  `self`; its record literals are of plain records; it assigns bare
  locals; and a write through a place — a field assignment, or
  `push`, `set`, `clear`, `truncate` on a `bounded` list — is rooted,
  by the binding in scope at the write, at a `let` of the body that
  holds only values the fn made. A parameter is the caller's value,
  passed by reference, and a `for` binding over a list is an element
  of it; a `let` holds the caller's storage when it is given a place
  rooted at either (or at another such `let`) whose type is a record
  — a record is held by reference, so `Wrap { inner: r }` holds the
  caller's `r` — or an element `at` reads from such a list (a scalar,
  a `String` and a `bounded` list are copied where they are stored).
  Reading a list (`at`, `count`, `for x in r.items`) is allowed
  anywhere; and it
  calls only other scratch-local fns (by name, by import path, or by
  a `std::` path naming a Hale-source stdlib fn, which is held to the
  same rule), the value builtins (`len`, `to_string`, `min`, `max`,
  `abs`, `Int`, `Float`, `print`/`println` and their `e`-forms), or
  runtime primitives under `std::str`, `std::math`, `std::json`,
  `std::crypto` and `std::env`.

The class is a greatest fixpoint over the call graph, computed
once over the program lowering walks as a row of the lowering
view (`hale_types::alloc_routing`). Its body allocates into the
per-call subregion; the epilogue deep-copies the return value
into `__caller_arena` and destroys the subregion, so everything
else the call made is reclaimed at return. Every other free fn
keeps the caller-arena routing.

Records joined the class with GH #2090, as parameters and as the fn's
own locals. Before, a helper that built a local record holding a
`bounded` list and returned a count allocated the record (its list
inline) in its caller's arena; called from a loop with no per-iteration
arena of its own — `fn main`'s — every call left its records there
until `main` returned (a helper building 32 rows per call grew `main` by
about 6 KiB a call). In the class, the records die at the helper's
return, whoever calls it. A helper that returns a record is not in the
class, so what it builds stays in its caller's arena as before.

The case it closes: a helper that walks a String by re-slicing a
loop-carried local (`rest = rest[(nl + 1)..]`) makes one
suffix copy per iteration. In the caller's arena those copies
lived until the caller's scope ended, so a method asking such a
helper for each line of an N-line text in turn held O(N³) bytes
of garbage at once; a downstream handoff's API head scanning a
~600-row record exhausted its 512 MiB address-space bound inside
one command. In the fn's own subregion the garbage lives for one
call.

Why a Hale-source stdlib fn is not waved through by its
namespace: `std::str::bytes_view` returns a struct carrying its
argument, deep-copied into the calling fn's arena. In the
caller's arena the copy of a String already living there is
skipped (`lotus_str_clone`'s same-arena passthrough); in a fresh
subregion it is a real copy of the whole text per call.

This delivers the spec's "every free function has its own
implicit locus" memory boundary at the codegen substrate.
Bound handles in free fn bodies still attach to the enclosing
deferred-dissolve frame (lifecycle parity with main and
lifecycle methods); the implicit-locus *handle-rooting*
semantic — fn return waits for in-fn-bound children to
dissolve as if the fn were itself a locus — remains a
future-work item, not exercised by any current example.

### Per-projection-class arena strategies (m22 + m23)

Each locus's projection class is resolved at codegen-declare
time: from an explicit `: projection rich|chunked|recognition`
annotation when present, otherwise per the spec/memory.md
default rule (chunked if the locus declares accept; rich
otherwise — recognition is explicit-only).

The class drives the *child arena allocation* strategy when this
locus accepts coordinatees:

- **Rich** parents: each child gets a fresh top-level arena via
  `lotus_arena_create()`. Independent allocation lifetime;
  parent does no bookkeeping. v0 default for non-coordinator
  loci.
- **Chunked** parents: each accepted child gets a sub-region via
  `lotus_arena_create_subregion(parent_arena)`. The parent
  tracks a slot index per child; on child dissolve, the slot
  returns to a per-arena free-list so peak slot space stays
  O(concurrent children alive), not O(total children ever
  accepted). Per F.3. The free-list + `next_slot` counter are
  protected by a per-arena `pthread_mutex_t subregion_lock`
  — without it, two threads concurrently
  creating or destroying children of the same parent (common
  under cross-pool cooperative placement where a worker's
  handler-scratch sub-region sits under the App arena) would
  race on the slot tracker: concurrent `realloc` of the
  freelist buffer, double-pop yielding duplicate slot
  indices, lost pushes. The lock window is O(1) per
  create/destroy (a counter increment or a freelist push);
  steady-state allocations within a sub-region remain
  lock-free. **Single-thread fast-path:** the
  lock/unlock and `pthread_mutex_destroy` are skipped — and
  init is a const `PTHREAD_MUTEX_INITIALIZER` copy rather than
  a `pthread_mutex_init` call — until the program spawns a
  second thread. A monotonic `g_runtime_multithreaded` latch
  (`lotus_mark_multithreaded`, set before every `pthread_create`:
  coop-pool workers, pinned-locus spawns via `lotus_bus_mark_pinned`,
  and unix/udp/shm transport reader threads) flips the lock sites
  on. The first transition happens while only the main thread
  exists and is inside spawn code (not an arena op), so no
  in-flight op observes it mid-op; thereafter all threads lock as
  before. Single-threaded programs pay zero mutex cost on the
  arena hot path (recovers the bulk of the +91% `locus_instantiation`
  regression the mutex introduced); the residual is the const-copy
  init, removable only by a lock-free freelist (deferred).
- **Recognition** parents (v1.x-3): the sub-mode commitment
  spelled at the declaration site picks the allocator family.
  `fixed_cell` routes children through
  `lotus_recpool_fixed_acquire` (bitmap-tracked cells, inline
  arena per cell); `shared_slab` routes children through
  `lotus_recpool_slab_acquire` (every child shares one bump
  arena). Cell stride for either sub-mode is derived at
  codegen time from the parent's accept-method param type
  union — not a user-supplied byte budget. At parent instantiation the recpool is
  allocated via the matching `_create` fn and stashed on the
  synthetic `__recpool: ptr` struct field; at parent dissolve
  it's torn down via `_destroy`. The child's arena teardown
  is dispatched at the C ABI level: a discriminator on the
  child struct picks `lotus_arena_destroy` (kind=0, regular),
  `lotus_recpool_fixed_release` (kind=1), or
  `lotus_recpool_slab_release` (kind=2). The surface contract
  ("parent owns a pool, no dynamic allocation in steady
  state for `fixed_cell`; one bump for `shared_slab`") is
  exercised by `examples/14-projection-classes`.

C runtime ABI as of v1.x-3:

```
ptr  lotus_arena_create(void)
ptr  lotus_arena_create_subregion(ptr parent)   // m22
ptr  lotus_arena_alloc(ptr arena, i64 size, i64 align)
void lotus_arena_destroy(ptr arena)             // auto-detects sub-region
                                                // and returns slot to
                                                // parent's free-list
ptr  lotus_recpool_fixed_create(i64 cap, i64 bytes)   // v1.x-3
ptr  lotus_recpool_fixed_acquire(ptr pool)            // v1.x-3
void lotus_recpool_fixed_release(ptr pool, ptr arena) // v1.x-3
void lotus_recpool_fixed_destroy(ptr pool)            // v1.x-3
ptr  lotus_recpool_slab_create(i64 cap, i64 bytes)    // v1.x-3
ptr  lotus_recpool_slab_acquire(ptr pool)             // v1.x-3
void lotus_recpool_slab_release(ptr pool, ptr arena)  // v1.x-3
void lotus_recpool_slab_destroy(ptr pool)             // v1.x-3
```

`lotus_arena_destroy` is unified across the regular + subregion
shapes — it inspects the arena's optional `parent` pointer and
slot, and returns the slot to the parent's free-list when
present. The recpool variants are NOT unified with
`lotus_arena_destroy` — their backing storage layout is
distinct (inline-in-cell for fixed_cell; shared-bump for
shared_slab) and routing through `lotus_arena_destroy` would
corrupt the recpool's bookkeeping. The codegen dispatch
discriminator (`__recpool_release_kind`) is what keeps the
right release function reachable at child dissolve.

> Forward-looking / deferred items for this area now live in the
> decision log — see [`decisions.md` § Deferred & future
> work](./decisions.md#deferred--future-work).
