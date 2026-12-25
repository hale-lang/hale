//! Generate an invariant over the reachable control words of a linear
//! reader. The induction hypothesis quantifies over every other word.
//! Source definitions determine the proposed transitions. Only the
//! linked body can supply a proof of each transition.
use super::*;
use hale_types::proof::structural::spine::{Machine, Step};
use replay::{structural_comparison as comparison, structural_term as term};

const STATE: &str =
    include_str!("../../../../../../../../../../../lean/Verification/StructuralState.lean");

pub(super) fn library(text: &mut String) {
    if !text.contains(STATE) {
        text.insert_str(0, "import Lean\n");
        text.push_str(STATE);
    }
}

pub(super) fn params(count: usize) -> Vec<String> {
    (1..=count).map(|i| format!("x{i}")).collect()
}

pub(super) fn words(m: &Machine) -> String {
    let mut v = params(m.forwarded);
    v.extend(m.initial.iter().map(|x| term(&Value::Lit(*x))));
    lean_list(&v)
}

fn action(step: &Step) -> String {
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
            format!(
                "some (.resume {} {r})",
                lean_list(&args.iter().map(term).collect::<Vec<_>>())
            )
        }
        _ => unreachable!("a transition either returns an output or recurs"),
    }
}

// For register moves and literals the expected event plan follows
// directly from the source. Compare the entire plan in the kernel.
fn moves(step: &Step, word: usize, control: usize) -> Option<String> {
    let value = |v: &Value| match v {
        Value::Slot(i) if *i == word => Some(".arg 0".to_owned()),
        Value::Slot(i) if (1..word).contains(i) && *i != control => {
            Some(format!(".arg {}", i - usize::from(*i > control)))
        }
        Value::Lit(n) => Some(format!(".lit {}", *n as u64)),
        _ => None,
    };
    let Step::Return { call, output } = step else {
        return None;
    };
    let mut result = None;
    if let Some((tag, fs)) = output {
        let fields = fs
            .iter()
            .map(|x| match x {
                None => Some("none".into()),
                Some(v) => Some(format!("some ({})", value(v)?)),
            })
            .collect::<Option<Vec<_>>>()?;
        result = Some((*tag, lean_list(&fields)));
    }
    if let Some(args) = call {
        let regs = args.iter().map(value).collect::<Option<Vec<_>>>()?;
        let emit = result.map_or("none".into(), |(j, fs)| format!("(some ({j},{fs}))"));
        Some(format!(".resume {} {emit}", lean_list(&regs)))
    } else {
        let (j, fs) = result?;
        Some(format!(".done {j} {fs}"))
    }
}

fn arithmetic(m: &Machine) -> String {
    let mut rules = m
        .helpers
        .iter()
        .map(|i| format!(", f{i}"))
        .collect::<String>();
    for &(mask, n) in &m.shifts {
        let power = 1u64 << n;
        let hi = mask << n;
        write!(
            rules,
            ", shiftMask ({power}#64) ({hi}#64) ({mask}#64) {n} (by decide) (by decide)"
        )
        .unwrap();
    }
    for &(mask, n) in &m.inserts {
        let power = 1u64 << n;
        write!(
            rules,
            ", joinLow _ _ ({power}#64) ({mask}#64) {n} (by decide) (by decide)"
        )
        .unwrap();
    }
    rules
}

fn transition(out: &mut String, m: &Machine, tag: usize, has_word: bool, state: u64, step: &Step) {
    let word = m.initial.len() + m.forwarded + 1;
    let last = if has_word { word } else { word - 1 };
    let mut vars = (1..=last)
        .filter(|i| *i != m.forwarded + 1)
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
    vars.insert(0, x);
    let stage = format!("stage artifactBytes entry {tag} ({state}#64) {arity}");
    writeln!(
        out,
        "theorem step{tag}_{state}{bind} :\n    act {} ({stage}) = {} := by",
        lean_list(&vars),
        action(step)
    )
    .unwrap();
    if let Some(plan) = moves(step, word, m.forwarded + 1) {
        writeln!(
            out,
            "  have h : {stage} = {plan} := by decide +kernel\n  rw [h]\n  rfl"
        )
        .unwrap();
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
        writeln!(out,"  conv => lhs; arg 2; checkedPlan
  simp (config := {{decide := true, ground := true}}) only [act, Plan.eval, HaleTrace.Test.holds, HaleTrace.Rel.test,
    HaleTrace.Term.eval, environment, HaleTrace.mask, ite_true, List.getElem?_cons_zero,
    List.getElem?_cons_succ, Option.getD_some, BitVec.and_allOnes, beq_iff_eq,
    List.map_cons, List.map_nil, Option.map_some, Option.map_none,
    moveXor, BitVec.or_comm, BitVec.add_comm, BitVec.sub_eq_add_neg, BitVec.slt_iff_toInt_lt, bias{}]
  all_goals
    try simp only [show ∀ a : BitVec 64, a &&& (18446744073709551615#64) = a from fun _ => BitVec.and_allOnes, BitVec.toInt_eq_toNat_cond]
    repeat' first | (with_reducible rfl) | contradiction | (exfalso; omega) | split{rules}
  all_goals fail \"could not verify the linked transition and its output fields\"",arithmetic(m)).unwrap();
    }
}

fn hypothesis(m: &Machine, call: &[Value]) -> String {
    let Value::Lit(state) = call[m.forwarded] else {
        unreachable!("checked control word")
    };
    let pos = m.phases.iter().position(|(s, _)| *s == state).unwrap();
    let args = call
        .iter()
        .enumerate()
        .filter_map(|(i, v)| (i != m.forwarded).then_some(v))
        .map(|x| format!(" {}", term(x)))
        .collect::<String>();
    let rest = ".2".repeat(pos);
    let value = if pos + 1 == m.phases.len() { "" } else { ".1" };
    format!("((ih{args}){rest}{value})")
}

struct Case<'a> {
    machine: &'a Machine,
    label: &'a str,
    data: usize,
    frame: String,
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
                    ih = hypothesis(m, args);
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
pub(super) fn worker(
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
        .filter(|i| *i != m.forwarded + 1)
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
    for (state, steps) in &m.phases {
        let phase = *state as u64;
        for (tag, step) in steps.iter().enumerate() {
            transition(out, m, tag, !variants[tag].1.is_empty(), phase, step);
        }
        let mut values = register.clone();
        values.insert(m.forwarded, format!("({phase}#64)"));
        invariant.push(format!(
            "Processes artifactBytes entry {} (Input.image x) (Output.image (f{} x {}))",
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
            writeln!(out, "    · have h := step{tag}_{}{args}{x}", *state as u64).unwrap();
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
    let rest = m.initial[1..]
        .iter()
        .map(|k| format!(" {}", term(&Value::Lit(*k))))
        .collect::<String>();
    let first = if m.phases.len() > 1 { ".1" } else { "" };
    writeln!(out,"theorem _root_.{label}_map (x : D{k}){bind} : Processes artifactBytes entry {initial} (Input.image x) (Output.image (f{i} x{params})) :=
  ({label}_all x{params}{rest}){first}").unwrap();
}
