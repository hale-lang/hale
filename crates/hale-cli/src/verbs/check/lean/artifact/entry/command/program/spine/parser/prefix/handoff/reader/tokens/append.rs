//! Summarize chains of projected row constructors and conditionally
//! selected spans. Only direct calls in the retained module are supplied
//! as candidates to the checker. The kernel computes each actual width.
use super::*;

fn body(p: &Program, i: usize) -> Option<&Value> {
    let Equations::Return(v) = p.functions.get(i)?.equations.as_ref().ok()? else {
        return None;
    };
    Some(v)
}

struct Chain<'a> {
    p: &'a Program,
    family: usize,
    tag: Option<usize>,
    spans: Vec<(usize, usize)>,
}

impl Chain<'_> {
    fn span(&mut self, i: usize) -> Option<usize> {
        if let Some((_, n)) = self.spans.iter().find(|(f, _)| *f == i) {
            return (*n != 0).then_some(*n);
        }
        let f = self.p.functions.get(i)?;
        if f.inputs != [Sort::Word, Sort::Data(self.family)] || f.result != Sort::Data(self.family)
        {
            return None;
        }
        self.spans.push((i, 0));
        let mut term = body(self.p, i)?;
        let mut n: usize = 0;
        loop {
            let (d, tail, width) = match term {
                Construct(k, tag, args) if *k == self.family => {
                    if self.tag.replace(*tag).is_some_and(|old| old != *tag) {
                        return None;
                    }
                    let [d, t] = args.as_slice() else { return None };
                    (d, t, 1)
                }
                Apply(g, args) => {
                    let [d, t] = args.as_slice() else { return None };
                    (d, t, self.span(*g)?)
                }
                Slot(1) => break,
                _ => return None,
            };
            if *d != Slot(0) {
                return None;
            }
            term = tail;
            n = n.checked_add(width)?;
        }
        if n == 0 {
            return None;
        }
        self.spans.retain(|(f, _)| *f != i);
        self.spans.push((i, n));
        Some(n)
    }

    fn conditional(&mut self, f: usize) -> Option<(i64, usize)> {
        let Branch(Compare::Eq, ab, a, b) = body(self.p, f)? else {
            return None;
        };
        let [Binary(Op::BitAnd, x, m), Lit(0)] = ab.as_ref() else {
            return None;
        };
        let Apply(g, vs) = b.as_ref() else {
            return None;
        };
        if **x != Slot(0) || **a != Slot(2) || vs != &[Slot(1), Slot(2)] {
            return None;
        }
        Some((literal_word(m)?, self.span(*g)?))
    }
}

pub(super) fn emit(out: &mut String, p: &Program, bytes: &[u8], j: usize, f: usize) -> Option<()> {
    let mut chain = Chain {
        p,
        family: j,
        tag: None,
        spans: vec![],
    };
    let mut layers = vec![];
    let mut term_ = body(p, f)?;
    while let Apply(g, args) = term_ {
        let [Slot(0), Slot(1), inner] = args.as_slice() else {
            return None;
        };
        let (mask, n) = chain.conditional(*g)?;
        layers.push((*g, mask as u64, n));
        term_ = inner;
    }
    if *term_ != Slot(2) || layers.is_empty() || !candidate(bytes, &p.functions[f].name) {
        return None;
    }
    let tag = chain.tag?;
    let names = chain
        .spans
        .iter()
        .map(|(i, _)| &p.functions[*i].name)
        .filter(|s| candidate(bytes, s))
        .map(|s| lean_list(s.as_bytes()))
        .collect::<Vec<_>>();
    let name = lean_list(p.functions[f].name.as_bytes());
    let spans = lean_list(&names);
    let mut steps = vec![];
    let mut rewrites = vec![];
    for (i, mask, n) in layers.into_iter().rev() {
        steps.push(format!("(⟨8,.band (.arg 0) (.lit {mask}),.lit 0,.eq⟩,{n})"));
        if rewrites.contains(&format!("← layer{i}")) {
            continue;
        }
        rewrites.push(format!("← layer{i}"));
        writeln!(
            out,
            "
private theorem layer{i} (n d : BitVec 64) (x : D{j}) :
    Output.image (f{i} n d x) =
      Append.rows {tag} d (Output.image x) (if n &&& {mask}#64 = 0#64 then 0 else {n}) := by
  unfold f{i}
  split <;> rfl"
        )
        .ok()?;
    }
    let steps = lean_list(&steps);
    let rewrites = rewrites.join(", ");
    writeln!(out,"
def appender := (ParserResult.index artifactBytes {name}).getD 0
def spanNames : List (List Nat) := {spans}
def stages : Append.Steps := {steps}

private theorem checked :
    ParserResult.index artifactBytes {name} = some appender ∧
    Append.read artifactBytes t0.entry appender {tag} spanNames = some stages := by decide +kernel

private theorem repeatCopy (d : BitVec 64) (x : D{j}) (k : Nat) :
    ParserResult.Copied artifactBytes t0.entry (Append.rows {tag} d (Output.image x) k) := by
  have image : ∃ y : D{j}, Append.rows {tag} d (Output.image x) k = Output.image y := by
    induction k with
    | zero => exact ⟨x,rfl⟩
    | succ k ih =>
      obtain ⟨y,h⟩ := ih
      exact ⟨.c{tag} d y, by rw [Append.rows,h]; rfl⟩
  obtain ⟨y,h⟩ := image
  rw [h]
  exact .mixed (copyReader y)

theorem appendRun (n d : BitVec 64) (x : D{j}) :
    ParserResult.Executes artifactBytes group (group.targets.length + appender) [Output.image x] [n,d]
      (Output.image (f{f} n d x)) := by
  have eq : Append.rows {tag} d (Output.image x) (Append.count n d stages) = Output.image (f{f} n d x) := by
    simp (config := {{decide := true, ground := true}}) only [stages, Append.count, HaleTrace.Test.holds,
      HaleTrace.Term.eval, HaleTrace.Rel.test, environment, HaleTrace.mask, List.getElem?_cons_zero,
      Option.getD_some, beq_iff_eq, BitVec.and_allOnes, Nat.add_zero, Append.rows_add,
      show ∀ a : BitVec 64, a &&& (18446744073709551615#64) = a from fun _ => BitVec.and_allOnes, {rewrites}]
    <;> rfl
  rw [← eq]
  exact ParserResult.Executes.append (g := group) checked.2 (repeatCopy d x)").ok()
}
