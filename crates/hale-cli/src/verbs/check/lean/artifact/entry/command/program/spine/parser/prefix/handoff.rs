//! Follow a retained linear reader on successive words until a word
//! comparison hands its remaining tape to a recursive terminal reader.
//! The search proposes a specialization. The ABI, each reached request,
//! the source equation and the ultimate returned image are kernel-checked.
mod reader;
use super::super::super::super::super::super::buffer::record_signature;
use super::*;
use hale_model::proof::structural::Op;

pub(super) struct Handoff {
    prefix: Vec<Guard>,
    flag: Option<usize>,
    start: usize,
    reader: usize,
    states: Vec<Vec<Value>>,
    erased: Option<usize>,
    scale: i64,
    seed: i64,
    value: i64,
    suffix: usize,
    initial: i64,
    stop: usize,
    limit: usize,
    zero: i64,
    update: Value,
}

// Keep word expressions symbolic, folding only literal control arithmetic.
// The first field of each cell is a fresh, arbitrary 64-bit word.
fn word(v: &Value, args: &[Value]) -> Option<Value> {
    Some(match v {
        Lit(_) => v.clone(),
        // Data input at slot zero and the unconsumed tail are not words.
        Slot(i) => args.get(i.checked_sub(1)?)?.clone(),
        Binary(op, a, b) => {
            let a = word(a, args)?;
            let b = word(b, args)?;
            match (&a, &b, op) {
                (Lit(x), Lit(y), Op::Add) => Lit(x.wrapping_add(*y)),
                (Lit(x), Lit(y), Op::Sub) => Lit(x.wrapping_sub(*y)),
                _ => Binary(*op, Box::new(a), Box::new(b)),
            }
        }
        _ => return None,
    })
}

fn literal_word(v: &Value) -> Option<i64> {
    if let Lit(n) = v {
        Some(*n)
    } else {
        None
    }
}

fn fold(v: &Value, start: usize, end: usize) -> Option<(i64, i64)> {
    let mut x = v;
    let mut scale = None;
    for i in (start..end).rev() {
        let Binary(Op::Add, prod, next) = x else {
            return None;
        };
        let Binary(Op::Mul, prior, factor) = prod.as_ref() else {
            return None;
        };
        let factor = literal_word(factor)?;
        if **next != Slot(slot(i)) || scale.replace(factor).is_some_and(|y| y != factor) {
            return None;
        }
        x = prior;
    }
    Some((scale?, literal_word(x)?))
}

// An absent argument must have a fixed initial value and be forwarded
// unchanged. The retained calls must then match the remaining registers
// positionally. Ambiguous specializations stay open.
fn specialization(p: &Program, bytes: &[u8], f: usize, initial: &[Value]) -> Option<Option<usize>> {
    let name = &p.functions[f].name;
    if record_signature(bytes, name, true, initial.len())? {
        return Some(None);
    }
    if !record_signature(bytes, name, true, initial.len().checked_sub(1)?)? {
        return None;
    }
    fn forwarded(x: &Value, f: usize, k: usize) -> bool {
        match x {
            Apply(i, xs) if *i == f => xs.get(k) == Some(&Slot(k)),
            Apply(_, xs) | Construct(_, _, xs) => xs.iter().all(|v| forwarded(v, f, k)),
            Branch(_, _, a, b) => forwarded(a, f, k) && forwarded(b, f, k),
            _ => true,
        }
    }
    let Equations::Cases(xs) = p.functions[f].equations.as_ref().ok()? else {
        return None;
    };
    let mut candidates = initial
        .iter()
        .enumerate()
        .filter(|(k, v)| matches!(v, Lit(_)) && xs.iter().all(|x| forwarded(x, f, k + 1)));
    let (k, _) = candidates.next()?;
    candidates.next().is_none().then_some(Some(k))
}

fn terminal(v: &Value, output: usize) -> Option<usize> {
    match v {
        Construct(j, tag, xs) if *j == output && xs.is_empty() => Some(*tag),
        _ => None,
    }
}

impl Handoff {
    pub(super) fn discover(
        p: &Proofs<'_>,
        bytes: &[u8],
        id: usize,
        width: usize,
        guards: &[Guard],
        call: &Value,
    ) -> Option<Self> {
        let Apply(reader, args) = call else {
            return None;
        };
        let q = p.p;
        let k = p.input;
        let Sort::Data(j) = q.functions[p.ids[0]].result else {
            return None;
        };
        let fun = &q.functions[*reader];
        let [data, initial @ ..] = args.as_slice() else {
            return None;
        };
        if width < 2
            || *data != Slot(slot(width))
            || fun.inputs.first() != Some(&Sort::Data(k))
            || fun.result != Sort::Data(j)
            || initial.is_empty()
            || !fun.inputs[1..].iter().all(|s| *s == Sort::Word)
        {
            return None;
        }
        let erased = specialization(q, bytes, *reader, initial)?;
        let mut pair = vec![cell(k, p.push, 0, Slot(2)), cell(k, p.push, 1, Slot(3))];
        let v = reduce(q, arm(q, p.ids[0], &mut pair)?, &pair, &p.ids, &mut 128)?;
        let Branch(Compare::Eq, test, yes, _) = v else {
            return None;
        };
        let [Slot(1), Lit(first)] = *test else {
            return None;
        };
        if *yes != Apply(p.ids[id], vec![pair[1].clone()]) {
            return None;
        }
        let mut tested = BTreeSet::from([0]);
        if guards.iter().any(|g| !tested.insert(g.word)) {
            return None;
        }
        let mut prefix = guards.to_vec();
        prefix.push(Guard {
            word: 0,
            equal: true,
            value: first,
        });
        let mut flags = initial.iter().enumerate().filter(|(_, v)| **v == Slot(1));
        let flag = flags
            .next()
            .map(|(n, _)| n)
            .filter(|_| flags.next().is_none());
        let mut state = initial.to_vec();
        for v in &mut state {
            if let Slot(index) = v {
                *v = Lit(prefix
                    .iter()
                    .find(|g| g.equal && slot(g.word) == *index)?
                    .value);
            }
            literal_word(v)?;
        }
        let Equations::Cases(arms) = fun.equations.as_ref().ok()? else {
            return None;
        };
        let mut states = vec![];
        let mut decision = None;
        // The bound controls proof discovery only, never the suffix length.
        for i in width..16 {
            let mut env = state.clone();
            env.push(Slot(slot(i)));
            states.push(state);
            let mut term = arms.get(p.push)?;
            while let Branch(op, ab, a, b) = term {
                let x = word(&ab[0], &env)?;
                let y = word(&ab[1], &env)?;
                let yes = match (&x, &y) {
                    (Lit(x), Lit(y)) => match op {
                        Compare::Eq => x == y,
                        Compare::Ne => x != y,
                        Compare::Lt => x < y,
                        Compare::Gt => x > y,
                        Compare::Le => x <= y,
                        Compare::Ge => x >= y,
                    },
                    (_, Lit(n)) if *op == Compare::Eq && decision.is_none() => {
                        let (scale, seed) = fold(&x, width, i + 1)?;
                        decision = Some((scale, seed, *n));
                        true
                    }
                    _ => return None,
                };
                term = if yes { a } else { b };
            }
            let Apply(next, args) = term else {
                return None;
            };
            if args.first() != Some(&Slot(env.len() + 1)) {
                return None;
            }
            state = args[1..]
                .iter()
                .map(|x| word(x, &env))
                .collect::<Option<_>>()?;
            if *next == *reader && state.len() == initial.len() && decision.is_none() {
                continue;
            }
            let (scale, seed, value) = decision?;
            let [Lit(initial)] = state.as_slice() else {
                return None;
            };
            let terminal_reader = &q.functions[*next];
            if terminal_reader.inputs != [Sort::Data(k), Sort::Word]
                || terminal_reader.result != Sort::Data(j)
                || !record_signature(bytes, &terminal_reader.name, true, 1)?
            {
                return None;
            }
            let Equations::Cases(arms) = terminal_reader.equations.as_ref().ok()? else {
                return None;
            };
            let stop = terminal(arms.get(p.end)?, j)?;
            let Branch(Compare::Eq, ab, a, b) = arms.get(p.push)? else {
                return None;
            };
            let [Slot(1), Lit(zero)] = **ab else {
                return None;
            };
            let limit = terminal(a, j)?;
            let Apply(recur, args) = b.as_ref() else {
                return None;
            };
            let [Slot(3), delta] = args.as_slice() else {
                return None;
            };
            if *recur != *next {
                return None;
            }
            let update = word(delta, &[Slot(1)])?;
            return Some(Self {
                prefix,
                flag,
                start: width,
                reader: *reader,
                states,
                erased,
                scale,
                seed,
                value,
                suffix: *next,
                initial: *initial,
                stop,
                limit,
                zero,
                update,
            });
        }
        None
    }
}

// The recursive worker can return any of the terminal constructors
// below. Thread the shape together with the execution, so each caller
// must discharge its own copier for the actual returned constructor.
impl Handoff {
    fn copy(&self, p: &mut Proofs<'_>, id: usize, proof: &str) -> String {
        let stop = p.terminal(id, self.stop);
        let limit = p.terminal(id, self.limit);
        format!("(by rcases {proof} with h|h <;> rw [h]; exact {stop}; exact {limit})")
    }

    fn tail(&self, p: &mut Proofs<'_>, id: usize, k: usize, j: usize) -> Option<String> {
        let f = self.suffix;
        let (e, m) = (p.end, p.push);
        let done = self.stop;
        let limit = self.limit;
        let zero = term(&Lit(self.zero));
        let update = term(&self.update);
        let base = p.terminal(id, done);
        let finish = p.terminal(id, limit);
        let prior = self.copy(p, id, "shape");
        let step = |p: &mut Proofs<'_>, cell: bool, expect: String| -> Option<String> {
            let tag = if cell { m } else { e };
            let plan =
                format!("ParserResult.read artifactBytes group {id} (some ({tag},{cell})) none");
            let regs = if cell { "[a,0,x1]" } else { "[0,0,x1]" };
            action(p, &plan, regs, &expect, "")
        };
        let empty = step(p, false, format!("some ([],.make {done} [] none)"))?;
        let more=step(p,true,format!("(if x1 = {zero} then some ([],.make {limit} [] none) else some ([⟨{id},[1],[{update}]⟩],.pass 3))"))?;
        let execute=format!("ParserResult.execute (t := t{id}) (.more {m} a (Input.image t)) (.opaqueRef (Input.image t)) rfl ⟨rfl,Or.inr rfl⟩ rfl route");
        Some(format!("
theorem suffixRun (xs : D{k}) (x1 : BitVec 64) :
    ParserResult.Executes artifactBytes group {id} [Input.image xs] [x1] (Output.image (f{f} xs x1)) ∧
    (f{f} xs x1 = D{j}.c{done} ∨ f{f} xs x1 = D{j}.c{limit}) := by
  induction xs generalizing x1 with
  | c{e} =>
    {empty}
    exact ⟨ParserResult.execute (t := t{id}) (.stop {e}) (.opaqueRef (.word 0)) rfl ⟨rfl,Or.inl rfl⟩ rfl route (.done rfl) {base}, Or.inl rfl⟩
  | c{m} a t ih =>
    {more}
    have unfoldStep : f{f} (.c{m} a t) x1 =
        (if x1 = {zero} then D{j}.c{limit} else f{f} t {update}) := rfl
    rw [unfoldStep]
    by_cases selected : x1 = {zero}
    · rw [ite_eq_left selected] at route ⊢
      exact ⟨{execute} (.done rfl) {finish}, Or.inr rfl⟩
    · rw [ite_eq_right selected] at route ⊢
      obtain ⟨run,shape⟩ := ih {update}
      exact ⟨{execute} (.call (args := [Input.image t]) rfl run (.done rfl)) {prior},shape⟩
"))
    }
}

// Abstract the varying counter and accumulator across the projected
// transitions. Every other ABI word has to be invariant. The generated
// lemma proves the actual decoded update for all words below the bound.
struct Advance {
    count: usize,
    acc: usize,
    bound: i64,
}

impl Handoff {
    fn advance(&self) -> Option<Advance> {
        let initial = self.states.first()?;
        let next = self.states.get(1)?;
        let count = next.iter().enumerate().position(
            |(i, v)| matches!((&initial[i],v), (Lit(a),Lit(b)) if a.checked_add(1) == Some(*b)),
        )?;
        let acc = next.iter().position(|v| matches!(v, Binary(..)))?;
        if [Some(count), Some(acc)].contains(&self.erased) {
            return None;
        }
        let bound = literal_word(self.states.last()?.get(count)?)?;
        for (i, pair) in self.states.windows(2).enumerate() {
            let mut updated = pair[0].clone();
            let n = literal_word(&updated[count])?;
            if n >= bound {
                return None;
            }
            updated[count] = Lit(n + 1);
            let prod = Binary(
                Op::Mul,
                Box::new(updated[acc].clone()),
                Box::new(Lit(self.scale)),
            );
            updated[acc] = Binary(
                Op::Add,
                Box::new(prod),
                Box::new(Slot(slot(self.start + i))),
            );
            if updated != pair[1] {
                return None;
            }
        }
        Some(Advance { count, acc, bound })
    }
}

impl Handoff {
    pub(super) fn emit(
        &self,
        p: &mut Proofs<'_>,
        id: usize,
        root: &str,
        num: usize,
    ) -> Option<(String, Json)> {
        if p.ids.contains(&self.reader)
            || p.ids.contains(&self.suffix)
            || self.reader == self.suffix
        {
            return None;
        }
        let r = p.ids.len();
        let s = r + 1;
        p.ids.extend([self.reader, self.suffix]);
        if let Some(i) = self.erased {
            p.erased.insert(r, i);
        }
        let k = p.input;
        let Sort::Data(j) = p.p.functions[self.reader].result else {
            return None;
        };
        let mut out = self.tail(p, s, k, j)?;
        let f = p.ids[0];
        let name = format!("{root}_prefix{num}");
        let len = self.start + self.states.len();
        let vars = (0..len).map(|n| term(&Slot(slot(n)))).collect::<Vec<_>>();
        let mut bind = format!("({} : BitVec 64) (tail : D{k})", vars.join(" "));
        let mut intro = format!("{} tail", vars.join(" "));
        let mut specialize = String::new();
        let mut nonzero = String::new();
        let mut source = String::new();
        let mut tests = vec![];
        let mut words = vars.clone();
        for (n, g) in self.prefix.iter().enumerate() {
            write!(bind, " (h{n} : {})", g.condition()).unwrap();
            write!(intro, " h{n}").unwrap();
            tests.push(json!({"word":g.word,"equal":g.equal,"value":g.value}));
            let w = &vars[g.word];
            if g.equal {
                write!(specialize, "\n    subst {w}").unwrap();
                words[g.word] = term(&Lit(g.value));
            } else {
                write!(nonzero, ", h{n}").unwrap();
                write!(
                    source,
                    "\n      change (if {w} = {} then _ else _) = _\n      rw [ite_eq_right h{n}]",
                    term(&Lit(g.value))
                )
                .unwrap();
            }
        }
        let mut fold = term(&Lit(self.seed));
        for x in &words[self.start..] {
            fold = format!("(({fold} * {}) + {x})", term(&Lit(self.scale)));
        }
        write!(bind, " (selected : {fold} = {})", term(&Lit(self.value))).unwrap();
        let m = p.push;
        let tape = |vs: &[String]| {
            vs.iter()
                .rev()
                .fold(String::from("tail"), |t, w| format!("(D{k}.c{m} {w} {t})"))
        };
        let input = tape(&vars);
        let concrete = tape(&words);
        let finish = self.suffix;
        let initial = term(&Lit(self.initial));
        let result = format!("(f{finish} tail {initial})");
        let image = format!("(Output.image {result})");
        let pins = |xs: &[Value]| {
            xs.iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != self.erased)
                .map(|(_, v)| term(v))
                .collect::<Vec<_>>()
        };
        let cell = format!("(some ({m},true))");
        let plan = format!("ParserResult.read artifactBytes group {r} {cell} none");
        let Advance { count, acc, bound } = self.advance()?;
        let mut before = self.states[0].clone();
        before[count] = Slot(1);
        before[acc] = Slot(2);
        let mut after = before.clone();
        after[count] = Binary(Op::Add, Box::new(Slot(1)), Box::new(Lit(1)));
        let prod = Binary(Op::Mul, Box::new(Slot(2)), Box::new(Lit(self.scale)));
        after[acc] = Binary(Op::Add, Box::new(prod), Box::new(Slot(0)));
        let regs = lean_list(&[vec!["x0".into(), "0".into()], pins(&before)].concat());
        let ws = lean_list(&pins(&after));
        let proof = path_proof(p, &plan, "")?;
        writeln!(
            out,
            "
theorem advance (x0 x1 x2 : BitVec 64) (h : x1.toInt < {bound}) :
    ParserResult.eval {regs} ({plan}) = some ([⟨{r},[1],{ws}⟩], .pass 3) := by
{proof}"
        )
        .unwrap();
        writeln!(
            out,
            "
theorem _root_.{name} : ∀ (fuel : D{k}) {bind}, ParserResult.Runs artifactBytes group
    (Input.image fuel) (Input.image {input}) (Output.image (f{f} fuel {input})) := by
  intro fuel {intro} selected
  cases fuel with
  | c{} => exact {root} _ _ (by trivial)
  | c{m} x0 x2 =>{specialize}
    have answer : f{f} (.c{m} x0 x2) {concrete} = {result} := by{source}
      change (if {fold} = {} then _ else _) = _
      rw [ite_eq_left selected]
      all_goals rfl
    rw [answer]
    try simp only [BitVec.add_comm, BitVec.zero_mul] at selected
    obtain ⟨run{len}, shape⟩ := suffixRun tail {initial}",
            p.end,
            term(&Lit(self.value))
        )
        .unwrap();
        let mut args = format!("[{initial}]");
        let copy = self.copy(p, r, "shape");
        for (n, state) in self.states.iter().enumerate().rev() {
            let start = self.start + n;
            let word = &words[start];
            let rest = tape(&words[start + 1..]);
            let actual = pins(state);
            let route = if n + 1 == self.states.len() {
                let regs = lean_list(&[vec![word.clone(), "0".into()], actual.clone()].concat());
                let expect = format!("some ([⟨{s},[1],{args}⟩], .pass 3)");
                action(p, &plan, &regs, &expect, ", selected")?
            } else {
                format!(
                    "have route := advance {word} {} {} (by decide)",
                    term(&state[count]),
                    term(&state[acc])
                )
            };
            let ws = lean_list(&actual);
            let data = tape(&words[start..]);
            writeln!(out,"    {route}
    have run{start} : ParserResult.Executes artifactBytes group {r} [Input.image {data}] {ws} {image} :=
      ParserResult.execute (t := t{r}) (.more {m} {word} (Input.image {rest})) (.opaqueRef (Input.image {rest})) rfl
        ⟨rfl,Or.inr rfl⟩ rfl route (.call (args := [Input.image {rest}]) rfl run{} (.done rfl)) {copy}",start+1).unwrap();
            args = ws;
        }
        let prefix = self.start;
        let mut focuses = (0..prefix)
            .map(|i| {
                format!(
                    "(.more {m} {} (Input.image {}))",
                    words[i],
                    tape(&words[i + 1..])
                )
            })
            .collect::<Vec<_>>();
        let rest = tape(&words[prefix..]);
        focuses.push(format!("(.opaqueRef (Input.image {rest}))"));
        let mut shapes = vec![cell.clone(); prefix - 2];
        shapes.push("none".into());
        let chain = shapes
            .iter()
            .fold("trivial".to_owned(), |s, _| format!("⟨rfl,{s}⟩"));
        let plan = format!(
            "ParserResult.readPrefix artifactBytes group {id} {cell} {cell} {}",
            lean_list(&shapes)
        );
        let mut fields = words[..prefix].to_vec();
        fields.push("0".into());
        let expect = format!(
            "some ([⟨{r},[{}],{args}⟩], .pass {})",
            prefix + 1,
            prefix + 2
        );
        let route = action(p, &plan, &lean_list(&fields), &expect, &nonzero)?;
        let save = self.copy(p, id, "shape");
        let x = &focuses[0];
        let y = &focuses[1];
        let extra = lean_list(&focuses[2..]);
        let a = &words[0];
        let root_plan = format!("ParserResult.read artifactBytes group 0 {cell} {cell}");
        let root_step = action(
            p,
            &root_plan,
            &format!("[x0,{a}]"),
            &format!("some ([⟨{id},[1],[]⟩], .pass 3)"),
            "",
        )?;
        let final_copy = self.copy(p, 0, "shape");
        writeln!(out,"    {route}
    have consumed : ParserResult.Executes artifactBytes group {id} [Input.image {concrete}] [] {image} :=
      ParserResult.executePrefix (t := t{id}) {x} {y} {extra} rfl ⟨rfl,Or.inr rfl⟩ {chain} rfl route
        (.call (args := [Input.image {rest}]) rfl run{prefix} (.done rfl)) {save}
    {root_step}
    exact ParserResult.execute (t := t0) (.more {m} x0 (Input.image x2)) {x} rfl rfl rfl route
      (.call (args := [Input.image {concrete}]) rfl consumed (.done rfl)) {final_copy}").unwrap();
        let row = json!({"parser_execution":name,"scope":"worker","cells":len,"closed":false,"guards":tests,
        "fold":{"start":prefix,"scale":self.scale,"seed":self.seed,"value":self.value},
        });
        Some((out, row))
    }
}
