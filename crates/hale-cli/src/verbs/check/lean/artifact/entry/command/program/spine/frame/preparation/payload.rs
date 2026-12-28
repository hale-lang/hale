//! Induct over a retained right fold. The finite state is just the
//! constructor and its literal fields. All other words and the nested
//! spine remain arbitrary. Every transition needs a linked plan equality.
use super::*;

#[derive(PartialEq)]
struct Shape {
    tag: usize,
    literals: Vec<Option<i64>>,
}

impl Shape {
    fn new(tag: usize, fields: &[Value]) -> Self {
        Self {
            tag,
            literals: fields
                .iter()
                .map(|x| match x {
                    Lit(v) => Some(*v),
                    _ => None,
                })
                .collect(),
        }
    }

    // Reuse the literal that selected this transition in any output
    // fields as well. Slot zero is the entire constructor, never a word.
    fn word(&self, v: &Value) -> Option<Value> {
        match v {
            Lit(_) | Slot(1 | 2) => Some(v.clone()),
            Slot(i) => Some(
                self.literals
                    .get(i.checked_sub(3)?)?
                    .map_or_else(|| v.clone(), Lit),
            ),
            Binary(op, x, y) => Some(Binary(
                *op,
                Box::new(self.word(x)?),
                Box::new(self.word(y)?),
            )),
            _ => None,
        }
    }

    fn select<'a>(&self, mut v: &'a Value) -> Option<&'a Value> {
        while let Branch(Compare::Eq, test, yes, no) = v {
            let [Slot(i), Lit(k)] = &**test else {
                return None;
            };
            v = if self.literals.get(i.checked_sub(3)?)?.as_ref()? == k {
                yes
            } else {
                no
            };
        }
        Some(v)
    }
}

// A nested image is either a fresh terminal or one new node on the
// previous image. A retained two-argument constructor must put both
// arguments in their declared positions.
fn child(
    ir: &Program,
    v: &Value,
    input: usize,
    previous: Option<usize>,
    empty: usize,
    tag: usize,
) -> Option<(String, String)> {
    match v {
        Construct(f, t, fs) if *f == input && *t == empty && fs.is_empty() => {
            Some((format!("⟨{empty},[]⟩"), format!("D{input}.c{empty}")))
        }
        Apply(i, args) => {
            let f = &ir.functions[*i];
            let Equations::Return(Construct(family, t, fields)) = f.equations.as_ref().ok()? else {
                return None;
            };
            let tail = previous?;
            if *family != input
                || *t != tag
                || fields != &[Slot(0), Slot(1)]
                || args != &[Slot(1), Slot(tail)]
            {
                return None;
            }
            Some((
                format!("⟨{tag},[some x1,none]⟩"),
                format!("D{input}.c{tag} x1 x{tail}"),
            ))
        }
        _ => None,
    }
}

pub(super) fn emit(
    ir: &Program,
    header: usize,
    worker: usize,
    input: usize,
    output: usize,
    tags: (usize, usize, usize),
    phase: &str,
    words: &str,
    root: &str,
    requests: &[String],
) -> Option<String> {
    let (empty, tag, end) = tags;
    // Compare each copy-aware plan to the already checked request.
    // Expanding both module reads in one decision is unnecessarily costly.
    let replay = |read: String| {
        let slot = requests.iter().position(|p| p == &read)?;
        Some(format!(
            "have h := congrArg (fun ps : List Plan => ps[{slot}]?.getD .reject) knownStages0
    simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at h
    refine Eq.trans ?_ h.symm
    decide +kernel"
        ))
    };
    let outer = replay(format!(
        "Preparation.read artifactBytes Selector.entry symbol {words} {tag}"
    ))?;
    let inner = replay(format!(
        "Preparation.toward artifactBytes Selector.entry symbol callee {phase} {tag}"
    ))?;
    let f = &ir.functions[worker];
    let Equations::Cases(arms) = f.equations.as_ref().ok()? else {
        return None;
    };
    let Apply(combine, args) = &arms[tag] else {
        return None;
    };
    if f.inputs != [Sort::Data(input), Sort::Word]
        || f.result != Sort::Data(output)
        || args != &[Apply(worker, vec![Slot(3), Slot(1)]), Slot(2), Slot(1)]
    {
        return None;
    }
    let g = &ir.functions[*combine];
    let Equations::Cases(branches) = g.equations.as_ref().ok()? else {
        return None;
    };
    if g.inputs != [Sort::Data(output), Sort::Word, Sort::Word] || g.result != f.result {
        return None;
    }
    let image = if input == output {
        "Delivery.image".to_owned()
    } else {
        format!("Delivery.Family{input}.image")
    };
    let mut shapes = vec![Shape::new(end, &[])];
    let mut plans = Vec::new();
    let mut constructors = String::new();
    let mut proofs = String::new();
    let mut cases = String::new();
    let mut i = 0;
    while i < shapes.len() {
        let state = &shapes[i];
        let k = state.tag;
        let fields = &ir.families[output].variants[k].1;
        let mut bind = String::new();
        let mut xs = String::new();
        let mut pattern = String::new();
        let mut values = Vec::new();
        let mut old = None;
        for (j, ty) in fields.iter().enumerate() {
            let index = j + 3;
            let value = if let Some(n) = state.literals[j] {
                Lit(n)
            } else {
                let sort = match ty {
                    Sort::Word => "BitVec 64".to_owned(),
                    Sort::Data(f) if *f == input && old.is_none() => {
                        old = Some(index);
                        format!("D{input}")
                    }
                    _ => return None,
                };
                write!(bind, " (x{index} : {sort})").unwrap();
                write!(pattern, " x{index}").unwrap();
                Slot(index)
            };
            write!(xs, " {}", term(&value)).unwrap();
            values.push((*ty == Sort::Word).then_some(value));
        }
        writeln!(constructors, "  | s{i}{bind} : Reachable (.c{k}{xs})").unwrap();
        let prior = row(k, &values);
        if i >= machine::STAGES_PER_PROOF {
            return None;
        }
        let plan = format!("Preparation.foldStep artifactBytes Selector.entry callee {tag} {k}");
        let slot = plans.iter().position(|p| p == &plan).unwrap_or_else(|| {
            plans.push(plan.clone());
            plans.len() - 1
        });
        let Construct(family, t, vs) = state.select(&branches[k])? else {
            return None;
        };
        if *family != output {
            return None;
        }
        let mut nested = None;
        let mut words_out = Vec::new();
        for (ty, v) in ir.families[output].variants[*t].1.iter().zip(vs) {
            match ty {
                Sort::Word => words_out.push(Some(state.word(v)?)),
                Sort::Data(f) if *f == input && nested.is_none() => {
                    nested = Some(child(ir, v, input, old, empty, tag)?);
                    words_out.push(None);
                }
                _ => return None,
            }
        }
        let next = Shape::new(*t, vs);
        let witness = " _".repeat(next.literals.iter().filter(|v| v.is_none()).count());
        let j = shapes.iter().position(|s| s == &next).unwrap_or_else(|| {
            shapes.push(next);
            shapes.len() - 1
        });
        let head = row(*t, &words_out);
        let (more, copy) = match nested {
            Some((tail, x)) => (format!("[{tail}]"), format!("fun _ => copyNested ({x})")),
            None => ("[]".to_owned(), "by intro h; cases h".to_owned()),
        };
        let (before, live) = match old {
            Some(a) => (format!("({image} x{a})"), "by intro h; cases h"),
            None => ("(.word 0)".to_owned(), "fun _ => rfl"),
        };
        writeln!(
            proofs,
            "theorem transition{i} (x1 x2 : BitVec 64){bind} :
    Payload.evaluate (x1 :: x2 :: (Row.words {prior})) ({plan}) =
      some ({head} :: {more}) := by
  have h := congrArg (fun ps : List Plan => ps[{slot}]?.getD .reject) knownStages0
  generalize hm : artifactBytes = b at h ⊢
  clear hm
  as_aux_lemma =>
    simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at h
    rw [h]
    clear h
    try rw [Payload.masked]
    simp only [Payload.evaluate, HaleTrace.Test.holds, HaleTrace.Rel.test, HaleTrace.Term.eval,
      environment, Row.words, List.map_cons, List.map_nil, Option.getD_some, Option.getD_none,
      List.getElem?_cons_zero, List.getElem?_cons_succ]
    try simp +decide only [ite_true, ite_false]
    rfl"
        )
        .unwrap();
        writeln!(
            cases,
            "    | s{i}{pattern} =>
      exact ⟨.s{j}{witness}, .step {tag} x1 {prior} {before} {head} {more} rfl rfl
        ({live}) ih (transition{i} x1 x2{pattern}) ({copy})⟩"
        )
        .unwrap();
        i += 1;
    }
    let mut out = format!(
        "namespace PayloadProof
inductive Reachable : D{output} → Prop where
{constructors}
theorem copyNested (xs : D{input}) :
    Runs artifactBytes Selector.entry .copy ({image} xs)
      ({image} xs) := by
  rw [Selector.sameChild]
  exact {root}_select_copy xs
"
    );
    machine::known_stages(&mut out, &plans);
    writeln!(
        out,
        "{proofs}
theorem fold (xs : D{input}) (x2 : BitVec 64) :
    Reachable (f{worker} xs x2) ∧
    Preparation.Folds artifactBytes Selector.entry callee x2 (Pair.Input.image xs)
      (Delivery.image (f{worker} xs x2)) := by
  induction xs with
  | c{empty} => exact ⟨.s0, .empty {empty} {end} rfl (by decide +kernel)⟩
  | c{tag} x1 xs ih =>
    obtain ⟨state,ih⟩ := ih
    rw [f{worker}]
    generalize f{worker} xs x2 = y at state ih ⊢
    cases state with
{cases}
end PayloadProof

theorem complete (x0 : D{input}) :
    Preparation.Returns artifactBytes Selector.entry symbol {words} (Pair.Input.image x0)
      (Delivery.image (f{header} x0 {words})) := by
  rcases checked x0 with done | ⟨t,n,sent,_,result⟩
  · exact done
  rw [result]
  refine Preparation.close {tag} {phase} sent (PayloadProof.fold t n).2 ?_ ?_ ?_ ?_
  · intro j h
    match j with
    | 0 => revert h; decide
    | 1 => revert h; decide
    | _+2 => cases h
  · intro x a d call
    rw [step{tag}] at call
    split at call <;> cases call <;> rfl
  · {outer}
  · {inner}"
    )
    .unwrap();
    Some(out)
}
