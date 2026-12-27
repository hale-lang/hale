//! Compose a retained stream worker with the word, update and state
//! query proofs belonging to its own projection. A closed invocation
//! cannot supply an input or select a branch.
mod trim;
use super::super::super::super::buffer;
use super::*;
use crate::verbs::lean_evidence::label;
use replay::structural_term as term;
use spine::{Step, Stream, StreamArm};

const LIBRARY: &str =
    include_str!("../../../../../../../../../../../lean/Verification/StructuralStream.lean");

struct Candidate {
    flow: Stream,
    // None requires a checked inline prepend and history copy.
    update: Option<serde_json::Value>,
    helper: Option<serde_json::Value>,
    nested: BTreeSet<usize>,
}

fn discover(
    n: u32,
    p: &Program,
    member: usize,
    guard: Option<&spine::StateGuard>,
    components: &Components,
    bytes: &[u8],
) -> Option<Candidate> {
    let (flow, helper, update) = if let Some(guard) = guard {
        let owner = |e: &&serde_json::Value| {
            e["ordinal"] == n
                && e["structural_member"] == member
                && e["structural_worker"] == guard.worker
        };
        let mut words = components.words.iter().filter(owner);
        let helper = words.next()?;
        if words.next().is_some() {
            return None;
        }
        let flow = guard.stream(p, member, helper["structural_helper"].as_u64()? as usize)?;
        (
            flow,
            Some(helper.clone()),
            Some(components.updates.iter().find(owner)?.clone()),
        )
    } else if let Some(flow) = Stream::trimmed(p, member) {
        if !trim::retained(p, member, &flow, bytes) {
            return None;
        }
        (flow, None, None)
    } else {
        let flow = Stream::direct(p, member)?;
        let update = update::direct(n, p, member, &flow, bytes);
        if update.is_none()
            && (flow.empty.is_some()
                || candidate(bytes, &p.functions[flow.update].name)
                || !candidate(bytes, &copier(p, flow.state))
                || p.functions[member].result == Sort::Data(flow.state))
        {
            return None;
        }
        (flow, None, update)
    };
    let f = &p.functions[flow.worker];
    let Sort::Data(k) = f.inputs[0] else {
        return None;
    };
    let Sort::Data(j) = f.result else { return None };
    let query = &p.functions[flow.query.query];
    if update
        .as_ref()
        .is_some_and(|u| u["structural_helper"] != flow.update)
        || query.inputs.len() > 31
        || !candidate(bytes, &copier(p, j))
        || buffer::carries_register(bytes, &query.name) != Some(true)
        || buffer::stream_signature(bytes, &f.name, f.inputs.len()) != Some(true)
    {
        return None;
    }
    let nested = p.families[k]
        .variants
        .iter()
        .flat_map(|(_, fs)| fs)
        .filter_map(|s| match s {
            Sort::Data(l) if *l != k => Some(*l),
            _ => None,
        })
        .collect();
    Some(Candidate {
        flow,
        update,
        helper,
        nested,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit(
    programs: &BTreeMap<std::path::PathBuf, hale_syntax::ast::Program>,
    model: &ApplicationModel,
    n: u32,
    proof: &Proof<'_>,
    bytes: &[u8],
    out: &mut String,
    components: &mut Components,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) -> bool {
    let p = proof.program;
    let k = proof.family;
    let reference = proof.spec.1;
    let Sort::Data(j) = p.functions[reference].result else {
        return false;
    };
    let Some(group) = proof
        .entries
        .iter()
        .map(|(_, i, _)| {
            let g = proof
                .state_guards
                .iter()
                .find(|(m, _)| m == i)
                .map(|(_, g)| g);
            discover(n, p, *i, g, components, bytes)
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    if group.is_empty() {
        return false;
    }
    if !out.contains(TRACE) {
        wasm::libraries(out, false);
        out.push_str(TRACE);
    }
    lookup::library(out);
    if !out.contains(LIBRARY) {
        out.push_str(LIBRARY);
    }
    if group.iter().any(|c| c.flow.trimmed.is_some()) && !out.contains(trim::START) {
        out.push_str(trim::START);
    }
    for (position, ((id, i, _), candidate)) in proof.entries.iter().zip(group).enumerate() {
        let f = id.index();
        let a = &candidate.flow;
        let worker = a.worker;
        let q = a.query.query;
        let sym = &p.functions[worker].name;
        let query = &p.functions[q];
        let count = query.inputs.len() - 1;
        let arity = p.functions[worker].inputs.len();
        let arguments = p.functions[*i].inputs.len() - 1;
        let words = machine::params(arguments);
        let vars = words.join(" ");
        let tuple = words.join(", ");
        let mut regs = words;
        let (bind, seed) = if let Some(empty) = a.empty {
            (
                format!("({vars} : BitVec 64)"),
                format!("D{}.c{empty}", a.state),
            )
        } else {
            // Slot two is an input image. It must not be reinterpreted
            // as a word, even for a constructor with no fields.
            let seed = regs.remove(1);
            let mut bind = format!("(x1 : BitVec 64) (x2 : D{})", a.state);
            if regs.len() > 1 {
                write!(bind, " ({} : BitVec 64)", regs[1..].join(" ")).unwrap();
            }
            (bind, seed)
        };
        let forwarded = regs.len();
        regs.extend(a.initial.iter().map(|v| term(&Value::Lit(*v))));
        let vector = lean_list(&regs);
        let ns = format!("LinkedMap{n}_{f}");
        let history = format!("LinkedUpdate{n}_{i}_{}", a.update);
        let prefix = format!("c_{n}_f{f}");
        let inline_copy = format!("{prefix}_history_copy");
        let key = if let Some(update) = &candidate.update {
            format!("{history}.{}", label("update", update))
        } else {
            emit_inline(out, p, n, a, &history, &prefix);
            "[]".to_owned()
        };
        let (helper, word_count) = if let Some(h) = &candidate.helper {
            (
                label("words", h),
                p.functions[a.helper.unwrap()].inputs.len(),
            )
        } else {
            if let Some(update) = &candidate.update {
                update::emit_direct(n, p, *i, a, update, out);
                components.updates.push(update.clone());
            }
            ("[]".to_owned(), 0)
        };
        let root = format!("{prefix}_bytes");
        let copier = copier(p, j);
        let entry = json!({"function":f,"symbol":sym,"abi":"hale-arena","arity":arity,
            "evidence":"instruction-semantics","requires":REQUIRES,
            "invocation":format!("{prefix}_map"),"refinement":format!("{prefix}_copy")});
        let mut binding = json!({"ordinal":n,"function":f,"symbol":sym,"theorem":root,
            "observation":"stateful-recursive-image","structural_member":i,"structural_reference":reference,
            "structural_worker":worker,"copier":copier,"forwarded_words":forwarded,"initial_words":a.initial,
            "state":{"query":q,"symbol":query.name,"arity":count,"family":a.state,
                "nested":candidate.nested}});
        if let Some(empty) = a.empty {
            binding["state"]["empty"] = json!(empty);
        } else {
            binding["state"]["argument"] = json!(2);
        }
        if let Some(update) = &candidate.update {
            binding["state"]["update"] = update["update_execution"].clone();
        } else {
            binding["state"]["inline"] = json!({"helper":a.update,
                "copier":self::copier(p,a.state),"theorem":inline_copy});
        }
        if let Some(t) = &a.trimmed {
            let prepare = t.prepare.machine.worker;
            let trim = t.prepend.pass.machine.worker;
            binding["state"]["start"] = json!({"name":p.functions[*i].name,"control":t.control,
                "prepare":prepare,"prepare_symbol":p.functions[prepare].name,
                "trim":trim,"trim_symbol":p.functions[trim].name,"empty":t.prepend.pass.terminal});
        }
        if let Some(h) = &candidate.helper {
            binding["state"]["word"] = h["word_execution"].clone();
        }
        let mut limit = String::new();
        let mut bound = String::new();
        if let Some(c) = proof.capacity.as_ref().filter(|c| {
            (1..=arguments).contains(&c.budget) && p.functions[*i].inputs[c.budget] == Sort::Word
        }) {
            let capacity = c.theorem(n);
            binding["capacity"] = json!(capacity);
            let suffix = ".2".repeat(proof.entries.len());
            limit = format!(" ∧ span (f{reference} x {vars}) ≤ x{}.toNat", c.budget);
            bound = format!("  refine ⟨?_, {capacity}{suffix} x {vars}⟩\n");
        }
        let evidence = label("spine", &json!([binding, entry]));
        writeln!(
            out,
            "\nnamespace {ns}\nopen HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}"
        )
        .unwrap();
        for l in &candidate.nested {
            writeln!(out, "namespace Family{l}").unwrap();
            wasm::family_image(out, p, *l);
            writeln!(out, "end Family{l}").unwrap();
        }
        images(out, p, k, j, false);
        writeln!(
            out,
            "def {evidence} : HaleWasm.Heap.Spine.Entry := ⟨{}, {}, {}, {}, {}⟩
def entry := {evidence}
set_option cbv.maxSteps 1000000
set_option maxRecDepth 32768
set_option linter.unusedSimpArgs false
namespace Reader
namespace Prior
abbrev entry := {history}.entry
namespace Output
abbrev image := {history}.Output.image
end Output
end Prior
def entry : ScalarQuery := ⟨{}, {count}⟩",
            lean_list(sym.as_bytes()),
            lean_list(copier.as_bytes()),
            layout(p, k),
            layout(p, j),
            arity - 2,
            lean_list(query.name.as_bytes())
        )
        .unwrap();
        lookup::query(out, p, &a.query, &prefix);
        writeln!(
            out,
            "end Reader
def frame : HaleWasm.Heap.Spine.Stream :=
  ⟨entry, {history}.entry, Reader.entry, {key}, ⟨{helper}, {word_count}⟩⟩"
        )
        .unwrap();
        copy(&prefix, out, p, j);
        induction(out, p, k, &candidate, &prefix, &history);
        let state = format!("({history}.Output.image {seed})");
        let member = ".2".repeat(position);
        let rest = regs[1..].join(" ");
        let (run, local, derivation) = if let Some(t) = &a.trimmed {
            let name = lean_list(p.functions[*i].name.as_bytes());
            let control = t.control;
            let pass = t.prepare.machine.worker;
            writeln!(
                out,
                "def start : StreamStart := ⟨{name}, {history}.Prior.entry, {control}⟩"
            )
            .unwrap();
            (
                format!("Starts artifactBytes {ns}.frame {ns}.start"),
                "Starts artifactBytes frame start",
                format!(
                    "by
  have prepared := {prefix}_prepare_map x2 x{control}
  rw [stateImage] at prepared
  exact ⟨by decide +kernel, _, _, prepared, {prefix}_all x x1 (f{pass} x2 x{control}) {rest},
    {prefix}_copy (f{i} x {vars})⟩"
                ),
            )
        } else {
            (
                format!("Streams artifactBytes {ns}.frame"),
                "Streams artifactBytes frame",
                format!("{prefix}_all x {} {seed} {rest}", regs[0]),
            )
        };
        let call = format!("HaleWasm.Heap.Spine.{run} ({ns}.Input.image x) {state} {vector}");
        let result = format!("({ns}.Output.image (f{reference} x {vars}))");
        writeln!(out,"theorem _root_.{prefix}_map (x : D{k}) {bind} :
    {local} (Input.image x) {state} {vector} (Output.image (f{i} x {vars})) :=
  {derivation}
end {ns}
open HaleIR.Equations{n} {ns} in
theorem {root} (x : D{k}) {bind} :
    {call}
      {result}{limit} := by
{bound}  have same : f{i} x {vars} = f{reference} x {vars} := c_{n}.2.2{member}.1 (x, {tuple}) trivial
  rw [← same]
  exact {prefix}_map x {vars}").unwrap();
        publication::emit(
            programs,
            model,
            out,
            bytes,
            &mut components.byte_transfers,
            proof,
            n,
            position,
            &binding,
            &format!("{call} {result}"),
        );
        entries.push(entry);
        bindings.push(binding);
    }
    true
}

// An inlined update has no standalone execution root. Its history
// copier belongs to the actual stream worker, which performs the stores.
fn emit_inline(out: &mut String, p: &Program, n: u32, a: &Stream, history: &str, prefix: &str) {
    let k = a.state;
    writeln!(
        out,
        "\nnamespace {history}\nopen HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}"
    )
    .unwrap();
    images(out, p, k, k, false);
    if a.trimmed.is_some() {
        trim::passes(out, p, a, prefix);
    } else {
        let fields = layout(p, k);
        writeln!(
            out,
            "def entry : HaleWasm.Heap.Spine.Entry := ⟨{},{},{fields},{fields},0⟩",
            lean_list(p.functions[a.worker].name.as_bytes()),
            lean_list(copier(p, k).as_bytes())
        )
        .unwrap();
        copy(&format!("{prefix}_history"), out, p, k);
    }
    writeln!(out, "end {history}").unwrap();
}

// Keep the state with the action in each branch. A terminal result has
// no successor, and a recursive one has exactly the checked update.
fn result(step: &Step, history: &str, next: &str) -> String {
    match step {
        Step::Test(op, [x, y], yes, no) => format!(
            "(if {} then {} else {})",
            replay::structural_comparison(*op, &term(x), &term(y)),
            result(yes, history, next),
            result(no, history, next)
        ),
        Step::Return {
            call,
            output: Some((tag, fields)),
        } => {
            let r = row(*tag, fields);
            if let Some(ws) = call {
                let more = ws.iter().map(term).collect::<Vec<_>>();
                format!(
                    "(.resume {} (some {r}),some ({history}.Output.image {next}))",
                    lean_list(&more)
                )
            } else {
                format!("(.stop {r},none)")
            }
        }
        _ => unreachable!("the stateful frame returns a constructor"),
    }
}

fn args(xs: &[Value]) -> String {
    xs.iter().map(|w| format!(" {}", term(w))).collect()
}

fn updated(a: &Stream, arm: &StreamArm) -> String {
    arm.update
        .as_ref()
        .map(|ws| format!("(f{} {} x2{})", a.update, term(&ws[0]), args(&ws[1..])))
        .unwrap_or_default()
}

fn transition(
    out: &mut String,
    p: &Program,
    c: &Candidate,
    prefix: &str,
    history: &str,
    tag: usize,
    has_payload: bool,
) {
    let a = &c.flow;
    let arm = &a.arms[tag];
    let arity = p.functions[a.worker].inputs.len();
    let payload = if has_payload {
        format!("x{arity}")
    } else {
        "(0#64)".to_owned()
    };
    let regs = (1..arity)
        .filter(|i| *i != 2)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>();
    let mut vars = regs.clone();
    if has_payload {
        vars.push(payload.clone());
    }
    let words = lean_list(&regs);
    let q = a.query.query;
    let mut facts = String::new();
    let read = arm.query.as_ref().map_or_else(
        || "(0#64)".to_owned(),
        |ws| {
            let us = args(ws);
            writeln!(facts, "  have lookup := {prefix}_query x2{us}").unwrap();
            format!("(f{q} x2{us})")
        },
    );
    let word = arm.helper.as_ref().map_or_else(
        || "(0#64)".to_owned(),
        |ws| {
            let us = args(ws);
            let aux = c.helper.as_ref().unwrap()["word_execution"]
                .as_str()
                .unwrap();
            writeln!(facts, "  have score := {aux}_equation{us}").unwrap();
            format!("(f{}{us})", a.helper.unwrap())
        },
    );
    let update = c
        .update
        .as_ref()
        .map(|v| v["update_execution"].as_str().unwrap());
    let next = updated(a, arm);
    // A direct row can be stored in place of a call. Keep the proof
    // of an actual call local to the alternative that needs it.
    let direct = a.helper.is_none() && arm.query.is_none() && update.is_some();
    if let Some(ws) = arm.update.as_ref().filter(|_| !direct) {
        if let Some(update) = update {
            writeln!(
                facts,
                "  have advanceState := ({update} {} x2{}).2
  rw [stateImage] at advanceState",
                term(&ws[0]),
                args(&ws[1..])
            )
            .unwrap();
        } else if a.trimmed.is_some() {
            trim::advance(&mut facts, a, arm, prefix, history, &read, &word);
        } else {
            writeln!(facts, "  have advanceState := {prefix}_history_copy {next}").unwrap();
        }
    }
    let mut rules = a
        .helpers
        .iter()
        .map(|i| format!(", f{i}"))
        .collect::<String>();
    // An inlined arithmetic operation is checked in the worker plan itself.
    // A retained call must additionally discharge Calls.word with its own equation.
    if let Some(helper) = a.helper {
        write!(rules, ", f{helper}").unwrap();
    }
    for &k in &a.masks {
        write!(
            rules,
            ", withinMask ({k}#64) {} (by decide)",
            k.count_ones()
        )
        .unwrap();
    }
    let mut discharge = String::from("exact Calls.nil");
    if arm.query.is_some() {
        discharge.push_str(" | refine Calls.query (s := frame) lookup ?_");
    }
    if let Some(ws) = &arm.update {
        match update {
            None if a.trimmed.is_some() => trim::discharge(&mut discharge, arm),
            None => discharge.push_str(" | refine Calls.prepend (s := frame) advanceState ?_"),
            Some(update) if direct => {
                write!(discharge, " | refine Calls.prepend (s := frame) ({update}_copy {next}) ?_ | refine Calls.update (s := frame) (by have h := ({update} {} x2).2; rw [stateImage] at h; exact h) ?_", term(&ws[0])).unwrap();
            }
            Some(_) => discharge.push_str(" | refine Calls.update (s := frame) advanceState ?_"),
        }
    }
    if arm.helper.is_some() {
        discharge.push_str(" | refine Calls.word (s := frame) score ?_");
    }
    // A conditional read can select a sentinel instead of the query result.
    // Split the update premise with the transition so each branch retains
    // the exact word used in the recursive state.
    let (prepare, finish) = if arm.update.is_some() && arm.query.is_some() && a.helper.is_none() {
        (
            "  revert advanceState\n",
            "    all_goals rw [← hb, ← hf]\n    all_goals intro advanceState\n    all_goals first | refine ⟨_, rfl, ?_⟩ | (exfalso; omega)",
        )
    } else {
        (
            "",
            "    all_goals first | refine ⟨_, rfl, ?_⟩ | (exfalso; omega)\n    all_goals rw [← hb, ← hf]",
        )
    };
    let rhs = result(&arm.step, history, &next);
    let slot = tag % machine::STAGES_PER_PROOF;
    let group = tag / machine::STAGES_PER_PROOF;
    writeln!(out,"theorem branch{tag} (x2 : D{}) ({} : BitVec 64) :
    Transition {tag} {payload} {words} ({history}.Output.image x2) {read} {word} {rhs} := by
{facts}  unfold Transition
  have hs := congrArg (fun ps : List StreamPlan => ps[{slot}]?.getD .reject) knownStages{group}
  simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at hs
  rw [hs]
  clear hs
{prepare}  generalize hb : artifactBytes = b
  generalize hf : frame = fr
  simp (config := {{decide := true, ground := true}}) only [evalStream, StreamCall.eval, act,
      Plan.eval, HaleTrace.Test.holds, HaleTrace.Rel.test, HaleTrace.Term.eval, environment,
      HaleTrace.mask, ite_true, List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some,
      BitVec.and_allOnes, beq_iff_eq, List.map_cons, List.map_nil, Option.map_some, Option.map_none,
      List.cons_append, List.nil_append, List.length_cons, List.length_nil, Option.bind_some,
      BitVec.sle_iff_toInt_le, BitVec.and_or_distrib_right, BitVec.and_assoc, shifted,
      BitVec.add_comm, BitVec.sub_eq_add_neg, BitVec.slt_iff_toInt_lt, bias{rules}]
  all_goals
    try simp only [show ∀ a : BitVec 64, a &&& (18446744073709551615#64) = a from fun _ => BitVec.and_allOnes, bias]
    repeat' (split <;> try simp only [eq_self, ite_true])
{finish}
    all_goals repeat' first | {discharge}
    all_goals fail \"could not verify ordered stream actions\"",a.state,vars.join(" ")).unwrap();
}

fn induction(out: &mut String, p: &Program, k: usize, c: &Candidate, prefix: &str, history: &str) {
    let a = &c.flow;
    let i = a.worker;
    let f = &p.functions[i];
    let arity = f.inputs.len();
    let Sort::Data(j) = f.result else {
        unreachable!()
    };
    let state = a.state;
    let args = (1..arity).map(|s| format!("x{s}")).collect::<Vec<_>>();
    let vars = args.join(" ");
    let rest = if args.len() == 2 {
        String::new()
    } else {
        format!(" ({} : BitVec 64)", args[2..].join(" "))
    };
    let regs = args
        .iter()
        .filter(|s| *s != "x2")
        .cloned()
        .collect::<Vec<_>>();
    let ws = lean_list(&regs);
    let stages = (0..a.arms.len())
        .map(|tag| format!("streamPlan artifactBytes frame {tag}"))
        .collect::<Vec<_>>();
    machine::known_stages(out, &stages);
    writeln!(
        out,
        "
theorem stateImage (x : D{state}) : {history}.Input.image x = {history}.Output.image x := by
  induction x <;> simp_all only [{history}.Input.image, {history}.Output.image]

-- Dropping the low n bits of the mask after a left shift is exact.
theorem shifted (x : BitVec 64) (n : Nat) (m : BitVec 64) :
    (x <<< n) &&& m = x * BitVec.twoPow 64 n &&& ((m >>> n) <<< n) := by
  rw [← BitVec.shiftLeft_eq_mul_twoPow]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  by_cases h : n ≤ i
  · simp [BitVec.getLsbD_shiftLeft, BitVec.getLsbD_ushiftRight, hi, Nat.not_lt_of_ge h,
      Nat.add_sub_of_le h]
  · simp [BitVec.getLsbD_shiftLeft, Nat.lt_of_not_ge h]

def Transition (tag : Nat) (x : BitVec 64) (regs : List (BitVec 64)) (state : Heap.Image)
    (r w : BitVec 64) (result : Action × Option Heap.Image) : Prop :=
  ∃ events, evalStream ((x :: regs) ++ [r,w]) (streamPlan artifactBytes frame tag) =
    some (events, result.1) ∧ Calls artifactBytes frame state r w events result.2"
    )
    .unwrap();
    let mut cases = String::new();
    for (tag, arm) in a.arms.iter().enumerate() {
        let fs = &p.families[k].variants[tag].1;
        let (pattern, fields, child, payload) = match fs.as_slice() {
            [] => (
                String::new(),
                "[]".to_string(),
                "(.word 0)".to_string(),
                String::new(),
            ),
            [Sort::Data(l)] if *l == k => (
                format!(" x{arity} ih"),
                "[none]".to_string(),
                format!("(Input.image x{arity})"),
                String::new(),
            ),
            [Sort::Data(l)] => (
                format!(" x{arity}"),
                "[none]".to_string(),
                format!("(Family{l}.image x{arity})"),
                String::new(),
            ),
            [Sort::Word, Sort::Data(_)] => (
                format!(" x{arity} x{} ih", arity + 1),
                format!("[some x{arity},none]"),
                format!("(Input.image x{})", arity + 1),
                format!(" x{arity}"),
            ),
            _ => unreachable!("projected input shape"),
        };
        transition(out, p, c, prefix, history, tag, !payload.is_empty());
        writeln!(
            cases,
            "  | c{tag}{pattern} =>
    have h := branch{tag} x2 {}{payload}
    rw [f{i}]",
            regs.join(" ")
        )
        .unwrap();
        let r = format!("(r := ⟨{tag},{fields}⟩) (child := {child})");
        accumulator::prove(&mut cases, &arm.step, "    ", &|leaf| {
            let Step::Return {
                call,
                output: Some((out, fields)),
            } = leaf
            else {
                unreachable!()
            };
            let head = row(*out, fields);
            let start = "(by obtain ⟨events, step, calls⟩ := h; exact Streams.";
            if let Some(more) = call {
                let value = term(fields[0].as_ref().unwrap());
                let next = format!(
                    "{} {}{}",
                    term(&more[0]),
                    updated(a, arm),
                    self::args(&more[1..])
                );
                let call = format!("(f{i} x{} {next})", arity + fs.len() - 1);
                format!(
                    "{start}emit {r} (row := {head}) rfl rfl rfl step calls rfl (ih {next}) ({prefix}_copy (D{j}.c{out} {value} {call})))"
                )
            } else {
                format!(
                    "{start}stop {r} (row := {head}) rfl rfl step calls rfl ({prefix}_copy D{j}.c{out}))"
                )
            }
        });
    }
    writeln!(
        out,
        "theorem _root_.{prefix}_all (x : D{k}) (x1 : BitVec 64) (x2 : D{state}){rest} :
    Streams artifactBytes frame (Input.image x) ({history}.Output.image x2) {ws}
      (Output.image (f{i} x {vars})) := by
  induction x generalizing {vars} with
{cases}"
    )
    .unwrap();
}
