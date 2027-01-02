//! A retained, initialized prefix writer. Derive the induction over the
//! exact recursive child and the registers that may vary. Resolve each
//! transition against the decoded worker and both of its boundary frames.
use super::super::super::super::buffer;
use super::*;
use replay::structural_term as term;
use spine::{Composition, Framed, Piece};

const COMPOSE: &str = r#"
namespace HaleWasm.Heap.Spine

deriving instance DecidableEq for WriterPlan

def ProcessWrapped (b : Bytes) (writer : Entry) (terminal wrapper : List Nat)
    (reader : Entry) (args : List HaleWord.W) (x z : Image) : Prop :=
  ∃ y, Wraps b writer terminal wrapper x y ∧ Processes b reader args y z

end HaleWasm.Heap.Spine
"#;

/// How the framed proof text names the linked reading: Wasm32's module
/// and entry, or a native entry with its terminal helper. Wasm32's spelling
/// leaves the text exactly as it is.
#[derive(Clone, Copy)]
pub(in super::super) struct Framing<'a> {
    /// What stands for `artifactBytes entry`.
    pub(in super::super) at: &'a str,
    /// The definitions of `terminal` and `wrapper` in place of Wasm32's
    /// symbol names.
    pub(in super::super) terminal: Option<&'a str>,
    /// More rewrites for an action, as `machine::Ctx::rules`.
    pub(in super::super) rules: &'a str,
    /// The reduction budget for the stage table: a native writer walks
    /// its whole window for each stage.
    pub(in super::super) steps: usize,
    /// How many stages one table decides.
    pub(in super::super) per: usize,
}
pub(in super::super) const WASM: Framing =
    Framing { at: "artifactBytes entry", terminal: None, rules: "", steps: 1_000_000, per: machine::STAGES_PER_PROOF };

pub(super) fn library(out: &mut String) {
    builder::library(out);
    if !out.contains(COMPOSE) {
        out.push_str(COMPOSE);
    }
}

pub(super) fn relation(ns: &str) -> String {
    format!("ProcessWrapped artifactBytes {ns}Prior.entry {ns}Prior.terminal {ns}Prior.wrapper {ns}entry")
}

pub(super) fn retained(p: &Program, wrapper: usize, w: &Framed, bytes: &[u8]) -> bool {
    let matches = |i: usize, input: bool| {
        let f = &p.functions[i];
        buffer::record_signature(bytes, &f.name, input, f.inputs.len() - usize::from(input))
            == Some(true)
    };
    matches(w.worker, true) && matches(w.terminal, false) && matches(wrapper, true)
}

// Each copy applies to the entire new prefix and its suffix *before*
// another push. A copy of the final value alone would be insufficient.
pub(super) struct Chain {
    pub(super) operations: Vec<String>,
    result: String,
    pub(super) steps: String,
}

pub(super) fn chain(label: &str, middle: usize, pieces: &[Piece], mut suffix: String) -> Chain {
    let mut steps = String::new();
    let mut operations = vec![];
    for piece in pieces {
        match piece {
            Piece::Push(tag, w) => {
                let word = term(w);
                operations.push(format!(".push {tag} [some {word}, none]"));
                writeln!(steps, "  refine Builds.push ?_").unwrap();
                suffix = format!("(D{middle}.c{tag} {word} {suffix})");
            }
            Piece::Copy => {
                operations.push(".copy".to_owned());
                writeln!(steps, "  refine Builds.copy ({label}_copy {suffix}) ?_").unwrap();
            }
            Piece::Invoke(..) => unreachable!("framed writes only use direct pushes"),
        }
    }
    steps.push_str("  exact Builds.nil\n");
    Chain {
        operations,
        result: suffix,
        steps,
    }
}

pub(super) fn action(
    f: Framing,
    out: &mut String,
    plans: &[String],
    index: usize,
    name: &str,
    bind: &str,
    env: &[String],
    call: &str,
    ops: &[String],
) {
    let slot = index % f.per;
    let group = index / f.per;
    writeln!(
        out,
        "theorem {name}{bind} :
    ({}).eval {} = some ({call} {}) := by
  have hs := congrArg (fun ps : List WriterPlan => ps[{slot}]?.getD .reject) knownStages{group}
  simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at hs
  rw [hs]",
        plans[index],
        lean_list(env),
        lean_list(ops)
    )
    .unwrap();
    let rules = format!(
        "{}{}",
        concat!(
            ", Piece.mapWords, WriterPlan.eval, BitVec.zero_xor, BitVec.xor_zero, ",
            "List.cons_append, List.nil_append, List.length_cons, List.length_nil, ",
            "BitVec.and_comm, BitVec.xor_comm"
        ),
        f.rules
    );
    accumulator::simplify_action(out, &rules, "framed writer");
}

fn applied(args: &[String]) -> String {
    args.iter().map(|x| format!(" {x}")).collect()
}

fn binders(vars: &str) -> String {
    if vars.is_empty() {
        String::new()
    } else {
        format!(" ({} : BitVec 64)", vars.trim())
    }
}

fn seed_candidate(w: &Framed) -> Option<String> {
    let terminal = w.symbolic_terminal.as_ref()?;
    let mut leaves = w.arms.iter().filter(|a| a.terminal.is_some());
    let args = &leaves.next()?.arguments;
    if leaves.any(|a| a.arguments != *args) {
        return None;
    }
    let mut ops = Vec::new();
    for piece in &terminal.pieces {
        ops.push(match piece {
            Piece::Copy => ".copy".to_owned(),
            Piece::Push(tag, x) => format!(".push {tag} [some ({}), none]", hale_lean::structural::seed_word(x, args)?),
            _ => return None,
        });
    }
    Some(format!(".action (.seed {} {})", terminal.empty, lean_list(&ops)))
}

// A leaf can forward the writer's registers and push literal words. The
// normalized arm substitutes fixed registers, but the reader sees the
// original slots (slot zero holds the payload). Propose that exact syntax.
// Only the equality with readFold on this entry can certify it.
fn finish_candidate(w: &Framed, tag: usize) -> Option<String> {
    let arm = w.arms.get(tag)?;
    arm.terminal.as_ref()?;
    if arm.arguments.len() != w.initial.len() {
        return None;
    }
    let mut args = Vec::new();
    for (i, arg) in arm.arguments.iter().enumerate() {
        let slot = i + 1;
        match arg {
            Value::Slot(j) if *j == slot => (),
            Value::Lit(n) if w.fixed[i] && *n == w.initial[i] => (),
            _ => return None,
        }
        args.push(format!(".arg {slot}"));
    }
    let mut ops = Vec::new();
    for piece in &arm.pieces {
        ops.push(match piece {
            Piece::Copy => ".copy".to_owned(),
            Piece::Push(tag, Value::Lit(n)) => {
                format!(".push {tag} [some (.lit {}), none]", *n as u64)
            }
            _ => return None,
        });
    }
    Some(format!(".action (.finish {} {})", lean_list(&args), lean_list(&ops)))
}

pub(in super::super) fn emit(
    f: Framing,
    label: &str,
    whole: &mut String,
    p: &Program,
    input: usize,
    wrapper: usize,
    w: &Framed,
) {
    let middle = w.middle;
    let dynamic = w
        .fixed
        .iter()
        .enumerate()
        .filter_map(|(j, &fixed)| (!fixed).then_some(j))
        .collect::<Vec<_>>();
    let free = dynamic
        .iter()
        .map(|j| format!(" x{}", j + 1))
        .collect::<String>();
    let bind = binders(&free);
    let initial = w
        .initial
        .iter()
        .map(|n| term(&Value::Lit(*n)))
        .collect::<Vec<_>>();
    let mut regs = initial.clone();
    for j in &dynamic {
        regs[*j] = format!("x{}", j + 1);
    }
    let generalize = if free.is_empty() {
        String::new()
    } else {
        format!(" generalizing{free}")
    };
    let payload = format!("x{}", w.initial.len() + 1);
    let mut text = String::new();
    let out = &mut text;
    if let Some(defs) = f.terminal {
        writeln!(out, "{defs}").unwrap();
    }
    writeln!(
        out,
        "{}set_option cbv.maxSteps {}
set_option maxRecDepth 32768
set_option linter.unusedSimpArgs false
set_option linter.unusedVariables false",
        if f.terminal.is_some() {
            String::new()
        } else {
            format!(
                "def terminal : List Nat := {}\ndef wrapper : List Nat := {}\n",
                lean_list(p.functions[w.terminal].name.as_bytes()),
                lean_list(p.functions[wrapper].name.as_bytes())
            )
        },
        f.steps
    )
    .unwrap();
    let mut plans = vec!["readSeed artifactBytes entry terminal".to_owned()];
    plans.extend((0..w.arms.len()).map(|t| format!("readFold artifactBytes entry terminal {t}")));
    // A native root states the writer alone: its caller's code, wrapper
    // or member, is read by the caller's own proof.
    if !w.inline && f.terminal.is_none() {
        plans.push("readWrapped artifactBytes entry terminal wrapper".to_owned());
    }
    if f.terminal.is_some() {
        machine::checked_stages(out, &plans, f.per, |index| match index {
            0 => seed_candidate(w),
            i => finish_candidate(w, i - 1),
        });
    } else {
        machine::known_stages(out, &plans);
    }
    let mut cases = String::new();
    for (tag, arm) in w.arms.iter().enumerate() {
        let args = arm.arguments.iter().map(term).collect::<Vec<_>>();
        let mut env = regs.clone();
        let (vars, call, source, tail, rule) = if let Some(end) = &arm.terminal {
            env.insert(0, "(0#64)".to_owned());
            let seed = chain(
                label,
                middle,
                &end.pieces,
                format!("D{middle}.c{}", end.empty),
            );
            action(
                f,
                out,
                &plans,
                0,
                &format!("seedAction{tag}"),
                &bind,
                &args,
                &format!(".seed {}", end.empty),
                &seed.operations,
            );
            writeln!(
                out,
                "theorem seed{tag}{bind} :
    Seeds artifactBytes entry terminal {} (Output.image {}) := by
  refine .seed rfl (seedAction{tag}{free}) ?_
{}",
                lean_list(&args),
                seed.result,
                seed.steps
            )
            .unwrap();
            writeln!(cases, "  | c{tag} => exact step{tag}{free}").unwrap();
            (
                free.clone(),
                ".finish",
                format!("D{input}.c{tag}"),
                seed.result,
                format!(".finish rfl rfl (action{tag}{free}) (seed{tag}{free})"),
            )
        } else {
            env.insert(0, payload.clone());
            let next = dynamic.iter().map(|j| args[*j].clone()).collect::<Vec<_>>();
            let ys = format!("(f{} xs{})", w.worker, applied(&args));
            writeln!(
                cases,
                "  | c{tag} {payload} xs ih => exact step{tag}{free} {payload} xs (ih{})",
                applied(&next)
            )
            .unwrap();
            (
                format!("{free} {payload}"),
                ".recur",
                format!("(D{input}.c{tag} {payload} xs)"),
                ys,
                format!(".recur rfl rfl (action{tag}{free} {payload}) ih"),
            )
        };
        let built = chain(label, middle, &arm.pieces, tail.clone());
        let mut vars = binders(&vars);
        action(
            f,
            out,
            &plans,
            tag + 1,
            &format!("action{tag}"),
            &vars,
            &env,
            &format!("{call} {}", lean_list(&args)),
            &built.operations,
        );
        if arm.terminal.is_none() {
            write!(vars," (xs : D{input}) (ih : Folds artifactBytes entry terminal {} (Input.image xs) (Output.image {tail}))",lean_list(&args)).unwrap();
        }
        writeln!(
            out,
            "theorem step{tag}{vars} :
    Folds artifactBytes entry terminal {} (Input.image {source}) (Output.image {}) := by
  refine {rule} ?_
{}",
            lean_list(&regs),
            built.result,
            built.steps
        )
        .unwrap();
    }
    writeln!(
        out,
        "theorem _root_.{label}_all (x : D{input}){bind} :
    Folds artifactBytes entry terminal {} (Input.image x) (Output.image (f{} x{})) := by
  induction x{generalize} with
{cases}",
        lean_list(&regs),
        w.worker,
        applied(&regs)
    )
    .unwrap();
    let prefix = chain(
        label,
        middle,
        &w.prefix,
        format!("(f{} x{})", w.worker, applied(&initial)),
    );
    let init = dynamic
        .iter()
        .map(|j| initial[*j].clone())
        .collect::<Vec<_>>();
    let start = format!("(f{} x{})", w.worker, applied(&initial));
    writeln!(
        out,
        "theorem _root_.{label}_start (x : D{input}) :
    Folds artifactBytes entry terminal {} (Input.image x) (Output.image {start}) :=
  {label}_all x{}",
        lean_list(&initial),
        applied(&init)
    )
    .unwrap();
    if f.terminal.is_some() {
        // A native caller builds the header itself, and the caller's own
        // proof covers it: the header term is all that is needed here.
        writeln!(out, "def assembled (x : D{input}) := {}", prefix.result).unwrap();
        whole.push_str(&text.replace("artifactBytes entry", f.at));
        return;
    }
    if w.inline {
        writeln!(
            out,
            "def assembled (x : D{input}) := {}
def operations : List (Piece HaleWord.W) := {}
theorem _root_.{label}_map (x : D{input}) :
    Builds artifactBytes entry [] operations (Output.image {start}) (Output.image (assembled x)) := by
{}",
            prefix.result,
            lean_list(&prefix.operations),
            prefix.steps
        )
        .unwrap();
        whole.push_str(&text.replace("artifactBytes entry", f.at));
        return;
    }
    action(
        f,
        out,
        &plans,
        plans.len() - 1,
        "wrapperAction",
        "",
        &[],
        &format!(".recur {}", lean_list(&initial)),
        &prefix.operations,
    );
    writeln!(
        out,
        "theorem _root_.{label}_map (x : D{input}) :
    Wraps artifactBytes entry terminal wrapper (Input.image x) (Output.image (f{} x)) := by
  refine .wrap wrapperAction ({label}_start x) ?_
{}",
        wrapper, prefix.steps
    )
    .unwrap();
    whole.push_str(&text.replace("artifactBytes entry", f.at));
}

pub(super) fn piped(ns: &str, arity: usize) -> String {
    format!("Pipes artifactBytes {ns}Prior.entry {ns}Prior.terminal {ns}entry {arity} {ns}Prior.wrapper")
}

// The caller returns the reader's result through two arena boundaries,
// the inlined initializer and the caller itself. No standalone invocation
// of the prefix is claimed on this path.
pub(super) fn pipe(
    out: &mut String,
    label: &str,
    input: usize,
    c: &Composition,
    w: &Framed,
    m: &Machine,
) {
    let words = machine::words(m);
    let arity = m.initial.len();
    let seed = lean_list(
        &w.initial
            .iter()
            .map(|v| term(&Value::Lit(*v)))
            .collect::<Vec<_>>(),
    );
    let caller = c.inner;
    let rel = piped("", arity);
    writeln!(
        out,
        "set_option cbv.maxSteps 1000000 in
set_option maxRecDepth 32768 in
theorem pipeAction :
    readPiped artifactBytes Prior.entry Prior.terminal entry {arity} Prior.wrapper =
    some ({seed}, Prior.operations, {words}, [.copy, .copy]) := by
  conv => lhs; checkedPlan
  rfl
theorem _root_.{label}_map (x : D{input}) :
    {rel} (Prior.Input.image x) (Output.image (f{caller} x)) := by
  refine .fold pipeAction ({label}_prior_start x) ({label}_prior_map x)
    ({label}_last_map (Prior.assembled x)) ?_
  exact .copy ({label}_copy (f{caller} x)) (.copy ({label}_copy (f{caller} x)) .nil)"
    )
    .unwrap();
}
