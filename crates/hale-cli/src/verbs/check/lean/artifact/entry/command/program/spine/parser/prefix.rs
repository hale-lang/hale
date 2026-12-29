//! Project straight-line lookahead through a spine. Follow only unretained
//! helpers inspecting successive tails, then enumerate their guarded exits.
//! The Lean kernel checks both specialization and the entire reached path.
mod handoff;
use super::*;

#[derive(Clone)]
struct Guard {
    word: usize,
    equal: bool,
    value: i64,
}

impl Guard {
    fn condition(&self) -> String {
        let op = if self.equal { "=" } else { "≠" };
        format!("x{} {op} {}", slot(self.word), term(&Lit(self.value)))
    }
}

// x0 and x2 belong to the first input of the outer induction.
fn slot(word: usize) -> usize {
    if word == 0 {
        1
    } else {
        word + 2
    }
}

struct Route {
    width: usize,
    closed: bool,
    tape: Value,
    equation: Value,
    tests: Vec<Guard>,
    exit: Value,
}

// A constructor match may force opening the next node, but we never
// inspect past the first decision or through another linked invocation.
fn routes(p: &Proofs<'_>, bytes: &[u8], f: usize, output: usize) -> Vec<Route> {
    let mut result = vec![];
    let functions = (0..p.p.functions.len()).collect::<Vec<_>>();
    for width in 2..=8 {
        for closed in [true, false] {
            let end = if closed {
                Construct(p.input, p.end, vec![])
            } else {
                Slot(slot(width))
            };
            let tape = (0..width)
                .rev()
                .fold(end, |xs, i| cell(p.input, p.push, slot(i), xs));
            let mut call = Apply(f, vec![tape.clone()]);
            let mut remaining = 128;
            let mut depth = 0;
            while let Apply(i, mut args) = call {
                if depth > 0 && candidate(bytes, &p.p.functions[i].name) {
                    break;
                }
                let Some(body) = arm(p.p, i, &mut args) else {
                    break;
                };
                let Some(v) = reduce(p.p, body, &args, &functions, &mut remaining) else {
                    break;
                };
                depth += 1;
                if depth != width + usize::from(closed) {
                    call = v;
                    continue;
                }
                let mut pending = vec![(&v, Vec::new())];
                while let Some((x, tests)) = pending.pop() {
                    match x {
                        Branch(Compare::Eq, ab, a, b) => {
                            let [Slot(id), Lit(value)] = **ab else {
                                continue;
                            };
                            let Some(word) = (0..width).find(|i| slot(*i) == id) else {
                                continue;
                            };
                            if tests.iter().any(|g: &Guard| g.word == word) {
                                continue;
                            }
                            for (equal, child) in [(true, a), (false, b)] {
                                let mut next = tests.clone();
                                next.push(Guard { word, equal, value });
                                pending.push((child.as_ref(), next));
                            }
                        }
                        _ if matches!(x,Construct(k,_,xs) if *k == output && xs.is_empty())
                            || (!closed
                                && matches!(x,Apply(i,_) if candidate(bytes,&p.p.functions[*i].name))) =>
                        {
                            result.push(Route {
                                width,
                                closed,
                                tape: tape.clone(),
                                equation: v.clone(),
                                tests,
                                exit: x.clone(),
                            });
                        }
                        _ => (),
                    }
                }
                break;
            }
        }
        if result.iter().any(|r| !r.closed) {
            break;
        }
    }
    result
}

// Force the full-width mask before using word guards. A branch may
// otherwise be left over after reduction of the address environment.
fn path_start(p: &mut Proofs<'_>, plan: &str, guards: &str) -> Option<(String, String)> {
    let pos = p.stage(plan)?;
    let text = format!(
        "  have hs := congrArg (fun ps : List ParserResult.Path => ps[{pos}]?.getD .reject) knownStages0
  simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at hs
  rw [hs]
"
    );
    let rules = format!(", ParserResult.eval, ite_false, show ∀ a : BitVec 64, a &&& (18446744073709551615#64) = a from fun _ => BitVec.and_allOnes{guards}");
    Some((text, rules))
}

fn path_proof(p: &mut Proofs<'_>, plan: &str, guards: &str) -> Option<String> {
    let (mut text, rules) = path_start(p, plan, guards)?;
    accumulator::simplify_action(&mut text, &rules, "prefix path");
    Some(text.trim_end().to_string())
}

fn action(
    p: &mut Proofs<'_>,
    plan: &str,
    regs: &str,
    expect: &str,
    guards: &str,
) -> Option<String> {
    let proof = path_proof(p, plan, guards)?;
    Some(
        format!("have route : ParserResult.eval {regs} ({plan}) = {expect} := by\n{proof}")
            .replace('\n', "\n    "),
    )
}

impl Route {
    fn emit(
        &self,
        p: &mut Proofs<'_>,
        id: usize,
        root: &str,
        num: usize,
    ) -> Option<(String, Json)> {
        let k = p.input;
        let i = p.ids[0];
        let f = p.ids[id];
        let value = self.exit.clone();
        let Construct(_, tag, _) = value else {
            return None;
        };
        let result = term(&value);
        let tape = term(&self.tape);
        let mut focuses = vec![];
        let mut shapes = vec![];
        let mut words = vec![];
        let mut link = &self.tape;
        while let Construct(_, _, xs) = link {
            let (a, b, c) = focus(link)?;
            focuses.push(a);
            shapes.push(b);
            words.push(c);
            let Some(t) = xs.get(1) else { break };
            link = t;
        }
        let vars = words[..self.width].join(" ");
        let mut bind = format!("({vars} : BitVec 64)");
        let mut intro = vars;
        if !self.closed {
            let tail = term(link);
            focuses.push(format!("(.opaqueRef (Input.image {tail}))"));
            shapes.push("none".into());
            words.push("0".into());
            write!(bind, " ({tail} : D{k})").unwrap();
            write!(intro, " {tail}").unwrap();
        }
        let mut guards = vec![];
        let mut source = String::new();
        for (n, c) in self.tests.iter().enumerate() {
            write!(bind, " (h{n} : {})", c.condition()).unwrap();
            write!(intro, " h{n}").unwrap();
            let law = if c.equal {
                "ite_eq_left"
            } else {
                "ite_eq_right"
            };
            write!(source, "\n      rw [{law} h{n}]").unwrap();
            guards.push(json!({"word":c.word,"equal":c.equal,"value":c.value}));
        }
        let plan = format!(
            "ParserResult.readPrefix artifactBytes group {id} {} {} {}",
            shapes[0],
            shapes[1],
            lean_list(&shapes[2..])
        );
        let name = format!("{root}_prefix{num}");
        let mut rules = String::new();
        for n in 0..self.tests.len() {
            write!(rules, ", h{n}").unwrap();
        }
        let checked = action(
            p,
            &plan,
            &lean_list(&words),
            &format!("some ([], .make {tag} [] none)"),
            &rules,
        )?;
        let chain = focuses[2..]
            .iter()
            .fold("trivial".to_owned(), |s, _| format!("⟨rfl,{s}⟩"));
        let x = &focuses[0];
        let y = &focuses[1];
        let more = lean_list(&focuses[2..]);
        let copy = p.terminal(id, tag);
        p.fact = Some((id, self.tape.clone(), value));
        let body = p.case([cell(k, p.push, 0, Slot(2)), self.tape.clone()])?;
        p.fact = None;
        let body = body.replace('\n', "\n    ");
        let equation = term(&self.equation);
        let proof = format!("
theorem _root_.{name} : ∀ (fuel : D{k}) {bind}, ParserResult.Runs artifactBytes group
    (Input.image fuel) (Input.image {tape}) (Output.image (f{i} fuel {tape})) := by
  intro fuel {intro}
  cases fuel with
  | c{} => exact {root} _ _ (by trivial)
  | c{} x0 x2 =>
    have answer : f{f} {tape} = {result} := by
      change {equation} = {result}{source}
      all_goals rfl
    {checked}
    have actual : ParserResult.Executes artifactBytes group {id} [Input.image {tape}] [] (Output.image {result}) :=
      ParserResult.executePrefix (t := t{id}) {x} {y} {more} rfl ⟨rfl,Or.inr rfl⟩ {chain} rfl route (.done rfl) {copy}
    have ih := {root} x2
    {body}
",p.end,p.push);
        Some((
            proof,
            json!({"parser_execution":name,"scope":"worker","cells":self.width,"closed":self.closed,
                        "guards":guards}),
        ))
    }
}

pub(super) fn prove(
    p: &mut Proofs<'_>,
    bytes: &[u8],
    root: &str,
    j: usize,
    frame: Option<&str>,
) -> (String, Vec<Json>, Option<Json>) {
    let mut reader = None;
    let mut text = String::new();
    let mut rows = Vec::new();
    let mut next = None;
    for id in 1..p.ids.len() {
        let f = p.ids[id];
        let worker = &p.p.functions[f];
        if worker.inputs != [Sort::Data(p.input)] || worker.result != Sort::Data(j) {
            continue;
        }
        for route in routes(p, bytes, f, j) {
            if matches!(route.exit, Apply(..)) {
                if next.is_none() {
                    next = handoff::Handoff::discover(
                        p,
                        bytes,
                        id,
                        route.width,
                        &route.tests,
                        &route.exit,
                    )
                    .map(|h| (id, h));
                }
                continue;
            }
            let mut trial = p.clone();
            if let Some((proof, row)) = route.emit(&mut trial, id, root, rows.len()) {
                text.push_str(&proof);
                rows.push(row);
                *p = trial;
            }
        }
    }
    if let Some((id, h)) = next {
        let mut trial = p.clone();
        if let Some((proof, row)) = h.emit(&mut trial, id, root, rows.len()) {
            text.push_str(&proof);
            rows.push(row);
            *p = trial;
            if let Some(frame) = frame {
                let mut trial = p.clone();
                if let Some((proof, row)) = h.reader(&mut trial, id, root, frame, bytes) {
                    text.push_str(&proof);
                    reader = Some(row);
                    *p = trial;
                }
            }
        }
    }
    (text, rows, reader)
}
