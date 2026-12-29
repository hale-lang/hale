//! Specialize one projected transition with symbolic counter, accumulator,
//! flag and head. Recursive calls are backed by induction on the actual
//! unread spine. Calls outside the invariant get no premise or execution.
mod tokens;
use super::*;

struct Loop<'a> {
    reader: &'a Handoff,
    worker: usize,
    output: usize,
    state: Vec<Value>,
    count: usize,
    acc: usize,
}

enum Step {
    Test(String, Box<Step>, Box<Step>),
    Stop(usize),
    Tail(usize),
    Delegate(Value),
    Next {
        count: Value,
        acc: Value,
        row: Option<(usize, Value)>,
    },
    Open,
}

impl Loop<'_> {
    fn regs(&self, xs: &[Value]) -> Vec<String> {
        xs.iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != self.reader.erased)
            .map(|(_, v)| term(v))
            .collect()
    }

    fn equation(&self, v: &Value, env: &[Value]) -> Option<Step> {
        let h = self.reader;
        let tail = Slot(env.len() + 1);
        let w = |x: &Value| word(x, env);
        let recur = |v: &Value, row| {
            let Apply(i, args) = v else { return None };
            if *i != h.reader || args.first() != Some(&tail) || args.len() != self.state.len() + 1 {
                return None;
            }
            let mut args = args[1..].iter().map(w).collect::<Option<Vec<_>>>()?;
            let count = std::mem::replace(&mut args[self.count], Slot(1));
            let acc = std::mem::replace(&mut args[self.acc], Slot(2));
            (args == self.state).then_some(Step::Next { count, acc, row })
        };
        match v {
            Branch(op, ab, yes, no) => {
                let x = w(&ab[0])?;
                let y = w(&ab[1])?;
                if let (Lit(a), Lit(b)) = (&x, &y) {
                    let hit = match op {
                        Compare::Eq => a == b,
                        Compare::Ne => a != b,
                        Compare::Lt => a < b,
                        Compare::Le => a <= b,
                        Compare::Gt => a > b,
                        Compare::Ge => a >= b,
                    };
                    return self.equation(if hit { yes } else { no }, env);
                }
                let a = self.equation(yes, env).unwrap_or(Step::Open);
                let b = self.equation(no, env).unwrap_or(Step::Open);
                if matches!((&a, &b), (Step::Open, Step::Open)) {
                    return None;
                }
                Some(Step::Test(
                    replay::structural_comparison(*op, &term(&x), &term(&y)),
                    Box::new(a),
                    Box::new(b),
                ))
            }
            Construct(j, k, args) if *j == self.output => match args.as_slice() {
                [] => Some(Step::Stop(*k)),
                [xs] if *xs == tail => Some(Step::Tail(*k)),
                [a, v] => recur(v, Some((*k, w(a)?))),
                _ => None,
            },
            Apply(i, args) if *i == h.suffix => {
                let [xs, n] = args.as_slice() else {
                    return None;
                };
                (*xs == tail).then_some(Step::Delegate(w(n)?))
            }
            _ => recur(v, None),
        }
    }

    fn action(&self, step: &Step) -> String {
        let r = self.worker;
        match step {
            Step::Next { count, acc, row } => {
                let mut next = self.state.clone();
                next[self.count] = count.clone();
                next[self.acc] = acc.clone();
                let regs = lean_list(&self.regs(&next));
                let result = if let Some((k, x)) = row {
                    format!(".make {k} [some {},none] (some 3)", term(x))
                } else {
                    ".pass 3".into()
                };
                format!("(some ([⟨{r},[1],{regs}⟩],{result}))")
            }
            Step::Stop(k) => format!("(some ([], .make {k} [] none))"),
            Step::Tail(k) => format!("(some ([], .make {k} [none] (some 1)))"),
            Step::Delegate(room) => format!("(some ([⟨{},[1],[{}]⟩], .pass 3))", r + 1, term(room)),
            Step::Test(cond, a, b) => format!(
                "(if {cond} then {} else {})",
                self.action(a),
                self.action(b)
            ),
            Step::Open => "none".into(),
        }
    }
}

impl Step {
    fn returns_tail(&self) -> bool {
        match self {
            Self::Tail(_) => true,
            Self::Test(_, a, b) => a.returns_tail() || b.returns_tail(),
            _ => false,
        }
    }

    fn returns(&self, out: &mut String, exec: &str, indent: &str) {
        if let Self::Test(cond, a, b) = self {
            writeln!(out,"{indent}change (if {cond} then _ else _) = answer at projected\n{indent}by_cases branch : {cond}").unwrap();
            for (s, law) in [(a, "ite_eq_left"), (b, "ite_eq_right")] {
                writeln!(out, "{indent}· rw [{law} branch] at ok projected step").unwrap();
                s.returns(out, exec, &format!("{indent}  "));
            }
            return;
        }
        if matches!(self, Self::Open) {
            writeln!(out, "{indent}cases ok").unwrap();
            return;
        }
        let call =
            |run: String| format!("(.call (args := [Input.image t]) rfl ({run}) (.done rfl))");
        let proof = match self {
            Self::Next { count, acc, .. } => call(format!("ih {} {} ok", term(count), term(acc))),
            Self::Delegate(room) => call(format!("(suffixRun t {}).1", term(room))),
            Self::Tail(k) => format!("(.done (by change some (Heap.Image.node {k} [.ref (Input.image t)]) = some (.node {k} [.ref (nestedImage t)]); rw [sameTape]))"),
            _ => "(.done rfl)".to_owned(),
        };
        writeln!(
            out,
            "{indent}subst answer\n{indent}exact {exec} {proof} (copyReader _)"
        )
        .unwrap();
    }
}

impl Handoff {
    pub(in super::super) fn reader(
        &self,
        p: &mut Proofs<'_>,
        entry: usize,
        root: &str,
        frame: &str,
        bytes: &[u8],
    ) -> Option<(String, Json)> {
        let r = p.ids.iter().position(|f| *f == self.reader)?;
        let k = p.input;
        let f = self.reader;
        let Sort::Data(j) = p.p.functions[f].result else {
            return None;
        };
        let Advance { count, acc, bound } = self.advance()?;
        let flag = self.flag?;
        if count == flag || flag == acc || self.erased == Some(flag) {
            return None;
        }
        // Variables 0..3 are the word, count, accumulator and preserved
        // control word respectively. Model slot zero remains the spine.
        let mut state = self.states.first()?.clone();
        state[count] = Slot(1);
        state[acc] = Slot(2);
        state[flag] = Slot(3);
        let machine = Loop {
            reader: self,
            worker: r,
            output: j,
            state,
            count,
            acc,
        };
        let mut env = machine.state.clone();
        env.push(Slot(0));
        let Equations::Cases(arms) = p.p.functions[f].equations.as_ref().ok()? else {
            return None;
        };
        let stop = terminal(arms.get(p.end)?, j)?;
        let step = machine.equation(arms.get(p.push)?, &env)?;
        let position = |i: usize| i - usize::from(self.erased.is_some_and(|j| j < i));
        let follow = format!(
            "{r} {} {} {} {}",
            r + 1,
            position(count),
            position(acc),
            position(flag)
        );
        let requests = machine.action(&step);
        let regs = machine.regs(&machine.state);
        let ws = lean_list(&regs);
        let src = machine.state.iter().map(term).collect::<Vec<_>>().join(" ");
        let (e, m) = (p.end, p.push);
        let eof = format!("ParserResult.read artifactBytes group {r} (some ({e},false)) none");
        let cell = format!("ParserResult.read artifactBytes group {r} (some ({m},true)) none");
        let inputs =
            |head: &str| lean_list(&[vec![head.to_string(), "0".into()], regs.clone()].concat());
        let exit = action(
            p,
            &eof,
            &inputs("0"),
            &format!("some ([], .make {stop} [] none)"),
            "",
        )?;
        // An optimized two-way switch may subtract its lower bound, test
        // unsigned range, then truncate to i32. Split the two counter
        // values, never the contents or length of the input.
        let (mut proof, rules) = path_start(p, &cell, "")?;
        accumulator::normalize_action(&mut proof, &rules);
        let proof = proof.trim_end();
        let offset = bound.wrapping_neg() as u64;
        let next = bound.wrapping_add(1) as u64;
        let bound = bound as u64;
        let values = inputs("x0");
        let name = format!("{root}_reader");
        let tape = if step.returns_tail() {
            format!("abbrev nestedImage := {frame}.Family{k}.image
theorem sameTape (x : D{k}) : Input.image x = nestedImage x := by
  induction x <;> simp only [Input.image, nestedImage, {frame}.Family{k}.image, {frame}.Pair.Output.image, *]
")
        } else {
            String::new()
        };
        let mut out = format!(
            "
def transition (x0 x1 x2 x3 : BitVec 64) : Option (List (ParserResult.Request (BitVec 64)) × ParserResult.Result (BitVec 64)) :=
  {requests}

theorem dispatch (x0 x1 x2 x3 : BitVec 64) :
    ParserResult.eval {values} ({cell}) = transition x0 x1 x2 x3 := by
  unfold transition
{proof}
    clear hs
    have unsigned (w : BitVec 64) (h : 0 ≤ w.toInt) : (w.toNat : Int) = w.toInt := by
      rw [BitVec.toInt_eq_toNat_cond] at h ⊢
      split at h <;> split <;> omega
    by_cases first : x1 = {bound}#64
    · subst x1
      simp (config := {{decide := true, ground := true}}) only [ite_true, ite_false]
      repeat' first | (with_reducible rfl) | (exfalso; omega) | split
    by_cases second : x1 = {next}#64
    · subst x1
      simp (config := {{decide := true, ground := true}}) only [ite_true, ite_false]
      repeat' first | (with_reducible rfl) | (exfalso; omega) | simp (disch := omega) only [unsigned] | split
    have far : 1 < (x1 + {offset}#64).toNat := by
      have notZero : (x1 + {offset}#64).toNat ≠ 0 := fun h => first ((BitVec.add_left_inj ({offset}#64)).mp (BitVec.eq_of_toNat_eq h))
      have notOne : (x1 + {offset}#64).toNat ≠ 1 := fun h => second ((BitVec.add_left_inj ({offset}#64)).mp (BitVec.eq_of_toNat_eq h))
      omega
    simp only [first, second, ite_false]
    repeat' first | (with_reducible rfl) | (exfalso; omega) | split

def Accepts : D{k} → BitVec 64 → BitVec 64 → BitVec 64 → Bool
  | .c{e}, _, _, _ => true
  | .c{m} x0 t, x1, x2, x3 =>
    ParserResult.follows {follow} (Accepts t) (transition x0 x1 x2 x3)

abbrev copyReader := {frame}.Return.copyInput
{tape}
theorem _root_.{name} (xs : D{k}) (x1 x2 x3 : BitVec 64) (ok : Accepts xs x1 x2 x3) :
    ParserResult.Executes artifactBytes group {r} [Input.image xs] {ws}
      (Output.image (f{f} xs {src})) := by
  induction xs generalizing x1 x2 with
  | c{e} =>
    {exit}
    exact ParserResult.executeOutput (t := t{r}) (.stop {e}) (.opaqueRef (.word 0)) [] rfl
      ⟨rfl,Or.inl rfl⟩ trivial rfl route (.done rfl) (copyReader _)
  | c{m} x0 t ih =>
    have step := dispatch x0 x1 x2 x3
    rw [Accepts] at ok
    unfold transition at step ok
    generalize projected : f{f} (D{k}.c{m} x0 t) {src} = answer
"
        );
        let exec=format!("ParserResult.executeOutput (t := t{r}) (.more {m} x0 (Input.image t)) (.opaqueRef (Input.image t)) [] rfl ⟨rfl,Or.inr rfl⟩ trivial rfl step");
        step.returns(&mut out, &exec, "    ");
        let unit = machine.lift(p, entry, root, root, &mut out)?;
        let args = machine
            .state
            .iter()
            .map(|x| {
                Some(match x {
                    Slot(1) => json!("count"),
                    Slot(2) => json!("accumulator"),
                    Slot(3) => json!("flag"),
                    Lit(v) => json!(v),
                    _ => return None,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let mut row = json!({"parser_execution":name,"scope":"worker","target":r,"arguments":args,"erased":self.erased,"unit":unit});
        let mut trial = p.clone();
        if let Some((proof, tokens)) = tokens::emit(&machine, &mut trial, entry, root, bytes) {
            row["tokens"] = tokens;
            out.push_str(&proof);
            *p = trial;
        }
        Some((out, row))
    }
}

// Pull the induction back through the retained unary reader and the
// selecting root. The unary result includes a non-final, unread child.
// A possibly looping outer caller needs a separate continuation proof.
impl Loop<'_> {
    fn lift(
        &self,
        p: &mut Proofs<'_>,
        id: usize,
        base: &str,
        root: &str,
        out: &mut String,
    ) -> Option<Json> {
        let h = self.reader;
        let (last, guards) = h.prefix.split_last()?;
        if !last.equal || last.word != 0 {
            return None;
        }
        let k = p.input;
        let (e, m) = (p.end, p.push);
        let vars = (0..h.start)
            .map(|n| term(&Slot(slot(n))))
            .collect::<Vec<_>>();
        let mut bind = format!("({} : BitVec 64) (t : D{k})", vars.join(" "));
        let mut intro = format!("{} t", vars.join(" "));
        let mut setup = String::new();
        let mut projected = String::new();
        let mut rules = String::new();
        let mut words = vars.clone();
        for (n, g) in guards.iter().enumerate() {
            write!(bind, " (h{n} : {})", g.condition()).unwrap();
            write!(intro, " h{n}").unwrap();
            let w = &vars[g.word];
            if g.equal {
                write!(setup, "\n  subst {w}").unwrap();
                words[g.word] = term(&Lit(g.value));
            } else {
                write!(rules, ", h{n}").unwrap();
                write!(
                    projected,
                    "\n    change (if {w} = {} then _ else _) = _\n    rw [ite_eq_right h{n}]",
                    term(&Lit(g.value))
                )
                .unwrap();
            }
        }
        let tape = |xs: &[String]| {
            xs.iter()
                .rev()
                .fold("t".to_string(), |t, x| format!("(D{k}.c{m} {x} {t})"))
        };
        let input = tape(&vars);
        let data = tape(&words);
        let r = self.worker;
        let mut initial = h.states.first()?.clone();
        initial[h.flag?] = Slot(1);
        let regs = lean_list(&self.regs(&initial));
        let src = initial.iter().map(term).collect::<Vec<_>>().join(" ");
        let n = term(&initial[self.count]);
        let seed = term(&initial[self.acc]);
        let accepted = format!("Accepts t {n} {seed} x1");
        let w = h.start;
        let mut fs = (0..w)
            .map(|i| {
                format!(
                    "(.more {m} {} (Input.image {}))",
                    words[i],
                    tape(&words[i + 1..])
                )
            })
            .collect::<Vec<_>>();
        fs.push("(.opaqueRef (Input.image t))".to_string());
        let cell = format!("(some ({m},true))");
        let mut rest = vec![cell.clone(); w - 2];
        rest.push("none".into());
        let shape = lean_list(&rest);
        let chain = rest
            .iter()
            .fold("trivial".into(), |a: String, _| format!("⟨rfl,{a}⟩"));
        let plan =
            format!("ParserResult.readPrefix artifactBytes group {id} {cell} {cell} {shape}");
        let mut env = words.clone();
        env.push("0".into());
        let read = lean_list(&env);
        let linked = path_proof(p, &plan, &rules)?.replace('\n', "\n  ");
        let (x, y, more) = (&fs[0], &fs[1], lean_list(&fs[2..]));
        let read_fn = h.reader;
        let unit = p.ids[id];
        let outer = p.ids[0];
        let required = term(&Lit(last.value));
        let c = format!("ParserResult.read artifactBytes group 0 {cell} {cell}");
        let root_step = action(
            p,
            &c,
            &format!("[x0,{required}]"),
            &format!("some ([⟨{id},[1],[]⟩],.pass 3)"),
            "",
        )?;
        let start = &vars[0];
        let tail = tape(&vars[1..]);
        let full = tape(&[vec![required.clone()], vars[1..].to_vec()].concat());
        writeln!(out,"
theorem _root_.{root}_unit {bind} (ok : {accepted}) :
    ParserResult.Executes artifactBytes group {id} [Input.image {input}] []
      (Output.image (f{unit} {input})) := by{setup}
  have projected : f{unit} {data} = f{read_fn} t {src} := by{projected}
    all_goals rfl
  rw [projected]
  have step : ParserResult.eval {read} ({plan}) = some ([⟨{r},[{}],{regs}⟩], .pass {}) := by
  {linked}
  exact ParserResult.executeOutput (t := t{id}) {x} {y} {more} rfl ⟨rfl, Or.inr rfl⟩ {chain} rfl step
    (.call (args := [Input.image t]) rfl ({root}_reader t {n} {seed} x1 ok) (.done rfl))
    (copyReader _)

theorem _root_.{root}_final (fuel : D{k}) {bind} (selected : {start} = {required}) (ok : {accepted}) :
    ParserResult.Runs artifactBytes group (Input.image fuel) (Input.image {input})
      (Output.image (f{outer} fuel {input})) := by
  cases fuel with
  | c{e} => exact {base} _ _ (by trivial)
  | c{m} x0 x2 =>
    have parsed := {root}_unit {intro} ok
    subst {start}
    {root_step}
    exact ParserResult.executeOutput (t := t0) (.more {m} x0 (Input.image x2))
      (.more {m} {required} (Input.image {tail})) [] rfl rfl trivial rfl route
      (.call (args := [Input.image {full}]) rfl parsed (.done rfl)) (copyReader _)",w+1,w+2).unwrap();
        Some(
            json!({"scope":"worker","parser_execution":format!("{root}_unit"),"target":id,
         "initial":literal_word(&initial[self.count])?,
         "final":{"scope":"worker","parser_execution":format!("{root}_final")}}),
        )
    }
}
