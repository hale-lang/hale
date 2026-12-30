//! Prove the full set of reachable phases at once. A phase can stop,
//! return an unread child, call the padding worker, prepend a row or
//! pass a previous reply through a checked chain of constructor calls.
//! No phase makes a claim about executing the decoded actions.
mod append;
mod arithmetic;
mod edges;
use super::*;

fn words(vs: &[Value]) -> String {
    vs.iter().map(term).collect::<Vec<_>>().join(" ")
}

pub(super) fn emit(
    m: &Loop<'_>,
    p: &mut Proofs<'_>,
    entry: usize,
    base: &str,
    bytes: &[u8],
) -> Option<(String, Json)> {
    let h = m.reader;
    let (k, j, r, e, b, f) = (p.input, m.output, m.worker, p.end, p.push, h.reader);
    let Equations::Cases(arms) = p.p.functions[f].equations.as_ref().ok()? else {
        return None;
    };
    let start = literal_word(m.state.first()?)?;
    let count = term(&h.states.first()?[m.count]);
    let seed = term(&h.states.first()?[m.acc]);
    let flag = h.flag?;
    if h.erased == Some(0) || h.erased == Some(flag) || start < 0 {
        return None;
    }
    let mut state = m.state.clone();
    let mut extra = 4;
    for (i, v) in state.iter_mut().enumerate().skip(1) {
        if Some(i) != h.erased && matches!(v, Lit(_)) {
            *v = Slot(extra);
            extra += 1;
        }
    }
    let params = state
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 0 && Some(*i) != h.erased && *i != flag)
        .map(|(_, v)| term(v))
        .collect::<Vec<_>>()
        .join(" ");
    let binds = format!("{params} x3");
    let mut calls = edges::Calls::default();
    let mut phases = BTreeMap::new();
    calls.phases.insert(start);
    while let Some(&s) = calls.phases.iter().find(|s| !phases.contains_key(*s)) {
        if s < 0 || phases.len() >= machine::STAGES_PER_PROOF {
            return None;
        }
        state[0] = Lit(s);
        let mut env = state.clone();
        env.push(Slot(0));
        let edge = calls.project(p.p, m, arms.get(b)?, &env)?;
        phases.insert(s, (edge, state.clone()));
    }
    let app = calls.appender?;
    let mut out = String::from("\nnamespace Tokens\n");
    append::emit(&mut out, p.p, bytes, j, app)?;
    let (rules, retained) = arithmetic::emit(&mut out, p.p, bytes, &calls.words)?;
    let cell = format!("ParserResult.readTokens artifactBytes group {r} ({b},true)");
    writeln!(
        out,
        "
private theorem readCell : wasmStageEq [{cell}] := by decide +kernel
private theorem readId : wasmStageEq [group.targets.length + appender] := by decide +kernel"
    )
    .ok()?;

    let mut proofs = String::new();
    let mut supported = vec![];
    for (&s, (edge, env)) in &phases {
        let val = term(&Lit(s));
        supported.push(val);
        let regs = lean_list(&[vec!["x0".to_string(), "0".into()], m.regs(env)].concat());
        let action = edge.action();
        writeln!(
            out,
            "
private def step{s} (x0 {binds} : BitVec 64) :
    Option (List (ParserResult.Request (BitVec 64)) × ParserResult.Result (BitVec 64)) :=
  {action}

private theorem route{s} (x0 {binds} : BitVec 64) :
    ParserResult.eval {regs} ({cell}) = step{s} x0 {binds} := by
  unfold step{s}
  rw [(List.cons.inj readCell).1]
  try rw [(List.cons.inj readId).1]
  have agree (x : BitVec 64) :=
    (congrArg (fun fn => ParserResult.applyWord fn x) (List.cons.inj resolved).1).symm.trans (scalar x)"
        )
        .ok()?;
        arithmetic::dispatch(
            &mut out,
            &rules,
            retained,
            (s == start).then_some(h.advance()?.bound),
        );
        let args = words(env);
        writeln!(
            proofs,
            "    · have route := route{s} x0 {binds}
      unfold step{s} at route
      generalize projected : f{f} (D{k}.c{b} x0 t) {args} = answer
      rw [f{f}] at projected
      simp (config := {{decide := true}}) only [ite_true,ite_false] at projected"
        )
        .ok()?;
        let exec=format!("ParserResult.Executes.cell (t := t{r}) (tag := {b}) (w := x0) (child := Input.image t) rfl rfl rfl route");
        edge.prove(&mut proofs, "      ", &exec);
    }

    let phases = lean_list(&supported);
    let split = vec!["rfl"; supported.len()].join(" | ");
    let regs = |vs: &[Value]| {
        let mut ws = m.regs(vs);
        ws[0] = "phase".into();
        ws
    };
    let mut args = state.iter().map(term).collect::<Vec<_>>();
    args[0] = "phase".into();
    let src = args.join(" ");
    let eof = format!("ParserResult.read artifactBytes group {r} (some ({e},false)) none");
    let inputs = lean_list(&[vec!["0".to_string(), "0".into()], regs(&state)].concat());
    let stop = terminal(arms.get(e)?, j)?;
    let exit = action(
        p,
        &eof,
        &inputs,
        &format!("some ([], .make {stop} [] none)"),
        "",
    )?;
    let ws = lean_list(&regs(&state));
    let root = format!("{base}_tokens");
    let name = format!("{root}_reader");
    let initial = words(&m.state);
    let kept = lean_list(&m.regs(&m.state));
    let params0 = m
        .state
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != h.erased && *i != flag)
        .map(|(_, x)| term(x))
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(out,"
theorem worker (xs : D{k}) (phase {binds} : BitVec 64) (ok : phase ∈ ({phases} : List (BitVec 64))) :
    ParserResult.Executes artifactBytes group {r} [Input.image xs] {ws}
      (Output.image (f{f} xs {src})) := by
  induction xs generalizing phase {params} with
  | c{e} =>
    {exit}
    exact ParserResult.executeOutput (t := t{r}) (.stop {e}) (.opaqueRef (.word 0)) [] rfl
      ⟨rfl,Or.inl rfl⟩ trivial rfl route (.done rfl) (copyReader _)
  | c{b} x0 t ih =>
    simp only [List.mem_cons, List.not_mem_nil, or_false] at ok
    rcases ok with {split}
{proofs}
-- Only the reset register pair is required at the entry. No condition
-- on the next word, padding, available history or returned plan.
def Accepts (_ : D{k}) (count seed _flag : BitVec 64) : Bool :=
  count == {count} && seed == {seed}

theorem all (t : D{k}) (flag : BitVec 64) : Accepts t {count} {seed} flag = true := rfl

theorem _root_.{name} (xs : D{k}) (x1 x2 x3 : BitVec 64) (ok : Accepts xs x1 x2 x3) :
    ParserResult.Executes artifactBytes group {r} [Input.image xs] {kept}
      (Output.image (f{f} xs {initial})) :=
  worker xs {params0} x3 (by decide)").ok()?;
    let unit = m.lift(p, entry, base, &root, &mut out)?;
    out.push_str("\nend Tokens\n");
    Some((
        out,
        json!({"scope":"worker","parser_execution":name,"target":r,"unit":unit}),
    ))
}
