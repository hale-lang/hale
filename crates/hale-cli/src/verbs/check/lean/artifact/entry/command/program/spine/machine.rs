//! Generate an invariant over the reachable control words of a linear
//! reader. The induction hypothesis quantifies over every other word.
//! Source definitions determine the proposed transitions. Only the
//! linked body can supply a proof of each transition.
use super::*;
use hale_types::proof::structural::spine::{Machine, Step};
use replay::{structural_comparison as comparison, structural_term as term};

const STATE: &str =
    include_str!("../../../../../../../../../../../lean/Verification/StructuralState.lean");

/// How the proof text names the linked reading: Wasm32 reads the module
/// (`artifactBytes`) and abstracts it in each transition proof, a native
/// file is read through its entry alone (`HaleNative.Spine`).
#[derive(Clone, Copy)]
pub(in super::super) struct Ctx {
    /// The arguments before the tag of `stage`, `advance` and `Processes`.
    at: &'static str,
    /// Whether a transition proof abstracts the module.
    module: bool,
    /// Whether the native reader targets System V x86-64.
    x86: bool,
    /// More rewrites for a transition: the forms a native file's code
    /// takes for what the source computes, each proved equal.
    rules: &'static str,
    /// More ways to close a transition's goal once it is rewritten.
    close: &'static str,
}
pub(in super::super) const WASM: Ctx = Ctx {
    at: "artifactBytes entry",
    module: true,
    x86: false,
    rules: "",
    close: "",
};
pub(in super::super) const NATIVE: Ctx = Ctx {
    at: "entry",
    module: false,
    x86: false,
    rules: ", HaleNative.Arith.shr8Low, HaleNative.Arith.notShr8Low, HaleNative.Arith.adler, HaleNative.Arith.header31",
    // LLVM may associate a sum of words differently from the source; the
    // rewrites order the terms but do not reassociate them.
    close: " | ac_rfl",
};
pub(in super::super) const NATIVE_X86: Ctx = Ctx {
    x86: true,
    rules: ", HaleNative.Arith.shr8Low, HaleNative.Arith.adler, HaleNative.Arith.header31, HaleNative.Arith.X86.div31Right, HaleNative.Arith.X86.div31Left, HaleNative.Arith.X86.header31Shl",
    ..NATIVE
};

pub(in super::super) const fn native(arm: bool) -> Ctx {
    if arm {
        NATIVE
    } else {
        NATIVE_X86
    }
}

impl Ctx {
    /// The context's extra rewrites, for proofs written elsewhere.
    pub(in super::super) const fn rules(self) -> &'static str {
        self.rules
    }

    pub(in super::super) fn arithmetic(self, m: &Machine) -> String {
        arithmetic(m, self)
    }
}

pub(super) fn library(text: &mut String) {
    if !text.contains(STATE) {
        if !text.starts_with("import Lean\n") {
            text.insert_str(0, "import Lean\n");
        }
        text.push_str(STATE);
    }
}

pub(in super::super) fn params(count: usize) -> Vec<String> {
    (1..=count).map(|i| format!("x{i}")).collect()
}

pub(in super::super) fn words(m: &Machine) -> String {
    let mut v = params(m.forwarded);
    v.splice(
        m.control..m.control,
        m.initial.iter().map(|x| term(&Value::Lit(*x))),
    );
    lean_list(&v)
}

pub(super) fn action(step: &Step) -> String {
    match step {
        Step::Test(op, [a, b], y, n) => format!(
            "(if {} then {} else {})",
            comparison(*op, &term(a), &term(b)),
            action(y),
            action(n)
        ),
        Step::Return {
            call: None,
            output: Some((tag, fs)),
        } => format!("some (.stop {})", row(*tag, fs)),
        Step::Return {
            call: Some(args),
            output,
        } => {
            let r = output.as_ref().map_or("none".into(), |(tag, fs)| {
                format!("(some {})", row(*tag, fs))
            });
            let words = if let [Value::Construct(_, tag, items), rest @ ..] = args.as_slice() {
                // The frame checks the link to the old accumulator.
                // Retain the new tag and value alongside the registers.
                let mut words = vec![format!("({tag}#64)"), term(&items[0])];
                words.extend(rest.iter().map(term));
                words
            } else {
                args.iter().map(term).collect()
            };
            format!("some (.resume {} {r})", lean_list(&words))
        }
        _ => unreachable!("a transition either returns an output or recurs"),
    }
}

// Even a literal control successor can be computed as a closed
// expression in the module. Compare its value after reading the plan.
// Arguments that are just register moves remain arbitrary.
fn moves(step: &Step) -> bool {
    let Step::Return { call, output } = step else {
        return false;
    };
    call.iter()
        .flatten()
        .chain(output.iter().flat_map(|(_, fs)| fs.iter().flatten()))
        .all(|v| matches!(v, Value::Slot(_) | Value::Lit(_)))
}

fn arithmetic(m: &Machine, ctx: Ctx) -> String {
    let mut rules = m
        .helpers
        .iter()
        .map(|i| format!(", f{i}"))
        .collect::<String>();
    if m.shifts.is_empty() && m.inserts.is_empty() && m.choices.is_empty() {
        rules.push_str(", BitVec.shiftLeft_eq_mul_twoPow");
    }
    for &(mask, n) in &m.shifts {
        let power = 1u64 << n;
        let hi = mask << n;
        write!(
            rules,
            ", shiftMask ({power}#64) ({hi}#64) ({mask}#64) {n} (by decide) (by decide)"
        )
        .unwrap();
    }
    if ctx.x86 && !m.inserts.is_empty() {
        rules.push_str(
            ", HaleNative.Arith.X86.doubleShl1, HaleNative.Arith.X86.doubleShl2, HaleNative.Arith.X86.doubleShl3",
        );
    }
    for &(mask, n) in &m.inserts {
        if !ctx.module {
            // A native reader leaves the shift a shift, and a bit-field
            // insert keeps a mask under it of every bit the shift keeps.
            let kept = u64::MAX >> n;
            write!(
                rules,
                ", joinLowShl _ _ ({mask}#64) {n} (by decide), shlMasked _ ({kept}#64) {n} (by decide)"
            )
            .unwrap();
            if ctx.x86 {
                // On x86-64 a 32-bit `andl` wraps the low mask in a
                // 32-bit zero-extension mask, and `leaq` writes the
                // disjoint combination as a 64-bit sum over a doubling tree.
                if mask <= u32::MAX as u64 {
                    write!(
                        rules,
                        ", HaleNative.Arith.X86.maskLow32 _ ({mask}#64) (by decide), HaleNative.Arith.X86.mask32BeforeLow _ ({mask}#64) (by decide)"
                    )
                    .unwrap();
                }
                write!(
                    rules,
                    ", HaleNative.Arith.X86.orDisjointShlLeft _ _ ({mask}#64) {n} (by decide), HaleNative.Arith.X86.orDisjointShlRight _ _ ({mask}#64) {n} (by decide), HaleNative.Arith.X86.xorDisjointShlRight _ _ ({mask}#64) {n} (by decide)"
                )
                .unwrap();
            }
        } else {
            let power = 1u64 << n;
            write!(
                rules,
                ", joinLow _ _ ({power}#64) ({mask}#64) {n} (by decide) (by decide)"
            )
            .unwrap();
        }
    }
    rules
}

// Share the kernel's module decode across transitions, including readers
// whose successors are all constants. Bound both the closed decision and
// the cost of selecting one result from its list.
pub(super) const STAGES_PER_PROOF: usize = 16;

pub(super) fn known_stages(out: &mut String, stages: &[String]) {
    for (group, plans) in stages.chunks(STAGES_PER_PROOF).enumerate() {
        writeln!(
            out,
            "set_option maxRecDepth 32768 in\nprivate theorem knownStages{group} : wasmStageEq {} := by decide +kernel",
            lean_list(plans)
        )
        .unwrap();
    }
}

/// The same tables through the neutral elaborator, for a native file.
pub(super) fn checked_stages(
    out: &mut String,
    stages: &[String],
    per: usize,
    candidate: impl Fn(usize) -> Option<String>,
) {
    for (group, plans) in stages.chunks(per).enumerate() {
        let proposal = if plans.len() == 1 {
            candidate(group * per).map(|rhs| format!(" => [{rhs}]")).unwrap_or_default()
        } else {
            String::new()
        };
        writeln!(
            out,
            "set_option maxRecDepth 32768 in\nset_option linter.defProp false in\nprivate def knownStages{group} := checkedStages {}{proposal}",
            lean_list(plans)
        )
        .unwrap();
    }
}

// Both sides of a checked Wasm stage table are explicit lists. Project
// the requested equation by constructor injectivity. Simplifying indexed
// lookup on the closed lists can decode the module again in each branch.
pub(super) fn stage_equation(index: usize) -> String {
    let mut tail = format!("knownStages{}", index / STAGES_PER_PROOF);
    for _ in 0..index % STAGES_PER_PROOF {
        tail = format!("(List.cons.inj {tail}).2");
    }
    format!("(List.cons.inj {tail}).1")
}

fn transition(
    ctx: Ctx,
    out: &mut String,
    m: &Machine,
    tag: usize,
    has_word: bool,
    state: Option<u64>,
    step: &Step,
    index: usize,
    excluded: Option<(usize, i64)>,
) {
    let guard = excluded
        .map(|(slot, value)| format!(" (ne : x{slot} ≠ {})", term(&Value::Lit(value))))
        .unwrap_or_default();
    let word = m.initial.len() + m.forwarded + 1;
    let last = if has_word { word } else { word - 1 };
    let mut vars = (1..=last)
        .filter(|i| state.is_none() || *i != m.control + 1)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>();
    let bind = if vars.is_empty() {
        String::new()
    } else {
        format!(" ({} : BitVec 64)", vars.join(" "))
    };
    let x = if has_word {
        vars.pop().unwrap()
    } else {
        "0".into()
    };
    let arity = vars.len();
    let registers = lean_list(&vars);
    let row = if has_word {
        format!("⟨{tag},[some {x},none]⟩")
    } else {
        format!("⟨{tag},[]⟩")
    };
    vars.insert(0, x);
    let env = lean_list(&vars);
    let rhs = action(step);
    if let Some(phase) = state {
        writeln!(out,"theorem step{tag}_{phase}{bind} :\n    act {env} (stage {} {tag} ({phase}#64) {arity}) = {rhs} := by", ctx.at).unwrap();
    } else if !ctx.module {
        writeln!(
            out,
            "private theorem unfoldStep{tag}{bind} :
    advance {at} {row} {registers} = act {env} (forwardedStage {at} {tag}) := rfl
theorem step{tag}{bind}{guard} :
    advance {at} {row} {registers} = {rhs} := by
  rw [unfoldStep{tag}]",
            at = ctx.at
        )
        .unwrap();
    } else {
        // Prove the frame equation with the module abstract. Repeated
        // conversion between advance and act under a split would force
        // the kernel to normalize the whole linked module in each arm.
        writeln!(
            out,
            "private theorem unfoldStep{tag} (b : HaleWasm.Bytes){bind} :
    advance b entry {row} {registers} = act {env} (forwardedStage b entry {tag}) := rfl
theorem step{tag}{bind}{guard} :
    advance artifactBytes entry {row} {registers} = {rhs} := by
  rw [unfoldStep{tag}]"
        )
        .unwrap();
    }
    // Check the transition with the module abstract. Otherwise conversion
    // can decode the linked body again in each arm, despite knownStages.
    // The auxiliary lemma takes the checked slot equation as a premise.
    let group = index / STAGES_PER_PROOF;
    let slot = index % STAGES_PER_PROOF;
    let module = if ctx.module {
        "  generalize hm : artifactBytes = b at hs ⊢\n  clear hm\n".to_owned()
    } else {
        // Keep the entry abstract in the same way. A replaying kernel
        // can otherwise unfold the entry's code while it checks the
        // rewrite with the stage table.
        format!("  generalize he : {} = e at hs ⊢\n  clear he\n", ctx.at)
    };
    writeln!(
        out,
        "  have hs := congrArg (fun ps : List Plan => ps[{slot}]?.getD .reject) knownStages{group}
{module}  as_aux_lemma =>
    simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at hs
    rw [hs]
    clear hs"
    )
    .unwrap();
    if moves(step) {
        writeln!(out, "    rfl").unwrap();
    } else {
        // Expose the closed plan before reducing under free variables.
        // The word rewrites are derived from the source, including masks
        // reassociated across a shift by instruction selection.
        // A retained comparison may move a complemented low field to
        // the right side of an equality. Apply the identity only after
        // splitting the decoded tests, and only for provably disjoint bits.
        let mut rules = String::new();
        for &(mask, n) in &m.shifts {
            if mask < 1u64 << n {
                write!(rules, ", lowEq ({mask}#64) {n} (by decide)").unwrap();
            }
        }
        if !rules.is_empty() {
            rules=format!("\n  all_goals\n    try simp only [BitVec.xor_assoc, BitVec.xor_comm, xorSwap{rules}] at *\n    repeat' first | (with_reducible rfl) | contradiction | split");
        }
        // A reversed signed branch can test y ≤ x for source x < y.
        // Keep both sides in the signed interpretation before splitting.
        fn ordered(step: &Step) -> bool {
            use hale_model::proof::Compare;
            match step {
                Step::Test(Compare::Eq | Compare::Ne, _, a, b) => ordered(a) || ordered(b),
                Step::Test(..) => true,
                Step::Return { .. } => false,
            }
        }
        let order = if ordered(step) {
            ", BitVec.sle_iff_toInt_le"
        } else {
            ""
        };
        let mut extra = "moveXor";
        let mut discharge = "";
        // A terminal test can compare a packed word after the compiler
        // distributes a mask over its fields and removes known zero bits.
        if state.is_none() && !has_word && matches!(step, Step::Test(..)) {
            extra = "moveXor, BitVec.and_or_distrib_right, BitVec.and_assoc, clearShiftedMask";
            discharge = "(disch := decide) ";
        }
        if !m.choices.is_empty() {
            extra = "BitVec.and_assoc, maskedDifference, maskedEqual, BitVec.xor_eq_zero_iff, liftedMask, disjointAdd";
            discharge = "(disch := decide) ";
            rules.push_str(
                "
  all_goals
    try simp_all (config := {ground := true}) only [ite_true, ite_false]
    first
    | (exfalso; simp (config := {ground := true}) only [BitVec.toNat_eq] at *; omega)
    | (repeat' first | rfl | (apply reduceMask; assumption; decide) | (apply congr <;> try rfl))",
            );
        }
        // A worker with no fixed phase uses the proven guard directly.
        // General contradiction search can try to normalize a large
        // wrapped constant when a changed instruction disagrees.
        let (assumptions, search) = if let Some((slot, _)) = excluded {
            // A retained comparison may normalize its literal differently
            // from the source. Only substitute the tested register.
            (
                "ne, ite_false, ",
                format!(" | (subst x{slot}; exact (ne rfl).elim)"),
            )
        } else if state.is_some() {
            ("", " | contradiction | (exfalso; omega)".into())
        } else {
            ("", String::new())
        };
        let proof = format!("  simp (config := {{decide := true, ground := true}}) {discharge}only [{assumptions}act, Plan.eval, HaleTrace.Test.holds, HaleTrace.Rel.test,
    HaleTrace.Term.eval, environment, HaleTrace.mask, ite_true, List.getElem?_cons_zero,
    List.getElem?_cons_succ, Option.getD_some, BitVec.and_allOnes, beq_iff_eq,
    List.map_cons, List.map_nil, Option.map_some, Option.map_none, List.cons_append, List.nil_append, List.length_cons, List.length_nil,
    {extra}, BitVec.or_comm, BitVec.add_comm, BitVec.sub_eq_add_neg, BitVec.slt_iff_toInt_lt{order}, bias{}{}]
  all_goals
    try simp only [show ∀ a : BitVec 64, a &&& (18446744073709551615#64) = a from fun _ => BitVec.and_allOnes, BitVec.toInt_eq_toNat_cond]
    repeat' first | (with_reducible rfl){close}{search} | split{rules}
  all_goals fail \"could not verify the linked transition and its output fields\"",arithmetic(m, ctx), ctx.rules, close = ctx.close);
        for line in proof.lines() {
            writeln!(out, "  {line}").unwrap();
        }
    }
}

fn hypothesis(m: &Machine, call: &[Value]) -> String {
    let args = call
        .iter()
        .enumerate()
        .filter_map(|(i, v)| (i != m.control).then_some(v))
        .map(|x| format!(" {}", term(x)))
        .collect::<String>();
    let at = |state: i64| {
        let pos = m.phases.iter().position(|(s, _)| *s == state).unwrap();
        let rest = ".2".repeat(pos);
        let value = if pos + 1 == m.phases.len() { "" } else { ".1" };
        format!("((ih{args}){rest}{value})")
    };
    let selector = &call[m.control];
    if let Value::Lit(state) = selector {
        return at(*state);
    }
    // The source may select between several literal control words
    // using helper functions. Check this finite cover before using
    // the induction hypothesis. No case restricts the other registers.
    let (_, choices) = m.choices.iter().find(|(x, _)| x == selector).unwrap();
    let cover = choices
        .iter()
        .map(|k| format!("{} = {}", term(selector), term(&Value::Lit(*k))))
        .collect::<Vec<_>>()
        .join(" ∨ ");
    let cases = vec!["selected"; choices.len()].join(" | ");
    let rules = m
        .helpers
        .iter()
        .map(|i| format!("f{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let proofs = choices
        .iter()
        .map(|k| format!(" | exact {}", at(*k)))
        .collect::<String>();
    format!("(by have nextState : {cover} := (by simp only [{rules}]; repeat' first | split | decide); rcases nextState with {cases} <;> rw [selected] <;> first{proofs})")
}

struct Case<'a> {
    machine: &'a Machine,
    label: &'a str,
    data: usize,
    frame: String,
    guarded: bool,
}

impl Case<'_> {
    fn emit(&self, out: &mut String, step: &Step, indent: &str) {
        let m = self.machine;
        let frame = &self.frame;
        match step {
            Step::Test(_, _, yes, no) => {
                writeln!(out, "{indent}split <;> rename_i condition").unwrap();
                for (rule, child) in [("ite_eq_left", yes), ("ite_eq_right", no)] {
                    writeln!(out, "{indent}· rw [{rule} condition] at h").unwrap();
                    self.emit(out, child, &format!("{indent}  "));
                }
            }
            Step::Return { call, output } => {
                let copied = format!("{}_copy", self.label);
                let mut recur = String::new();
                let mut ih = String::new();
                if let Some(args) = call {
                    let x = m.initial.len() + m.forwarded + 2;
                    let args_tail = args
                        .iter()
                        .map(|a| format!(" {}", term(a)))
                        .collect::<String>();
                    recur = format!("(f{} x{x}{args_tail})", m.worker);
                    ih = if m.initial.is_empty() {
                        let proof = if self.guarded {
                            " (by intro forbidden; contradiction)"
                        } else {
                            ""
                        };
                        format!("(ih{args_tail}{proof})")
                    } else {
                        hypothesis(m, args)
                    };
                }
                if let Some((j, fields)) = output {
                    let result = row(*j, fields);
                    let data = self.data;
                    let xs = fields
                        .iter()
                        .map(|x| {
                            format!(" {}", x.as_ref().map(term).unwrap_or_else(|| recur.clone()))
                        })
                        .collect::<String>();
                    let (rule, premises) = if call.is_some() {
                        ("emit", format!("rfl rfl {ih}"))
                    } else {
                        ("stop", "rfl".into())
                    };
                    writeln!(out,"{indent}exact .{rule} {frame} (s := {result}) rfl h {premises} ({copied} (D{data}.c{j}{xs}))").unwrap();
                } else {
                    writeln!(
                        out,
                        "{indent}exact .skip {frame} rfl h rfl {ih} ({copied} {recur})"
                    )
                    .unwrap();
                }
            }
        }
    }
}

// Reuse the closed reduction only for the same module, entry, layout
// and complete phase list. Lean checks the equality again with this
// binding's own entry. The source inductions remain independent.
#[derive(Default)]
pub(in super::super) struct Stages(std::collections::BTreeMap<(String, Vec<String>), String>);

impl Stages {
    fn emit(&mut self, out: &mut String, entry: &str, ns: &str, plans: Vec<String>) {
        let key = (entry.to_owned(), plans);
        if let Some(prior) = self.0.get(&key) {
            for (i, group) in key.1.chunks(STAGES_PER_PROOF).enumerate() {
                writeln!(out,"set_option maxRecDepth 32768 in\nset_option linter.defProp false in\nprivate def knownStages{i} := show {} = _ from {prior}.knownStages{i}",lean_list(group)).unwrap();
            }
        } else {
            // Phased workers share this emitter with native files. Keep
            // their neutral elaborator independent of the Wasm reader.
            for (group, plans) in key.1.chunks(STAGES_PER_PROOF).enumerate() {
                writeln!(
                    out,
                    "set_option maxRecDepth 32768 in\nset_option linter.defProp false in\nprivate def knownStages{group} := checkedStages {}",
                    lean_list(plans)
                )
                .unwrap();
            }
            self.0.insert(key, ns.to_owned());
        }
    }
}

pub(in super::super) fn worker(
    ctx: Ctx,
    reuse: (&mut Stages, &str, &str),
    label: &str,
    copy_label: &str,
    out: &mut String,
    p: &Program,
    k: usize,
    i: usize,
    m: &Machine,
) {
    let Sort::Data(data) = p.functions[i].result else {
        unreachable!("checked output")
    };
    let variants = &p.families[k].variants;
    let word = m.initial.len() + m.forwarded + 1;
    let tail = word + 1;
    let register = (1..word)
        .filter(|i| *i != m.control + 1)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>();
    let vars = register.join(" ");
    let args = register.iter().map(|r| format!(" {r}")).collect::<String>();
    let mut invariant = Vec::new();
    writeln!(
        out,
        "set_option cbv.maxSteps 1000000\nset_option linter.unusedSimpArgs false"
    )
    .unwrap();
    let arity = register.len();
    let mut stages = vec![];
    for (state, steps) in &m.phases {
        for tag in 0..steps.len() {
            stages.push(format!(
                "stage {} {tag} ({}#64) {arity}",
                ctx.at, *state as u64
            ));
        }
    }
    reuse.0.emit(out, reuse.1, reuse.2, stages);
    for (pos, (state, steps)) in m.phases.iter().enumerate() {
        let phase = *state as u64;
        for (tag, step) in steps.iter().enumerate() {
            transition(
                ctx,
                out,
                m,
                tag,
                !variants[tag].1.is_empty(),
                Some(phase),
                step,
                pos * variants.len() + tag,
                None,
            );
        }
        let mut values = register.clone();
        values.insert(m.control, format!("({phase}#64)"));
        invariant.push(format!(
            "Processes {} {} (Input.image x) (Output.image (f{} x {}))",
            ctx.at,
            lean_list(&values),
            m.worker,
            values.join(" ")
        ));
    }
    let quant = if vars.is_empty() {
        String::new()
    } else {
        format!("∀ {vars} : BitVec 64, ")
    };
    writeln!(
        out,
        "theorem _root_.{label}_all (x : D{k}) : {quant}\n    {} := by\n  induction x with",
        invariant.join(" ∧\n    ")
    )
    .unwrap();
    for (tag, (_, fields)) in variants.iter().enumerate() {
        let (input, bind, x) = if fields.is_empty() {
            (format!("⟨{tag},[]⟩"), String::new(), String::new())
        } else {
            (
                format!("⟨{tag},[some x{word},none]⟩"),
                format!(" x{word} x{tail} ih"),
                format!(" x{word}"),
            )
        };
        let child = if fields.is_empty() {
            ".word 0".to_string()
        } else {
            format!("Input.image x{tail}")
        };
        let case = Case {
            machine: m,
            label: copy_label,
            data,
            guarded: false,
            frame: format!("(r := {input}) (x := {child})"),
        };
        writeln!(out, "  | c{tag}{bind} =>").unwrap();
        if !vars.is_empty() {
            writeln!(out, "    intro {vars}").unwrap();
        }
        if m.phases.len() > 1 {
            writeln!(
                out,
                "    refine ⟨{}⟩",
                vec!["?_"; m.phases.len()].join(", ")
            )
            .unwrap();
        }
        for (state, steps) in &m.phases {
            let step = format!("step{tag}_{}{args}{x}", *state as u64);
            if ctx.module {
                writeln!(out, "    · have h := {step}").unwrap();
            } else {
                // State the frame equation through the lemma proved for
                // every entry. Checking it on this entry could make the
                // kernel normalize the entry's whole plan for the phase.
                let mut values = register.clone();
                values.insert(m.control, format!("({}#64)", *state as u64));
                let (own, row) = if fields.is_empty() {
                    ("0".to_string(), "[]".to_string())
                } else {
                    (format!("x{word}"), format!("[some x{word}, none]"))
                };
                writeln!(
                    out,
                    "    · have h := (advance_stage (e := {at}) (tag := {tag}) (fields := {row})
        (args := {}) (regs := {}) (w := {own}) (phase := ({}#64)) (n := {arity})
        {} {} rfl rfl rfl rfl rfl rfl).trans ({step})",
                    lean_list(&values),
                    lean_list(&register),
                    *state as u64,
                    lean_list(&register[..m.control]),
                    lean_list(&register[m.control..]),
                    at = ctx.at,
                )
                .unwrap();
            }
            if matches!(steps[tag], Step::Test(..)) {
                writeln!(
                    out,
                    "      simp (config := {{decide := true}}) only [f{}, ite_false, ite_true]",
                    m.worker
                )
                .unwrap();
            }
            case.emit(out, &steps[tag], "      ");
        }
    }
    let initial = words(m);
    let params = params(m.forwarded)
        .iter()
        .map(|v| format!(" {v}"))
        .collect::<String>();
    let bind = if params.is_empty() {
        String::new()
    } else {
        format!(" ({params} : BitVec 64)")
    };
    let mut values = self::params(m.forwarded);
    values.splice(
        m.control..m.control,
        m.initial[1..].iter().map(|k| term(&Value::Lit(*k))),
    );
    let rest = values.iter().map(|x| format!(" {x}")).collect::<String>();
    let first = if m.phases.len() > 1 { ".1" } else { "" };
    writeln!(out,"theorem _root_.{label}_map (x : D{k}){bind} : Processes {} {initial} (Input.image x) (Output.image (f{i} x{params})) :=
  ({label}_all x{rest}){first}", ctx.at).unwrap();
}

// The second worker can be specialized on the image it receives.
// Under the induction the excluded register value forces an empty
// input. No hypothesis is exported to callers of the composition.
pub(super) fn forwarded(
    label: &str,
    copy_label: &str,
    out: &mut String,
    p: &Program,
    k: usize,
    flow: &spine::Forward,
    prior: Option<(usize, usize)>,
) {
    induction(label, copy_label, out, p, k, flow, prior.is_some());
    if let Some((inner, source)) = prior {
        let i = flow.machine.worker;
        let vars = params(flow.machine.forwarded).join(" ");
        let words = lean_list(&params(flow.machine.forwarded));
        let all = format!("{label}_all");
        writeln!(out,"theorem _root_.{label}_map (x : D{source}) ({vars} : BitVec 64) :
    Processes artifactBytes entry {words} (Input.image (f{inner} x {vars})) (Output.image (f{i} (f{inner} x {vars}) {vars})) := by
  apply {all}
  intro h
  cases x <;> simp only [f{inner}, h, ite_true]").unwrap();
    }
}

// The caller discharges the premise either from the preceding pass or
// from a branch that excludes the reset value for the entire input.
pub(super) fn induction(
    label: &str,
    copy_label: &str,
    out: &mut String,
    p: &Program,
    k: usize,
    flow: &spine::Forward,
    guarded: bool,
) {
    registers(
        label,
        copy_label,
        out,
        p,
        k,
        &flow.machine,
        &flow.steps,
        guarded.then_some(flow),
    );
}

// An unrestricted pass can have many distinct terminals. Only a
// guarded pass can use a producer's single excluded-value invariant.
pub(super) fn registers(
    label: &str,
    copy_label: &str,
    out: &mut String,
    p: &Program,
    k: usize,
    m: &Machine,
    steps: &[Step],
    guard: Option<&spine::Forward>,
) {
    let terminal = |tag: usize| p.families[k].variants[tag].1.is_empty();
    let guarded = guard.is_some();
    let i = m.worker;
    let Sort::Data(data) = p.functions[i].result else {
        unreachable!()
    };
    let args = params(m.forwarded);
    let words = lean_list(&args);
    let vars = args.join(" ");
    let stages = (0..steps.len())
        .map(|j| format!("forwardedStage artifactBytes entry {j}"))
        .collect::<Vec<_>>();
    let inv = if let Some(flow) = guard {
        let end = flow.terminal;
        let n = flow.slot;
        let bound = term(&Value::Lit(flow.value));
        format!("(x{n} = {bound} → x = D{k}.c{end}) → ")
    } else {
        String::new()
    };
    writeln!(
        out,
        "set_option cbv.maxSteps 1000000\nset_option linter.unusedSimpArgs false"
    )
    .unwrap();
    known_stages(out, &stages);
    for (tag, step) in steps.iter().enumerate() {
        let excluded = guard.filter(|_| !terminal(tag)).map(|g| (g.slot, g.value));
        transition(WASM, out, m, tag, !terminal(tag), None, step, tag, excluded);
    }
    let all = if guarded {
        format!("{label}_all")
    } else {
        format!("{label}_map")
    };
    writeln!(
        out,
        "theorem _root_.{all} (x : D{k}) : ∀ {vars} : BitVec 64, {inv}
    Processes artifactBytes entry {words} (Input.image x) (Output.image (f{i} x {vars})) := by
  induction x with"
    )
    .unwrap();
    let word = m.forwarded + 1;
    let tail = word + 1;
    for (tag, step) in steps.iter().enumerate() {
        let leaf = terminal(tag);
        let (frame, bind, head) = if leaf {
            (
                format!("(r := ⟨{tag},[]⟩) (x := .word 0)"),
                String::new(),
                String::new(),
            )
        } else {
            (
                format!("(r := ⟨{tag},[some x{word},none]⟩) (x := Input.image x{tail})"),
                format!(" x{word} x{tail} ih"),
                format!(" x{word}"),
            )
        };
        writeln!(
            out,
            "  | c{tag}{bind} =>\n    intro {vars}{}",
            if guarded { " valid" } else { "" }
        )
        .unwrap();
        let ne = if let Some(flow) = guard.filter(|_| !leaf) {
            let n = flow.slot;
            let bound = term(&Value::Lit(flow.value));
            writeln!(
                out,
                "    have ne : x{n} ≠ {bound} := fun e => by cases valid e"
            )
            .unwrap();
            " ne"
        } else {
            ""
        };
        writeln!(out, "    have h := step{tag} {vars}{head}{ne}").unwrap();
        if matches!(step, Step::Test(..)) {
            writeln!(out, "    simp only [f{i}]").unwrap();
        }
        Case {
            machine: m,
            label: copy_label,
            data,
            frame,
            guarded,
        }
        .emit(out, step, "    ");
    }
}
