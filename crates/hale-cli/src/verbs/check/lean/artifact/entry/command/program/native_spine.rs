//! Bind a recursive constructor map in a linked native file, on Linux
//! x86-64 or macOS ARM64: the native counterpart of the map case of
//! `spine`. The worker and its deep copier are read from their windows
//! in the linked file by `HaleNative.Spine`, which writes the same plans
//! the Wasm32 reader does, and the proof is the same induction over the
//! source family. Neither a call from `main` nor a closed request is a
//! premise.
#[path = "native_spine_x86.rs"]
mod x86;
use super::*;
use hale_model::proof::structural::{Equations, Op, Program, Value};
use hale_types::proof::structural::spine::{self, Machine, Row, Step};
use super::spine::{framed, machine};
use hale_types::target::TargetArch;

const NATIVE: &str =
    include_str!("../../../../../../../../../../lean/Verification/NativeSpine.lean");
/// The writer a reader is composed with: a recursive worker with words
/// that prepends to its suffix, as on Wasm32.
const BUILDER: &str =
    include_str!("../../../../../../../../../../lean/Verification/NativeBuilder.lean");
/// The high multiply the native reader names, and the remainders LLVM
/// compiles through it, each proved equal to the source's operation.
const ARITH: &str =
    include_str!("../../../../../../../../../../lean/Verification/NativeArith.lean");
/// The target-neutral tail of the Wasm32 worker-with-words theory: the
/// word lemmas and the elaborators its proofs use. The head reads the
/// Wasm32 module and stays there.
const STATE: &str =
    include_str!("../../../../../../../../../../lean/Verification/StructuralState.lean");
const NEUTRAL: &str = "-- Move a low mask from the right of an equality";

/// What a member is read as: a map that builds one node over the child's
/// result, or a worker that carries words.
enum Plan {
    Map(Vec<Row>),
    Machine(Machine),
    /// A writer feeding a reader: the member builds a header over a framed
    /// writer's result and reads it with a worker that carries words.
    Composed(spine::Composition),
}

/// The arguments of every call of `f` in `v`.
fn sites<'a>(v: &'a Value, f: usize, out: &mut Vec<&'a [Value]>) {
    match v {
        Value::Apply(g, args) => {
            if *g == f {
                out.push(args);
            }
            args.iter().for_each(|a| sites(a, f, out));
        }
        Value::Construct(_, _, args) => args.iter().for_each(|a| sites(a, f, out)),
        Value::Binary(_, a, b) => {
            sites(a, f, out);
            sites(b, f, out);
        }
        Value::Branch(_, test, a, b) => {
            test.iter().for_each(|t| sites(t, f, out));
            sites(a, f, out);
            sites(b, f, out);
        }
        Value::Slot(_) | Value::Lit(_) => {}
    }
}

/// Whether the compiler may have folded one of a writer's words away: a
/// word every recursive call passes on unchanged (`fixed`) that every
/// call of the writer outside it passes as the same literal. The linked
/// writer then takes one word fewer than its source. A call from a `main`
/// that is no source command is not seen here, so a word the calls seen
/// all pass alike is refused even if `main` passes another.
fn folded(p: &Program, w: &spine::Framed) -> bool {
    let mut found = Vec::new();
    for g in (0..p.functions.len()).filter(|&g| g != w.worker) {
        let bodies: Vec<&Value> = match &p.functions[g].equations {
            Ok(Equations::Return(v)) => vec![v],
            Ok(Equations::Cases(arms)) => arms.iter().collect(),
            Err(_) => Vec::new(),
        };
        bodies.into_iter().for_each(|v| sites(v, w.worker, &mut found));
    }
    if let Some(c) = &p.command {
        for (a, b) in &c.equalities {
            sites(a, w.worker, &mut found);
            sites(b, w.worker, &mut found);
        }
        sites(&c.printed, w.worker, &mut found);
    }
    w.fixed.iter().enumerate().any(|(j, &fixed)| {
        fixed && found.iter().all(|args| args.get(j + 1) == Some(&Value::Lit(w.initial[j])))
    })
}

/// Whether a composition is one the native reading covers: a framed writer
/// whose steps only push and copy, from the member's input, read by a
/// worker with words over the writer's family, with the same guards as a
/// worker with words on each.
fn framed(p: &Program, c: &spine::Composition, arm: bool, k: usize) -> bool {
    let (spine::Producer::Framed(w), spine::Reader::Initialized(m)) = (&c.first, &c.second) else {
        return false;
    };
    let pieces = w
        .prefix
        .iter()
        .chain(w.arms.iter().flat_map(|a| a.pieces.iter()))
        .chain(w.arms.iter().flat_map(|a| a.terminal.iter().flat_map(|t| t.pieces.iter())))
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    p.functions[w.worker].inputs.first() == Some(&Sort::Data(k))
        && p.functions[m.worker].inputs.first() == Some(&Sort::Data(c.middle))
        && w.initial.len() <= 6
        && w.fixed.len() == w.initial.len()
        && !folded(p, w)
        && m.forwarded == 0
        && m.initial.len() <= words(arm)
        && m.shifts.is_empty()
        && m.inserts.is_empty()
        && carried(m)
        && remainders(p, m)
        && pieces.iter().all(|x| match x {
            spine::Piece::Push(_, v) => remainders_by(p, v, MODULI, &mut seen),
            spine::Piece::Copy => true,
            spine::Piece::Invoke(..) => false,
        })
        && w.arms.iter().all(|a| a.arguments.iter().all(|v| remainders_by(p, v, MODULI, &mut seen)))
}

/// Whether `v` reads the word in `slot`.
fn mentions(v: &Value, slot: usize) -> bool {
    match v {
        Value::Slot(i) => *i == slot,
        Value::Lit(_) => false,
        Value::Binary(_, a, b) => mentions(a, slot) || mentions(b, slot),
        Value::Branch(_, test, a, b) => {
            test.iter().any(|t| mentions(t, slot)) || mentions(a, slot) || mentions(b, slot)
        }
        Value::Construct(_, _, xs) | Value::Apply(_, xs) => xs.iter().any(|x| mentions(x, slot)),
    }
}

/// Whether each signed remainder `v` takes, or a helper it calls, is by
/// one of `moduli`. The compiler writes a remainder by a constant as a
/// high multiply, shifts and a multiply back, and a proof of one needs a
/// fact about that form.
fn remainders_by(p: &Program, v: &Value, moduli: &[i64], seen: &mut BTreeSet<usize>) -> bool {
    match v {
        Value::Slot(_) | Value::Lit(_) => true,
        Value::Binary(op, a, b) => {
            (*op != Op::Rem || matches!(**b, Value::Lit(k) if moduli.contains(&k)))
                && remainders_by(p, a, moduli, seen)
                && remainders_by(p, b, moduli, seen)
        }
        Value::Branch(_, test, a, b) => {
            test.iter().all(|t| remainders_by(p, t, moduli, seen))
                && remainders_by(p, a, moduli, seen)
                && remainders_by(p, b, moduli, seen)
        }
        Value::Construct(_, _, xs) => xs.iter().all(|x| remainders_by(p, x, moduli, seen)),
        Value::Apply(f, xs) => {
            xs.iter().all(|x| remainders_by(p, x, moduli, seen))
                && (!seen.insert(*f)
                    || match &p.functions[*f].equations {
                        Ok(Equations::Return(v)) => remainders_by(p, v, moduli, seen),
                        Ok(Equations::Cases(vs)) => vs.iter().all(|v| remainders_by(p, v, moduli, seen)),
                        Err(_) => true,
                    })
        }
    }
}

/// The moduli whose native forms have checked facts in `NativeArith.lean`:
/// 65521 (`adler`) and 31 (`header31`). A worker with words that takes a
/// remainder by another keeps its claim model-only, and no proof of it is
/// written.
const MODULI: &[i64] = &[65521, 31];

fn remainders(p: &Program, m: &Machine) -> bool {
    fn step(p: &Program, s: &Step, seen: &mut BTreeSet<usize>) -> bool {
        match s {
            Step::Test(_, operands, yes, no) => {
                operands.iter().all(|x| remainders_by(p, x, MODULI, seen))
                    && step(p, yes, seen)
                    && step(p, no, seen)
            }
            Step::Return { call, output } => {
                call.iter().flatten().all(|x| remainders_by(p, x, MODULI, seen))
                    && output
                        .iter()
                        .all(|(_, fs)| fs.iter().flatten().all(|x| remainders_by(p, x, MODULI, seen)))
            }
        }
    }
    let mut seen = BTreeSet::new();
    m.phases.iter().all(|(_, steps)| steps.iter().all(|s| step(p, s, &mut seen)))
}

/// Whether the linked worker takes every word the source's worker takes.
/// The compiler removes two kinds, so the worker then takes fewer words
/// than the reading expects: a word the member enters as a literal that
/// every recursive call passes on unchanged, or as that literal again (a
/// constant it folds into the worker), and a word every call passes on
/// unchanged that nothing else reads (a dead argument). As on Wasm32
/// (`carries_register`), such a worker keeps its claim model-only.
fn carried(m: &Machine) -> bool {
    fn walk<'a>(step: &'a Step, calls: &mut Vec<&'a [Value]>, uses: &mut Vec<&'a Value>) {
        match step {
            Step::Test(_, operands, yes, no) => {
                uses.extend(operands.iter());
                walk(yes, calls, uses);
                walk(no, calls, uses);
            }
            Step::Return { call, output } => {
                if let Some(args) = call {
                    calls.push(args);
                }
                if let Some((_, fields)) = output {
                    uses.extend(fields.iter().flatten());
                }
            }
        }
    }
    let (mut calls, mut uses) = (Vec::new(), Vec::new());
    for (_, steps) in &m.phases {
        for step in steps {
            walk(step, &mut calls, &mut uses);
        }
    }
    (0..m.initial.len() + m.forwarded).all(|p| {
        let slot = p + 1;
        let literal = (m.control..m.control + m.initial.len())
            .contains(&p)
            .then(|| Value::Lit(m.initial[p - m.control]));
        let kept = calls.iter().all(|args| {
            args.get(p)
                .is_some_and(|x| *x == Value::Slot(slot) || Some(x) == literal.as_ref())
        });
        if !kept {
            return true;
        }
        literal.is_none()
            && (uses.iter().any(|v| mentions(v, slot))
                || calls.iter().any(|args| {
                    args.iter().enumerate().any(|(q, x)| q != p && mentions(x, slot))
                }))
    })
}

/// The neutral tail of `StructuralState.lean`, once, in `HaleNative.Spine`.
fn state(text: &mut String) {
    let start = STATE.find(NEUTRAL).expect("the neutral word lemmas");
    let end = STATE.rfind("end HaleWasm.Heap.Spine").expect("the end of the state theory");
    let tail = &STATE[start..end];
    if !text.contains(tail) {
        if !text.starts_with("import Lean\n") {
            text.insert_str(0, "import Lean\n");
        }
        writeln!(
            text,
            "namespace HaleNative.Spine\nopen HaleTrace hiding W\nopen HaleWord (W)\n{tail}end HaleNative.Spine"
        )
        .unwrap();
    }
}
pub(in super::super::super) const REQUIRES: &str = "linked native file, faithful private symbols, live parent arena, well-formed immutable constructor input, sufficient stack, successful fresh aligned disjoint allocations and noninterfering arena operations";
/// The runtime routines a worker may call, by role.
const ALLOCS: [&str; 2] = ["lotus_arena_alloc", "lotus_arena_alloc_reusable"];
const CREATE: &str = "lotus_arena_create_subregion";
const SET: &str = "lotus_set_caller_arena";
const RELEASE: &str = "lotus_arena_destroy";
/// The most words a worker takes after its input: X2 to X7 on ARM64,
/// and RDX, RCX, R8, R9 plus two caller stack words (`[RSP+8]` and
/// `[RSP+16]`) on System V x86-64, as `HaleNative.Spine.readPlan` reads
/// them (`Entry.params`). A worker with more stays model-only.
fn words(arm: bool) -> usize {
    if arm {
        6
    } else {
        x86::WORDS
    }
}
/// The most code a worker or its copier may have.
const CODE: u64 = 16 * 1024;

fn layout(p: &Program, family: usize) -> String {
    lean_list(
        &p.families[family]
            .variants
            .iter()
            .map(|(_, fs)| lean_list(&fs.iter().map(|s| *s != Sort::Word).collect::<Vec<_>>()))
            .collect::<Vec<_>>(),
    )
}

fn row(tag: usize, fields: &[Option<Value>]) -> String {
    let values = fields
        .iter()
        .map(|v| match v {
            Some(t) => format!("some {}", replay::structural_term(t)),
            None => "none".into(),
        })
        .collect::<Vec<_>>();
    format!("⟨{tag},{}⟩", lean_list(&values))
}

fn inputs(tag: usize, fs: &[Sort]) -> (String, String, bool) {
    let mut args = String::new();
    let mut fields = Vec::new();
    let mut child = false;
    for (i, t) in fs.iter().enumerate() {
        write!(args, " x{}", i + 1).unwrap();
        fields.push((*t == Sort::Word).then_some(Value::Slot(i + 1)));
        child |= *t != Sort::Word;
    }
    if child {
        args.push_str(" ih");
    }
    (args, row(tag, &fields), child)
}

/// The image of a value of `family`: a node of its tag over its fields'
/// images. Only a family whose children are of the same family is read
/// here.
fn family_image(text: &mut String, program: &Program, family: usize) -> bool {
    let variants = &program.families[family].variants;
    if variants
        .iter()
        .any(|(_, fs)| fs.iter().any(|f| matches!(f, Sort::Data(k) if *k != family)))
    {
        return false;
    }
    writeln!(text, "def image : D{family} → HaleNative.Spine.Image").unwrap();
    for (tag, (_, fields)) in variants.iter().enumerate() {
        let args = (0..fields.len()).map(|i| format!(" x{i}")).collect::<String>();
        let images = fields
            .iter()
            .enumerate()
            .map(|(i, f)| match f {
                Sort::Word => format!(".word x{i}"),
                Sort::Data(_) => format!(".ref (image x{i})"),
            })
            .collect::<Vec<_>>();
        writeln!(text, "  | .c{tag}{args} => .node {tag} {}", lean_list(&images)).unwrap();
    }
    true
}

fn copier(p: &Program, j: usize) -> String {
    format!("__hale_deep_copy.{}.shared", p.families[j].record)
}

/// The copier on every output image, constructor by constructor.
fn copy(label: &str, out: &mut String, p: &Program, k: usize) {
    let mut cases = String::new();
    for (tag, (_, fs)) in p.families[k].variants.iter().enumerate() {
        let cells = fs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if *t == Sort::Word {
                    format!("some (.arg {i})")
                } else {
                    "none".into()
                }
            })
            .collect::<Vec<_>>();
        writeln!(out,"theorem layout{tag} : HaleNative.Spine.plan entry .copy {tag} = .done {tag} {} := by decide +kernel",lean_list(&cells)).unwrap();
        let (args, r, recursive) = inputs(tag, fs);
        writeln!(cases, "  | c{tag}{args} =>").unwrap();
        writeln!(cases,"    refine .{} (r := {r}) (s := {r}) rfl ?_ rfl rfl{} (fun _ => rfl) (by intro h; cases h)",
            if recursive {"next"} else {"leaf"},if recursive {" ih"} else {""}).unwrap();
        writeln!(cases, "    rw [layout{tag}]\n    rfl").unwrap();
    }
    writeln!(out,"theorem _root_.{label}_copy (x : D{k}) : HaleNative.Spine.Runs entry .copy (Output.image x) (Output.image x) := by\n  induction x with\n{cases}").unwrap();
}

/// The worker on every input image. Only rows that build one node over
/// the child's result are read here.
fn worker(label: &str, out: &mut String, p: &Program, k: usize, i: usize, rows: &[Row]) {
    writeln!(out,"theorem _root_.{label}_map (x : D{k}) : HaleNative.Spine.Runs entry .worker (Input.image x) (Output.image (f{i} x)) := by\n  induction x with").unwrap();
    for (tag, r) in rows.iter().enumerate() {
        let fs = &p.families[k].variants[tag].1;
        let (args, input, recursive) = inputs(tag, fs);
        let result = row(r.tag, &r.fields);
        let vars = args.trim_end_matches(" ih");
        writeln!(out, "  | c{tag}{args} =>").unwrap();
        writeln!(out,"    refine .{} (r := {input}) (s := {result}) rfl ?_ rfl rfl{} (by intro h; cases h) (fun _ => {label}_copy (f{i} (.c{tag}{vars})))",
            if recursive {"next"} else {"leaf"},if recursive {" ih"} else {""}).unwrap();
        if let Some((mask, projected)) = &r.window {
            writeln!(out,"    exact HaleNative.Spine.checked (p := HaleNative.Spine.plan entry .worker {tag}) {mask}\n      (fun x1 => {}) (by decide +kernel) (by decide +kernel) x1 {}",
                row(r.tag,projected),if recursive {"[0]"} else {"[]"}).unwrap();
        } else {
            writeln!(out, "    decide +kernel").unwrap();
        }
    }
}

/// The rows this reading covers: one node over the child's result, with
/// its words as expressions of the input's words.
fn covered(p: &Program, rows: &[Row]) -> bool {
    // A map's plan names no high product (`Plan.eval`), so a row that
    // takes a remainder stays model-only.
    let mut seen = BTreeSet::new();
    rows.iter().all(|r| {
        r.following.is_empty()
            && r.suffix.is_none()
            && r.routed.is_none()
            && r.fields
                .iter()
                .chain(r.window.iter().flat_map(|(_, fs)| fs.iter()))
                .flatten()
                .all(|v| remainders_by(p, v, &[], &mut seen))
    })
}

/// A function's window in the linked file, as Lean: its address, its
/// raw bytes, the list of its bytes, and the manifest's record of where
/// it is.
fn function<'a>(
    target: TargetSpec,
    bytes: &'a [u8],
    name: &str,
    public: bool,
) -> Result<(u64, &'a [u8], String, serde_json::Value), String> {
    let w = window_size(target, bytes, name, public, CODE)?;
    let row = json!({"symbol":name,"address":w.address,"offset":w.offset,"window":w.bytes.len()});
    Ok((w.address, w.bytes, lean_list(w.bytes), row))
}

/// The runtime routines' addresses, by role.
fn roles(target: TargetSpec, bytes: &[u8]) -> Result<(String, serde_json::Value), String> {
    let at = |name: &str| window(target, bytes, name, true).map(|w| w.address);
    let allocs = ALLOCS.iter().map(|n| at(n)).collect::<Result<Vec<_>, _>>()?;
    let (create, set, release) = (at(CREATE)?, at(SET)?, at(RELEASE)?);
    let lean = format!(
        "{{ alloc := {}, create := {create}, set := {set}, release := {release} }}",
        lean_list(&allocs)
    );
    let row = json!({
        "alloc": ALLOCS.iter().zip(&allocs).map(|(n, a)| json!({"symbol":n,"address":a})).collect::<Vec<_>>(),
        "create": {"symbol":CREATE,"address":create},
        "set": {"symbol":SET,"address":set},
        "release": {"symbol":RELEASE,"address":release},
    });
    Ok((lean, row))
}

/// Emit the map members of every `refines` claim whose rows this reading
/// covers. A member it does not cover stays model-only.
#[allow(clippy::too_many_arguments)]
pub(in super::super::super) fn emit(
    checks: &hale_types::proof::Evaluation<'_, '_>,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    let arm = match target.arch {
        TargetArch::Aarch64 => true,
        TargetArch::X86_64 => false,
        _ => return Ok(()),
    };
    // The members whose own code the caller rows read: a header over one
    // call of the writer, read by the reader, each with these words. A
    // composition links only for those; the root does not read the
    // member's code.
    let pipings = super::native_frame::pipings(checks, table, theorems, target, bytes)?;
    for t in theorems {
        let n = t.ordinal;
        let Some(ClaimIr::Proof(q)) = table.rows.iter().find(|r| r.ordinal == n).map(|r| &r.law)
        else {
            continue;
        };
        if !matches!(q.predicate, Predicate::Refines(_)) {
            continue;
        }
        let Ok(evidence) = checks.evaluate(q) else {
            continue;
        };
        let [Evidence::Structural(proof)] = evidence.as_slice() else {
            continue;
        };
        let program = proof.program;
        let k = proof.family;
        let reference = proof.spec.1;
        let Sort::Data(j) = program.functions[reference].result else {
            continue;
        };
        // Only a complete group binds, as on Wasm32.
        let mut plans = Vec::new();
        for (position, (id, i, _)) in proof.entries.iter().enumerate() {
            let rows = spine::rows(program, *i).filter(|rows| covered(program, rows));
            let arity = program.functions[*i].inputs.len();
            match rows {
                Some(rows) if arity == 1 => plans.push((position, id, i, Plan::Map(rows))),
                _ => {
                    // A worker that carries words, entered from the member
                    // with its initial words. Its input is the member's.
                    if let Some(m) = spine::machine(program, *i).filter(|m| {
                        program.functions[m.worker].inputs.first() == Some(&Sort::Data(k))
                            && m.initial.len() + m.forwarded <= words(arm)
                            // A shifted mask's rewrite is written for the
                            // Wasm32 reader's form (a shift as a product by a
                            // power of two); the native reader writes shifts.
                            && m.shifts.is_empty()
                            && carried(m)
                            && remainders(program, m)
                    }) {
                        plans.push((position, id, i, Plan::Machine(m)));
                    } else if let Some(c) = spine::composition(program, *i, |name| {
                        function(target, bytes, name, false).is_ok()
                    })
                    // The root is written for a member over its input alone,
                    // whose reader forwards nothing of its own.
                    .filter(|c| arity == 1 && framed(program, c, arm, k))
                    .filter(|c| {
                        let (spine::Producer::Framed(w), spine::Reader::Initialized(m)) = (&c.first, &c.second) else {
                            return false;
                        };
                        pipings.get(&(n, *i))
                            == Some(&super::native_frame::Piping {
                                reader: m.worker,
                                reader_words: m.initial.clone(),
                                frame: w.worker,
                                frame_words: w.initial.clone(),
                            })
                    })
                    {
                        plans.push((position, id, i, Plan::Composed(c)));
                    }
                }
            }
        }
        if plans.len() != proof.entries.len() {
            continue;
        }
        let mut images = String::new();
        let mut known = true;
        for (role, family) in [("Input", k), ("Output", j)] {
            writeln!(images, "namespace {role}").unwrap();
            known &= family_image(&mut images, program, family);
            writeln!(images, "end {role}").unwrap();
        }
        if !known {
            continue;
        }
        let copier = copier(program, j);
        let Ok((copy_at, copy_raw, copy_code, copy_row)) = function(target, bytes, &copier, false) else {
            continue;
        };
        // Every member's window is found before any member is written: a
        // member missing from the file leaves the whole claim model-only.
        let Ok(windows) = plans
            .iter()
            .map(|(_, _, i, plan)| {
                let body = match plan {
                    Plan::Map(_) => **i,
                    Plan::Machine(m) => m.worker,
                    Plan::Composed(c) => {
                        let (spine::Producer::Framed(w), spine::Reader::Initialized(m)) = (&c.first, &c.second) else {
                            unreachable!("checked composition")
                        };
                        // The member itself, whose code enters both stages, the
                        // writer, its terminal and the writer's copier, before
                        // anything is written. A member the file lacks binds
                        // nothing.
                        for name in [&program.functions[**i].name, &program.functions[w.worker].name, &program.functions[w.terminal].name, &self::copier(program, c.middle)] {
                            function(target, bytes, name, false)?;
                        }
                        m.worker
                    }
                };
                function(target, bytes, &program.functions[body].name, false)
            })
            .collect::<Result<Vec<_>, _>>()
        else {
            continue;
        };
        let (roles, role_row) = roles(target, bytes)?;
        for ((position, id, i, plan), (at, worker_raw, code, worker_row)) in plans.into_iter().zip(windows) {
            if !text.contains(NATIVE) {
                session::events(text);
                text.push_str(ARITH);
                text.push_str(x86::ARITH);
                text.push_str(x86::SPINE);
                text.push_str(NATIVE);
                text.push_str(BUILDER);
            }
            let f = id.index();
            let ns = format!("NativeMap{n}_{f}");
            let label = format!("c_{n}_f{f}");
            let root = format!("{label}_bytes");
            // The member's own extra words, all forwarded to the worker.
            let arguments = program.functions[*i].inputs.len() - 1;
            let params = machine::params(arguments);
            let args = params.iter().map(|v| format!(" {v}")).collect::<String>();
            let bind = if args.is_empty() {
                String::new()
            } else {
                format!(" ({args} : BitVec 64)")
            };
            let input = if args.is_empty() {
                "x".into()
            } else {
                format!("(x, {})", params.join(", "))
            };
            let (body, arity, forwarded) = match &plan {
                Plan::Map(_) => (*i, 1, 0),
                Plan::Machine(m) => (m.worker, 1 + m.initial.len() + m.forwarded, m.control),
                Plan::Composed(c) => {
                    let spine::Reader::Initialized(m) = &c.second else { unreachable!("checked composition") };
                    (m.worker, 1 + m.initial.len() + m.forwarded, m.control)
                }
            };
            let name = &program.functions[body].name;
            let mut entry = json!({"function":f,"symbol":name,"abi":"hale-arena","arity":arity,
                "evidence":"instruction-semantics","requires":REQUIRES,
                "invocation":format!("{label}_map"),"refinement":format!("{label}_copy"),
                "worker":worker_row,"copier":copy_row,"runtime":role_row});
            let mut binding = json!({"ordinal":n,"function":f,"symbol":name,"theorem":root,
                "observation":"recursive-image","structural_member":i,
                "structural_reference":reference,"copier":copier});
            if let Plan::Machine(m) = &plan {
                binding["observation"] = json!("initialized-recursive-image");
                binding["structural_worker"] = json!(m.worker);
                binding["initial_words"] = json!(m.initial);
                if m.forwarded > 0 {
                    binding["forwarded_words"] = json!(m.forwarded);
                }
                if m.control != m.forwarded {
                    binding["initial_offset"] = json!(m.control);
                }
                entry["forwarded"] = json!(m.control);
            }
            if let Plan::Composed(c) = &plan {
                let (spine::Producer::Framed(w), spine::Reader::Initialized(m)) = (&c.first, &c.second) else {
                    unreachable!("checked composition")
                };
                let middle = c.middle;
                let names = [&program.functions[w.worker].name, &program.functions[w.terminal].name];
                let (writer_at, writer_raw, writer_code, writer_row) = function(target, bytes, names[0], false)?;
                let (terminal_at, terminal_raw, terminal_code, terminal_row) = function(target, bytes, names[1], false)?;
                let middle_copier = self::copier(program, middle);
                let (mcopy_at, mcopy_raw, mcopy_code, mcopy_row) = function(target, bytes, &middle_copier, false)?;
                binding["observation"] = json!("composed-recursive-image");
                binding["structural_worker"] = json!(m.worker);
                binding["initial_words"] = json!(m.initial);
                if m.forwarded > 0 {
                    binding["forwarded_words"] = json!(m.forwarded);
                }
                if m.control != m.forwarded {
                    binding["initial_offset"] = json!(m.control);
                }
                let mut prior = json!({"copier":middle_copier,"frame":{
                    "worker":w.worker,"symbol":names[0],"terminal":w.terminal,"terminal_symbol":names[1],
                    "initial_words":w.initial,"reader_symbol":program.functions[m.worker].name,
                    "entry":format!("{ns}.frame")}});
                // The producer's caller is named only where the file has it.
                if function(target, bytes, &program.functions[c.inner].name, false).is_ok() {
                    prior["structural_worker"] = json!(c.inner);
                    prior["symbol"] = json!(program.functions[c.inner].name);
                }
                binding["prior"] = prior;
                entry["forwarded"] = json!(m.control);
                entry["prior"] = json!({"worker":writer_row,"terminal":terminal_row,"copier":mcopy_row,
                    "forwarded":w.initial.len()});
                // The member's caller row lists every copier of the claim,
                // and the audit links the composition only when each has
                // its own checked reading: with one left open, nothing is
                // written and the claim stays model-only.
                let mut read = entries.clone();
                read.push(entry.clone());
                let listed = super::native_frame::claim_copiers(proof, target, bytes)?;
                if !super::native_frame::composes(n, &listed, &read) {
                    continue;
                }
                let prior_lean_tables = if arm {
                    String::new()
                } else {
                    let (lean_tables, table_rows) = x86::tables(
                        target,
                        bytes,
                        &[
                            (writer_at, writer_raw),
                            (terminal_at, terminal_raw),
                            (mcopy_at, mcopy_raw),
                        ],
                    )?;
                    if !table_rows.is_empty() {
                        entry["prior"]["tables"] = json!(table_rows);
                        format!(", tables := {lean_tables}")
                    } else {
                        String::new()
                    }
                };
                let lean_tables = if arm {
                    String::new()
                } else {
                    let (lean_tables, table_rows) =
                        x86::tables(target, bytes, &[(at, worker_raw), (copy_at, copy_raw)])?;
                    if !table_rows.is_empty() {
                        entry["tables"] = json!(table_rows);
                        format!(", tables := {lean_tables}")
                    } else {
                        String::new()
                    }
                };
                state(text);
                let before = format!("{label}_prior");
                writeln!(text, "\nnamespace {ns}\nopen HaleIR.Equations{n}\nopen HaleNative.Spine\nnamespace Prior").unwrap();
                let mut prior_images = String::new();
                for (role, family) in [("Input", k), ("Output", middle)] {
                    writeln!(prior_images, "namespace {role}").unwrap();
                    family_image(&mut prior_images, program, family);
                    writeln!(prior_images, "end {role}").unwrap();
                }
                text.push_str(&prior_images);
                let prior_evidence = crate::verbs::lean_evidence::label("native_spine_frame", &json!([binding["prior"], entry["prior"]]));
                writeln!(
                    text,
                    "@[irreducible] def workerCode : List Nat := {writer_code}\n@[irreducible] def copierCode : List Nat := {mcopy_code}\n@[irreducible] def terminalCode : List Nat := {terminal_code}\ndef {prior_evidence} : HaleNative.Spine.Entry :=\n  {{ arm := {arm}, worker := {writer_at},  code := workerCode,\n    copier := {mcopy_at}, copyCode := copierCode,\n    roles := {roles},\n    input := {}, output := {}, forwarded := {}{prior_lean_tables} }}\ndef entry := {prior_evidence}",
                    layout(program, k),
                    layout(program, middle),
                    w.initial.len()
                )
                .unwrap();
                copy(&before, text, program, middle);
                let terminal_def = format!("def terminal : HaleNative.Spine.Helper := ⟨{terminal_at}, terminalCode⟩");
                // The writer's rewrites order a sign flip's operands, so its
                // remainders need `adler` in that order too.
                let rules = format!("{}, HaleNative.Arith.adlerXor", machine::native(arm).rules());
                let framing = framed::Framing { at: "entry", terminal: Some(&terminal_def), rules: &rules, steps: 16_000_000, per: 1 };
                framed::emit(framing, &before, text, program, k, c.inner, w);
                writeln!(text, "end Prior\nabbrev frame := Prior.entry").unwrap();
                // The reader reads the writer's own image, as on Wasm32: one
                // definition, so that the two are equal by `rfl`.
                let mut reader_images = String::from("namespace Input\nabbrev image := Prior.Output.image\nend Input\n");
                writeln!(reader_images, "namespace Output").unwrap();
                family_image(&mut reader_images, program, j);
                writeln!(reader_images, "end Output").unwrap();
                text.push_str(&reader_images);
                let evidence = crate::verbs::lean_evidence::label("native_spine", &json!([binding, entry]));
                writeln!(
                    text,
                    "@[irreducible] def workerCode : List Nat := {code}\n@[irreducible] def copierCode : List Nat := {copy_code}\ndef {evidence} : HaleNative.Spine.Entry :=\n  {{ arm := {arm}, worker := {at}, code := workerCode,\n    copier := {copy_at}, copyCode := copierCode,\n    roles := {roles},\n    input := {}, output := {}, forwarded := {forwarded}{lean_tables} }}\ndef entry := {evidence}",
                    layout(program, middle),
                    layout(program, j)
                )
                .unwrap();
                copy(&label, text, program, j);
                let mut stages = machine::Stages::default();
                machine::worker(machine::native(arm), (&mut stages, &label, &ns), &label, &label, text, program, middle, c.outer, m);
                let member = ".2".repeat(position);
                let start: Vec<String> = w.initial.iter().map(|v| format!("({}#64)", *v as u64)).collect();
                writeln!(
                    text,
                    "end {ns}\nopen HaleIR.Equations{n} {ns} in
theorem {root} (x : D{k}) :
    HaleNative.Spine.Folds {ns}.Prior.entry {ns}.Prior.terminal {} ({ns}.Prior.Input.image x) ({ns}.Prior.Output.image (f{} x {})) ∧
    HaleNative.Spine.Processes {ns}.entry {} ({ns}.Input.image ({ns}.Prior.assembled x)) ({ns}.Output.image (f{reference} x)) := by
  refine ⟨{before}_start x, ?_⟩
  have same : f{i} x = f{reference} x := c_{n}.2.2{member}.1 {input} trivial
  rw [← same]
  exact {label}_map ({ns}.Prior.assembled x)",
                    lean_list(&start),
                    w.worker,
                    start.join(" "),
                    machine::words(m)
                )
                .unwrap();
                entries.push(entry);
                bindings.push(binding);
                continue;
            }
            // Carry the claim's proved unsigned sequence bound onto the same
            // linked image, as on Wasm32: the output's nonterminal count is at
            // most the bounding word. No byte-store claim follows.
            let mut limit = String::new();
            let mut establish = String::new();
            if let Some(c) = proof
                .capacity
                .as_ref()
                .filter(|c| matches!(plan, Plan::Machine(_)) && (1..=arguments).contains(&c.budget))
            {
                let capacity = c.theorem(n);
                let suffix = ".2".repeat(proof.entries.len());
                binding["capacity"] = json!(capacity);
                limit = format!(" ∧\n    span (f{reference} x{args}) ≤ x{}.toNat", c.budget);
                establish = format!("  refine ⟨?_, {capacity}{suffix} x{args}⟩\n");
            }
            let lean_tables = if arm {
                String::new()
            } else {
                let (lean_tables, table_rows) =
                    x86::tables(target, bytes, &[(at, worker_raw), (copy_at, copy_raw)])?;
                if !table_rows.is_empty() {
                    entry["tables"] = json!(table_rows);
                    format!(", tables := {lean_tables}")
                } else {
                    String::new()
                }
            };
            if matches!(plan, Plan::Machine(_)) {
                // Outside the member's namespace: the lemmas are shared.
                state(text);
            }
            writeln!(text, "\nnamespace {ns}\nopen HaleIR.Equations{n}").unwrap();
            text.push_str(&images);
            // The entry's name carries a digest of its rows, as on Wasm32.
            let evidence = crate::verbs::lean_evidence::label("native_spine", &json!([binding, entry]));
            // The code is opaque to elaboration, which would otherwise try
            // to unfold the bytes when it compares steps; the kernel reads
            // every byte.
            writeln!(
                text,
                "@[irreducible] def workerCode : List Nat := {code}\n@[irreducible] def copierCode : List Nat := {copy_code}\ndef {evidence} : HaleNative.Spine.Entry :=\n  {{ arm := {arm}, worker := {at}, code := workerCode,\n    copier := {copy_at}, copyCode := copierCode,\n    roles := {roles},\n    input := {}, output := {}, forwarded := {forwarded}{lean_tables} }}\ndef entry := {evidence}",
                layout(program, k),
                layout(program, j)
            )
            .unwrap();
            copy(&label, text, program, j);
            let member = ".2".repeat(position);
            let run = match &plan {
                Plan::Map(rows) => {
                    worker(&label, text, program, k, *i, rows);
                    format!("HaleNative.Spine.Runs {ns}.entry .worker")
                }
                Plan::Machine(m) => {
                    writeln!(text, "open HaleNative.Spine").unwrap();
                    let mut stages = machine::Stages::default();
                    machine::worker(machine::native(arm), (&mut stages, &label, &ns), &label, &label, text, program, k, *i, m);
                    format!("HaleNative.Spine.Processes {ns}.entry {}", machine::words(m))
                }
                Plan::Composed(_) => unreachable!("written above"),
            };
            writeln!(
                text,
                "end {ns}\nopen HaleIR.Equations{n} {ns} in
theorem {root} (x : D{k}){bind} :
    {run} ({ns}.Input.image x) ({ns}.Output.image (f{reference} x{args})){limit} := by
{establish}  have same : f{i} x{args} = f{reference} x{args} := c_{n}.2.2{member}.1 {input} trivial
  rw [← same]
  exact {label}_map x{args}"
            )
            .unwrap();
            entries.push(entry);
            bindings.push(binding);
        }
    }
    Ok(())
}
