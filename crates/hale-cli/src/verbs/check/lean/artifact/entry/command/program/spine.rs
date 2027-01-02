//! Bind a whole group of recursive constructor maps. Neither a call from
//! main nor a closed source request is required or used as a premise.
mod accumulator;
mod builder;
mod caller;
mod comparison;
mod component;
mod delivery;
mod frame;
mod frame_reader;
pub(super) mod framed;
mod lookup;
pub(super) mod machine;
pub(super) mod output_buffer;
mod parser;
mod publication;
mod retained;
mod stream;
mod update;
use super::*;
use hale_model::proof::structural::{Machine, Program, Value};
use hale_types::proof::structural::spine::{self, Row};

const TRACE: &str =
    include_str!("../../../../../../../../../../lean/Verification/StructuralTrace.lean");
const FIELDS: &str =
    include_str!("../../../../../../../../../../lean/Verification/StructuralFields.lean");
const OCTETS: &str =
    include_str!("../../../../../../../../../../lean/Verification/ReturnedBytes.lean");
const REQUIRES: &str = "validated Wasm32 module, faithful private symbols, live parent arena, well-formed immutable constructor input, sufficient stack and memory, successful fresh aligned disjoint allocations and noninterfering arena operations";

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

// Copying a node is an assertion about each individual slot and its
// child. Checking the decoded plan avoids unfolding a module under
// free variables, and covers arbitrary words even outside a mask.
fn copy(label: &str, out: &mut String, p: &Program, k: usize) {
    let mut layouts = Vec::new();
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
        layouts.push(format!(
            "plan artifactBytes entry .copy {tag} = .done {tag} {}",
            lean_list(&cells)
        ));
        let (args, r, recursive) = inputs(tag, fs);
        writeln!(cases, "  | c{tag}{args} =>").unwrap();
        writeln!(cases,"    refine .{} (r := {r}) (s := {r}) rfl ?_ rfl rfl{} (fun _ => rfl) (by intro h; cases h)",
            if recursive {"next"} else {"leaf"},if recursive {" ih"} else {""}).unwrap();
        writeln!(cases, "    rw [layout{tag}]\n    rfl").unwrap();
    }
    // A separate decision for every tag repeatedly decodes the module.
    // Share the decision within bounded groups, then project the exact
    // equation for each branch of the induction above.
    for (group, checks) in layouts.chunks(machine::STAGES_PER_PROOF).enumerate() {
        let start = group * machine::STAGES_PER_PROOF;
        if let [check] = checks {
            writeln!(out, "theorem layout{start} : {check} := by decide +kernel").unwrap();
            continue;
        }
        let mut proof = format!("copyLayouts{group}");
        writeln!(
            out,
            "private theorem {proof} :\n  {} := by decide +kernel",
            checks.join(" ∧\n  ")
        )
        .unwrap();
        for (i, check) in checks.iter().enumerate() {
            let field = if i + 1 == checks.len() { "" } else { ".1" };
            writeln!(out, "theorem layout{} : {check} := {proof}{field}", start + i).unwrap();
            proof.push_str(".2");
        }
    }
    writeln!(out,"theorem _root_.{label}_copy (x : D{k}) : Runs artifactBytes entry .copy (Output.image x) (Output.image x) := by\n  induction x with\n{cases}").unwrap();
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

fn libraries(text: &mut String, rows: &[Row]) {
    if rows.iter().any(|r| r.routed.is_some()) {
        machine::library(text);
        if !text.contains(WORD_BITS) {
            // The source equality may need no bit reasoning. As with
            // trace definitions, emission drops an already imported copy.
            text.push_str(crate::verbs::check::lean::BIT_ROUTES);
            text.push_str(WORD_BITS);
        }
        if !text.contains(FIELDS) {
            text.push_str(FIELDS);
        }
    } else if rows.iter().any(|r| !r.following.is_empty()) {
        machine::library(text);
    }
}

fn worker(label: &str, out: &mut String, p: &Program, k: usize, i: usize, rows: &[Row]) {
    worker_map(label, label, out, p, k, i, rows);
}

fn worker_map(
    label: &str,
    copier: &str,
    out: &mut String,
    p: &Program,
    k: usize,
    i: usize,
    rows: &[Row],
) {
    if rows
        .iter()
        .any(|r| !r.following.is_empty() || r.routed.is_some())
    {
        writeln!(out, "set_option cbv.maxSteps 1000000").unwrap();
    }
    writeln!(out,"theorem _root_.{label}_map (x : D{k}) : Runs artifactBytes entry .worker (Input.image x) (Output.image (f{i} x)) := by\n  induction x with").unwrap();
    for (tag, r) in rows.iter().enumerate() {
        let fs = &p.families[k].variants[tag].1;
        let (args, input, recursive) = inputs(tag, fs);
        let result = row(r.tag, &r.fields);
        let vars = args.trim_end_matches(" ih");
        writeln!(out, "  | c{tag}{args} =>").unwrap();
        if !r.following.is_empty() {
            // In the induction goal, r.tag is a projection from a row
            // with open fields. Present its definitionally equal, closed
            // ordinal to the plan checker. Only the plan is closed.
            let mut rows = vec![result];
            rows.extend(r.following.iter().map(|(t, f)| row(*t, f)));
            writeln!(out,"    refine .expand (r := {input}) (rows := {}) rfl ?_ rfl ih ({copier}_copy (f{i} (.c{tag}{vars})))
    conv => lhs; arg 2; change plan artifactBytes entry .worker {tag}; checkedPlan
    first
    | rfl
    | simp only [expansion, Row.words, HaleTrace.Term.eval, environment,
        List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some,
        List.map_cons, List.map_nil, Option.map_some, Option.map_none,
        BitVec.xor_comm, BitVec.and_comm, BitVec.or_comm, BitVec.add_comm]",lean_list(&rows)).unwrap();
            continue;
        }
        if let Some((tail, fields)) = &r.suffix {
            let last = row(*tail, fields);
            writeln!(out,"    refine .suffix (tag := {tag}) (head := {result}) (tail := {last}) rfl ?_ ({copier}_copy (f{i} (.c{tag})))\n    decide +kernel").unwrap();
            continue;
        }
        writeln!(out,"    refine .{} (r := {input}) (s := {result}) rfl ?_ rfl rfl{} (by intro h; cases h) (fun _ => {copier}_copy (f{i} (.c{tag}{vars})))",
            if recursive {"next"} else {"leaf"},if recursive {" ih"} else {""}).unwrap();
        if let Some(fields) = &r.routed {
            let exprs = fields
                .iter()
                .map(|f| match f {
                    Some(t) => format!("some {}", replay::refinement::word(t)),
                    None => "none".into(),
                })
                .collect::<Vec<_>>();
            writeln!(out, "    refine HaleWasm.Heap.Spine.Fields.checked {} {} {} ({input} : Row).words (plan artifactBytes entry .worker {tag}) ?_
    conv => lhs; arg 4; checkedPlan
    decide +kernel", fs.len(), r.tag, lean_list(&exprs)).unwrap();
        } else if let Some((mask, projected)) = &r.window {
            writeln!(out,"    exact checked (p := plan artifactBytes entry .worker {tag}) {mask}\n      (fun x1 => {}) (by decide +kernel) (by decide +kernel) x1 {}",
                row(r.tag,projected),if recursive {"[0]"} else {"[]"}).unwrap();
        } else {
            writeln!(out, "    decide +kernel").unwrap();
        }
    }
}

fn candidate(bytes: &[u8], name: &str) -> bool {
    // Cheap filter only. The kernel resolves exact private names,
    // signatures, call targets and both instruction bodies from bytes.
    // Include the Wasm string length so that a surviving observer
    // called readTotal does not request a proof of a missing read.
    // The u32 length may be padded to any width through five bytes.
    if name.is_empty() || name.len() >= bytes.len() {
        return false;
    }
    let mut n = name.len();
    let mut prefix = [0u8; 5];
    for i in 0..prefix.len() {
        prefix[i] = (n & 127) as u8;
        n >>= 7;
        if n == 0
            && bytes
                .windows(i + 1 + name.len())
                .any(|s| s[..=i] == prefix[..=i] && &s[i + 1..] == name.as_bytes())
        {
            return true;
        }
        prefix[i] |= 128;
    }
    false
}

enum ProofPlan {
    Direct(Vec<Row>),
    Composed(spine::Composition),
    Wrapped(spine::Framed),
    Initialized(Machine),
    Accumulating(spine::Accumulator),
}

impl ProofPlan {
    fn discover(p: &Program, i: usize, bytes: &[u8]) -> Option<Self> {
        if candidate(bytes, &p.functions[i].name) {
            if let Some(rows) = spine::rows(p, i) {
                return Some(Self::Direct(rows));
            }
        }
        if let Some(c) = spine::composition(p, i, |name| candidate(bytes, name)) {
            if let spine::Reader::Guarded(g) = &c.second {
                // This filter only detects an erased final register.
                if g.slot == g.machine.forwarded
                    && [c.inner, c.outer].iter().any(|i| {
                        super::super::super::buffer::carries_register(bytes, &p.functions[*i].name)
                            != Some(true)
                    })
                {
                    return None;
                }
            }
            if let spine::Producer::Framed(w) = &c.first {
                if !framed::retained(p, c.inner, w, bytes) {
                    return None;
                }
            }
            let copy = copier(p, c.middle);
            return (candidate(bytes, &p.functions[c.inner].name)
                && candidate(bytes, &copy)
                && candidate(bytes, &p.functions[c.worker()].name))
            .then_some(Self::Composed(c));
        }
        if candidate(bytes, &p.functions[i].name) {
            if let Some(a) = spine::accumulator(p, i) {
                return candidate(bytes, &p.functions[a.query].name)
                    .then_some(Self::Accumulating(a));
            }
        }
        if let Some(m) = spine::machine(p, i) {
            return candidate(bytes, &p.functions[m.worker].name).then_some(Self::Initialized(m));
        }
        let w = spine::framed_writer(p, i)?;
        framed::retained(p, i, &w, bytes).then_some(Self::Wrapped(w))
    }
}

fn frame_binding(p: &Program, w: &spine::Framed) -> serde_json::Value {
    json!({
        "worker":w.worker, "symbol":p.functions[w.worker].name,
        "terminal":w.terminal, "terminal_symbol":p.functions[w.terminal].name,
        "initial_words":w.initial
    })
}

fn copier(p: &Program, j: usize) -> String {
    format!("__hale_deep_copy.{}.shared", p.families[j].record)
}

fn images(text: &mut String, p: &Program, k: usize, j: usize, prior: bool) {
    for (role, family) in [("Input", k), ("Output", j)] {
        writeln!(text, "namespace {role}").unwrap();
        if prior && role == "Input" {
            writeln!(text, "abbrev image := Prior.Output.image").unwrap();
        } else {
            wasm::family_image(text, p, family);
        }
        writeln!(text, "end {role}").unwrap();
    }
}

#[derive(Default)]
pub(in super::super::super) struct Components {
    pub byte_transfers: Vec<serde_json::Value>,
    pub partial_groups: Vec<serde_json::Value>,
    pub parsers: Vec<serde_json::Value>,
    pub frame_readers: Vec<serde_json::Value>,
    pub words: Vec<serde_json::Value>,
    pub updates: Vec<serde_json::Value>,
}

impl Components {
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
            && self.parsers.is_empty()
            && self.frame_readers.is_empty()
            && self.updates.is_empty()
            && self.partial_groups.is_empty()
            && self.byte_transfers.is_empty()
    }
}

pub(in super::super::super) fn emit(
    programs: &BTreeMap<std::path::PathBuf, hale_syntax::ast::Program>,
    model: &ApplicationModel,
    checks: &hale_types::proof::Evaluation<'_, '_>,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    bytes: &[u8],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) -> Components {
    let mut helpers = Components::default();
    let mut decoded = machine::Stages::default();
    // A caller can precede its reader. Defer composition until all
    // worker bindings are available, retaining the original evidence.
    let mut callers = Vec::new();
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
        let slice = match evidence.as_slice() {
            [Evidence::Structural(p)] if frame::eligible(p) => {
                callers.push((n, evidence));
                callers.last().unwrap().1.as_slice()
            }
            other => other,
        };
        let [Evidence::Structural(proof)] = slice else {
            continue;
        };
        component::emit(n, proof, bytes, text, &mut helpers.words);
        update::emit(n, proof, bytes, text, &mut helpers.updates);
        let program = proof.program;
        let k = proof.family;
        let reference = proof.spec.1;
        let Sort::Data(j) = program.functions[reference].result else {
            lookup::emit(n, proof, bytes, text, entries, bindings);
            continue;
        };
        if stream::emit(
            programs,
            model,
            n,
            proof,
            bytes,
            text,
            &mut helpers,
            entries,
            bindings,
        ) {
            continue;
        }
        let copier = copier(program, j);
        if !candidate(bytes, &copier) {
            continue;
        }
        // Keep the original positions in ReturnsLike, even when an earlier
        // member was removed at link time. Only a complete group can bind.
        let mut unbound = Vec::new();
        let mut plans = Vec::new();
        for (position, (id, i, _)) in proof.entries.iter().enumerate() {
            if let Some(plan) = ProofPlan::discover(program, *i, bytes) {
                plans.push((position, id, i, plan));
            } else {
                unbound.push(json!({"function":id.index(),"structural_member":i}));
            }
        }
        let mut members = Vec::new();
        for (position, id, i, plan) in plans {
            if !text.contains(TRACE) {
                wasm::libraries(text, false);
                text.push_str(TRACE);
            }
            let f = id.index();
            let state = if let ProofPlan::Accumulating(a) = &plan {
                Some(a.state)
            } else {
                None
            };
            let arguments = program.functions[*i].inputs.len() - 1;
            let forwarded = arguments - usize::from(state.is_some());
            let params = machine::params(arguments);
            let args = params.iter().map(|v| format!(" {v}")).collect::<String>();
            let bind = if let Some(s) = state {
                format!(" (x1 : D{s}) ({} : BitVec 64)", params[1..].join(" "))
            } else if args.is_empty() {
                String::new()
            } else {
                format!(" ({args} : BitVec 64)")
            };
            let input = if args.is_empty() {
                "x".into()
            } else {
                format!("(x, {})", params.join(", "))
            };
            let (worker, arity, relation) = match &plan {
                ProofPlan::Accumulating(_) => {
                    accumulator::library(text);
                    (*i,arguments+1,format!("Accumulates artifactBytes LinkedMap{n}_{f}.entry LinkedMap{n}_{f}.query"))
                }
                ProofPlan::Direct(rows) => {
                    libraries(text, rows);
                    (
                        *i,
                        1,
                        format!("Runs artifactBytes LinkedMap{n}_{f}.entry .worker"),
                    )
                }
                ProofPlan::Composed(c) => {
                    if let spine::Producer::Map(first) = &c.first {
                        libraries(text, first);
                    }
                    let pair = format!(
                        "artifactBytes LinkedMap{n}_{f}.Prior.entry LinkedMap{n}_{f}.entry"
                    );
                    match &c.second {
                        spine::Reader::Registers(pass) => {
                            machine::library(text);
                            let count = pass.machine.forwarded;
                            let (left, right) = params.split_at(forwarded - count);
                            (
                                c.outer,
                                1 + count,
                                format!(
                                    "ProcessPair {pair} {} {}",
                                    lean_list(left),
                                    lean_list(right)
                                ),
                            )
                        }
                        spine::Reader::Guarded(_) => {
                            machine::library(text);
                            (
                                c.outer,
                                1 + forwarded,
                                format!("ProcessBoth {pair} {}", lean_list(&params)),
                            )
                        }
                        spine::Reader::Map(rows) => {
                            libraries(text, rows);
                            (c.outer, 1, format!("Composed {pair}"))
                        }
                        spine::Reader::Initialized(m) => {
                            machine::library(text);
                            let rel = if matches!(&c.first, spine::Producer::Writer(_)) {
                                builder::library(text);
                                format!("ProcessWrites artifactBytes LinkedMap{n}_{f}.Prior.entry LinkedMap{n}_{f}.Prior.names LinkedMap{n}_{f}.entry")
                            } else if matches!(&c.first, spine::Producer::Framed(_)) {
                                framed::library(text);
                                framed::relation(&format!("LinkedMap{n}_{f}."))
                            } else {
                                format!("ProcessAfter {pair}")
                            };
                            (
                                m.worker,
                                1 + m.initial.len() + m.forwarded,
                                format!("{rel} {}", machine::words(m)),
                            )
                        }
                    }
                }
                ProofPlan::Wrapped(_) => {
                    machine::library(text);
                    framed::library(text);
                    let ns = format!("LinkedMap{n}_{f}");
                    (
                        *i,
                        1,
                        format!("Wraps artifactBytes {ns}.entry {ns}.terminal {ns}.wrapper"),
                    )
                }
                ProofPlan::Initialized(m) => {
                    machine::library(text);
                    (
                        m.worker,
                        1 + m.initial.len() + m.forwarded,
                        format!(
                            "Processes artifactBytes LinkedMap{n}_{f}.entry {}",
                            machine::words(m)
                        ),
                    )
                }
            };
            let reader_name = &program.functions[worker].name;
            let inline = matches!(
                &plan,
                ProofPlan::Composed(c) if matches!(&c.first, spine::Producer::Framed(w) if w.inline)
            );
            let (name, arity, relation) = if inline {
                (
                    &program.functions[*i].name,
                    1,
                    framed::piped(&format!("LinkedMap{n}_{f}."), arity - 1),
                )
            } else {
                (reader_name, arity, relation)
            };
            let ns = format!("LinkedMap{n}_{f}");
            let label = format!("c_{n}_f{f}");
            let root = if unbound.is_empty() {
                format!("{label}_bytes")
            } else {
                format!("{label}_member_bytes")
            };
            let mut entry = json!({"function":f,"symbol":name,"abi":"hale-arena","arity":arity,"evidence":"instruction-semantics",
                "requires":REQUIRES,"invocation":format!("{label}_map"),"refinement":format!("{label}_copy")});
            let mut binding = json!({"ordinal":n,"function":f,"symbol":name,"theorem":root,"observation":"recursive-image",
                "structural_member":i,"structural_reference":reference,"copier":copier});
            if let ProofPlan::Composed(c) = &plan {
                entry["requires"] = json!(format!(
                    "{REQUIRES}, first result remains live and immutable as the second input"
                ));
                binding["observation"] = json!("composed-recursive-image");
                if forwarded > 0 {
                    binding["forwarded_words"] = json!(forwarded);
                }
                binding["structural_worker"] = json!(worker);
                if let spine::Reader::Initialized(m) = &c.second {
                    binding["structural_adapter"] = json!(c.outer);
                    binding["initial_words"] = json!(m.initial);
                }
                binding["prior"] = json!({"structural_worker":c.inner,"symbol":program.functions[c.inner].name,"copier":self::copier(program,c.middle)});
                if let spine::Producer::Framed(w) = &c.first {
                    binding["prior"]["frame"] = frame_binding(program, w);
                    if w.inline {
                        binding["prior"]["frame"]["reader_symbol"] = json!(reader_name);
                    }
                }
                if let spine::Producer::Registers(pass) = &c.first {
                    binding["prior"]["arguments"] =
                        json!((1..=pass.machine.forwarded).collect::<Vec<_>>());
                }
                if matches!(&c.first, spine::Producer::Forwarded(_)) {
                    binding["prior"]["forwarded_words"] = json!(forwarded);
                }
                if let spine::Producer::Writer(w) = &c.first {
                    binding["prior"]["helpers"] = json!(w.helpers.iter().map(|h|json!({"index":h.function,"symbol":program.functions[h.function].name})).collect::<Vec<_>>());
                }
            }
            if let ProofPlan::Accumulating(a) = &plan {
                binding["observation"] = json!("accumulating-recursive-image");
                binding["forwarded_words"] = json!(forwarded);
                binding["query"] = json!({"index":a.query,"symbol":program.functions[a.query].name,"argument":a.key,"theorem":format!("{label}_query")});
            }
            if let ProofPlan::Wrapped(w) = &plan {
                binding["observation"] = json!("wrapped-recursive-image");
                binding["frame"] = frame_binding(program, w);
            }
            if let ProofPlan::Initialized(m) = &plan {
                binding["observation"] = json!("initialized-recursive-image");
                binding["structural_worker"] = json!(worker);
                binding["initial_words"] = json!(m.initial);
                if forwarded > 0 {
                    binding["forwarded_words"] = json!(forwarded);
                }
            }
            let control = match &plan {
                ProofPlan::Initialized(m) => m.control,
                ProofPlan::Composed(c) => match &c.second {
                    spine::Reader::Initialized(m) => m.control,
                    _ => forwarded,
                },
                _ => forwarded,
            };
            if control != forwarded {
                binding["initial_offset"] = json!(control);
            }
            // Carry the already proved unsigned sequence bound onto
            // the very same returned image. No byte-store claim follows.
            let mut limit = String::new();
            let mut facts = String::new();
            if let Some(c) = proof
                .capacity
                .as_ref()
                .filter(|c| (1 + usize::from(state.is_some())..=arguments).contains(&c.budget))
            {
                let capacity = hale_lean::capacity::theorem(c, n);
                let suffix = ".2".repeat(proof.entries.len());
                binding["capacity"] = json!(capacity);
                limit = format!(" ∧\n    span (f{reference} x{args}) ≤ x{}.toNat", c.budget);
                facts = format!(", {capacity}{suffix} x{args}");
            }
            if let Some(w) = proof.expansion.as_ref().filter(|w| {
                w.member == *i && unbound.is_empty() && matches!(plan, ProofPlan::Wrapped(_))
            }) {
                let root = format!("c_{n}_size");
                let contract = if w.bytes { "Ready" } else { "Provides" };
                let size = format!("inputSpan x * {} + {}", w.stride, w.overhead());
                binding["writer_size"] = json!(root);
                limit = format!(" ∧\n    span (f{reference} x) = {size} ∧\n    HaleIR.Structural.Output.{contract} source (.r{i} x) stream (f{reference} x) ({size})");
                facts = format!(", {root} x");
            }
            if let Some(c) = proof.consumption.as_ref().filter(|c| {
                c.member == *i && unbound.is_empty() && matches!(plan, ProofPlan::Initialized(_))
            }) {
                let root = format!("c_{n}_consumption");
                let size = format!("inputSpan x / {}", c.stride);
                binding["reader_bound"] = json!(root);
                limit = format!(" ∧\n    span (f{reference} x) ≤ {size} ∧\n    HaleIR.Structural.Output.Provides source (.r{i} x) stream (f{reference} x) ({size})");
                facts = format!(", {root} x");
            }
            if let Some(m) = &proof.map_size {
                let root = format!("c_{n}_map_size");
                binding["map_size"] = json!(root);
                let count = replay::map_count(&m.count, "inputSpan x");
                limit = format!(" ∧\n    span (f{reference} x{args}) = {count}");
                facts = format!(", ({root} x{args}).1");
            }
            // Rebuild the same returned image from low bytes and its
            // original terminal. The existing bound, if any, stays intact.
            if let Some(range) = proof.bytes.as_ref().filter(|_| proof.capacity.is_none()) {
                if !text.contains(OCTETS) {
                    text.push_str(OCTETS);
                }
                let tag = range.cell.tag;
                let tail = range.cell.tail;
                let fit = format!("c_{n}_word_fit");
                binding["returned_bytes"] = json!({"word_fit":fit, "tag":tag, "tail":tail});
                let fields = if tail == 1 {
                    ".word w, .ref t"
                } else {
                    ".ref t, .word w"
                };
                let cons = format!("(fun w t => HaleWasm.Heap.Image.node {tag} [{fields}])");
                let result = format!("(f{reference} x{args})");
                limit = format!(
                    " ∧\n    ((words {result}).map (fun w => BitVec.ofNat 8 w.toNat)).foldr
      (fun b t => {cons} (BitVec.ofNat 64 b.toNat) t)
      (Output.image (terminal {result})) = Output.image {result}{limit}"
                );
                facts = format!(
                    ", HaleIR.Structural.Output.imageFromBytes stream {result}
      Output.image {cons} (fun _ _ => rfl) ({fit} x{args}).1{facts}"
                );
            }
            let establish = if facts.is_empty() {
                String::new()
            } else {
                format!("  refine ⟨?_{facts}⟩\n")
            };
            let comparison = match (&plan, &proof.observed_reader) {
                (ProofPlan::Initialized(m), Some(r)) if unbound.is_empty() => {
                    comparison::bind(&mut binding, &label, program, m, r, bytes)
                }
                _ => None,
            };
            let evidence = crate::verbs::lean_evidence::label("spine", &json!([binding, entry]));
            let member = ".2".repeat(position);
            writeln!(
                text,
                "\nnamespace {ns}\nopen HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}"
            )
            .unwrap();
            let (start, subject) = if let ProofPlan::Composed(c) = &plan {
                let before = format!("{label}_prior");
                writeln!(text, "namespace Prior").unwrap();
                let (prior_worker, prior_words) = match &c.first {
                    spine::Producer::Forwarded(_) => (c.inner, forwarded),
                    spine::Producer::Registers(pass) => (c.inner, pass.machine.forwarded),
                    spine::Producer::Framed(w) => (w.worker, w.initial.len()),
                    _ => (c.inner, 0),
                };
                images(text, program, k, c.middle, false);
                writeln!(
                    text,
                    "def entry : HaleWasm.Heap.Spine.Entry := ⟨{},{},{},{},{prior_words}⟩",
                    lean_list(program.functions[prior_worker].name.as_bytes()),
                    lean_list(self::copier(program, c.middle).as_bytes()),
                    layout(program, k),
                    layout(program, c.middle)
                )
                .unwrap();
                copy(&before, text, program, c.middle);
                match &c.first {
                    spine::Producer::Registers(pass) => machine::registers(
                        &before,
                        &before,
                        text,
                        program,
                        k,
                        &pass.machine,
                        &pass.steps,
                        None,
                    ),
                    spine::Producer::Forwarded(g) => {
                        machine::forwarded(&before, &before, text, program, k, g, None)
                    }
                    spine::Producer::Map(rs) => {
                        self::worker(&before, text, program, k, c.inner, rs)
                    }
                    spine::Producer::Writer(w) => builder::emit(&before, text, program, k, c, w),
                    spine::Producer::Framed(w) => {
                        framed::emit(framed::WASM, &before, text, program, k, c.inner, w)
                    }
                }
                writeln!(text, "end Prior").unwrap();
                (c.middle, "Prior.")
            } else {
                (k, "")
            };
            images(text, program, start, j, !subject.is_empty());
            // The public call is the wrapper. The entry in Wraps is
            // the recursive worker, with its own register vector.
            let (body, words) = match &plan {
                ProofPlan::Wrapped(w) => (&program.functions[w.worker].name, w.initial.len()),
                ProofPlan::Composed(spine::Composition {
                    second: spine::Reader::Registers(pass),
                    ..
                }) => (reader_name, pass.machine.forwarded),
                _ => (reader_name, control),
            };
            let target_entry = format!(
                "⟨{},{},{},{},{words}⟩",
                lean_list(body.as_bytes()),
                lean_list(copier.as_bytes()),
                layout(program, start),
                layout(program, j)
            );
            writeln!(text,"def {evidence} : HaleWasm.Heap.Spine.Entry := {target_entry}\ndef entry := {evidence}").unwrap();
            let reuse = (&mut decoded, target_entry.as_str(), ns.as_str());
            copy(&label, text, program, j);
            match &plan {
                ProofPlan::Accumulating(a) => accumulator::emit(&label, text, program, k, *i, a),
                ProofPlan::Direct(rows) => self::worker(&label, text, program, k, *i, rows),
                ProofPlan::Wrapped(w) => framed::emit(framed::WASM, &label, text, program, k, *i, w),
                ProofPlan::Composed(c) => {
                    let after = format!("{label}_last");
                    match &c.second {
                        spine::Reader::Registers(pass) => {
                            machine::registers(
                                &after,
                                &label,
                                text,
                                program,
                                start,
                                &pass.machine,
                                &pass.steps,
                                None,
                            );
                            let (left, right) = params.split_at(forwarded - pass.machine.forwarded);
                            let before = left.join(" ");
                            let rest = right.join(" ");
                            writeln!(text,"theorem _root_.{label}_map (x : D{k}){bind} :
    ProcessPair artifactBytes Prior.entry entry {} {} (Prior.Input.image x) (Output.image (f{i} x{args})) :=
  ⟨_, {label}_prior_map x {before}, {after}_map (f{} x {before}) {rest}⟩",lean_list(left),lean_list(right),c.inner).unwrap();
                        }
                        spine::Reader::Guarded(g) => {
                            machine::forwarded(
                                &after,
                                &label,
                                text,
                                program,
                                start,
                                g,
                                Some((c.inner, k)),
                            );
                            writeln!(text,"theorem _root_.{label}_map (x : D{k}){bind} :
    ProcessBoth artifactBytes Prior.entry entry {} (Prior.Input.image x) (Output.image (f{i} x{args})) :=
  ⟨_, {label}_prior_map x{args}, {after}_map x{args}⟩",lean_list(&params)).unwrap();
                        }
                        spine::Reader::Map(rows) => {
                            self::worker_map(&after, &label, text, program, start, c.outer, rows);
                            writeln!(
                                text,
                                "theorem _root_.{label}_map (x : D{k}) :
    Composed artifactBytes Prior.entry entry (Prior.Input.image x) (Output.image (f{i} x)) :=
  compose (f := f{}) (g := f{}) (middle := Prior.Output.image) {label}_prior_map {after}_map x",
                                c.inner, c.outer
                            )
                            .unwrap();
                        }
                        spine::Reader::Initialized(m) => {
                            machine::worker(machine::WASM, 
                                reuse, &after, &label, text, program, start, c.outer, m,
                            );
                            if let spine::Producer::Framed(w) = &c.first {
                                if w.inline {
                                    framed::pipe(text, &label, k, c, w, m);
                                }
                            }
                            if !inline {
                                let rel = match &c.first {
                                    spine::Producer::Writer(_) => {
                                        "ProcessWrites artifactBytes Prior.entry Prior.names entry"
                                            .to_owned()
                                    }
                                    spine::Producer::Framed(_) => framed::relation(""),
                                    _ => "ProcessAfter artifactBytes Prior.entry entry".to_owned(),
                                };
                                writeln!(
                                    text,
                                    "theorem _root_.{label}_map (x : D{k}){bind} :
    {rel} {} (Prior.Input.image x) (Output.image (f{i} x{args})) :=
  ⟨_, {label}_prior_map x, {after}_map (f{} x){args}⟩",
                                    machine::words(m),
                                    c.inner
                                )
                                .unwrap();
                            }
                        }
                    }
                }
                ProofPlan::Initialized(m) => {
                    machine::worker(machine::WASM, reuse, &label, &label, text, program, k, *i, m)
                }
            }
            let held = if state.is_some() {
                format!(" ({ns}.State.image x1) {}", lean_list(&params[1..]))
            } else {
                String::new()
            };
            let run = format!("HaleWasm.Heap.Spine.{relation} ({ns}.{subject}Input.image x){held} ({ns}.Output.image (f{reference} x{args}))");
            writeln!(
                text,
                "end {ns}
open HaleIR.Equations{n} {ns} in
theorem {root} (x : D{k}){bind} :
    {run}{limit} := by
{establish}  have same : f{i} x{args} = f{reference} x{args} := c_{n}.2.2{member}.1 {input} trivial
  rw [← same]
  exact {label}_map x{args}"
            )
            .unwrap();
            if let Some(r) = comparison {
                comparison::emit(
                    text,
                    &mut decoded,
                    program,
                    k,
                    j,
                    n,
                    &label,
                    &ns,
                    r,
                    &relation,
                );
            }
            entries.push(entry);
            if unbound.is_empty() {
                publication::emit(
                    programs,
                    model,
                    text,
                    bytes,
                    &mut helpers.byte_transfers,
                    proof,
                    n,
                    position,
                    &binding,
                    &run,
                );
                bindings.push(binding);
            } else {
                members.push(binding);
            }
        }
        if !members.is_empty() {
            helpers.partial_groups.push(json!({
                "ordinal":n, "members":members, "unbound":unbound
            }));
        }
    }
    for (n, evidence) in callers {
        if let [Evidence::Structural(p)] = evidence.as_slice() {
            frame::emit(text, bytes, n, p, bindings, &mut helpers.byte_transfers);
            parser::emit(text, bytes, n, p.program, &mut helpers);
            frame::execute::emit(text, n, p.program, &mut helpers);
            frame_reader::emit(text, n, p.program, &mut helpers);
        }
    }
    helpers
}
