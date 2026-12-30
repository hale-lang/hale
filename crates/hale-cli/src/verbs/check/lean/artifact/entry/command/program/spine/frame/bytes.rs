//! Lift a guarded parser prefix through the actual selection and
//! expansion. No tape variables or reachability hypotheses are left
//! on these specializations. They do not change the binding domain.
mod literals;
mod masks;
mod selection;
#[cfg(test)]
mod tests;
mod tokens;
use super::super::parser::reduce;
use super::*;
use std::ops::Range;
use Value::*;

struct List {
    family: usize,
    cell: usize,
    empty: usize,
}

impl List {
    fn new(ir: &Program, family: usize) -> Option<Self> {
        let vs = &ir.families[family].variants;
        if vs.len() != 2 {
            return None;
        }
        Some(Self {
            family,
            cell: vs
                .iter()
                .position(|(_, fs)| fs == &[Sort::Word, Sort::Data(family)])?,
            empty: vs.iter().position(|(_, fs)| fs.is_empty())?,
        })
    }
    fn cons(&self, x: Value, t: Value) -> Value {
        Construct(self.family, self.cell, vec![x, t])
    }
    fn nil(&self) -> Value {
        Construct(self.family, self.empty, vec![])
    }
    fn prepend(&self, words: Range<usize>, tail: String) -> String {
        words.rev().fold(tail, |t, j| {
            format!("(D{}.c{} x{j} {t})", self.family, self.cell)
        })
    }
}

fn vars(range: Range<usize>) -> String {
    range.map(|i| format!("x{i}")).collect::<Vec<_>>().join(" ")
}

fn conditions(key: &str, tests: &[String]) -> String {
    tests
        .iter()
        .enumerate()
        .map(|(i, t)| format!("\n    ({key}{i} : {t})"))
        .collect()
}

struct Expansion {
    writer: usize,
    input: List,
    tape: List,
    words: Vec<Value>,
}

impl Expansion {
    fn project(ir: &Program, writer: usize) -> Option<Self> {
        let f = &ir.functions[writer];
        let ([Sort::Data(k)], Sort::Data(j), Equations::Cases(arms)) =
            (f.inputs.as_slice(), f.result, f.equations.as_ref().ok()?)
        else {
            return None;
        };
        let (input, tape) = (List::new(ir, *k)?, List::new(ir, j)?);
        if arms[input.empty] != tape.nil() {
            return None;
        }
        let body = reduce(
            ir,
            &arms[input.cell],
            &[Slot(0), Slot(1), Slot(2)],
            &[writer],
            &mut 512,
        )?;
        let mut words = vec![];
        let mut rest = &body;
        while let Construct(f, tag, fields) = rest {
            let [word, next] = fields.as_slice() else {
                return None;
            };
            if *f != j || *tag != tape.cell {
                return None;
            }
            words.push(word.clone());
            rest = next;
        }
        if words.is_empty() || rest != &Apply(writer, vec![Slot(2)]) {
            return None;
        }
        Some(Self {
            writer,
            input,
            tape,
            words,
        })
    }

    // Stop in the middle of the last expansion. Its remaining cells
    // precede the recursive result, even on a one-word payload.
    fn expand(&self, ir: &Program, bytes: Range<usize>) -> Option<Vec<String>> {
        let mut cells = vec![];
        for i in bytes {
            for word in &self.words {
                cells.push(term(&reduce(ir, word, &[Slot(0), Slot(i)], &[], &mut 32)?));
            }
        }
        Some(cells)
    }

    fn exclude(&self, name: &str, n: usize) -> Option<String> {
        if n == 0 || n >= self.words.len() {
            return None;
        }
        let k = self.input.family;
        let w = self.writer;
        let args = vars(0..n);
        let tape = self.tape.prepend(0..n, term(&self.tape.nil()));
        Some(format!(
            "
theorem _root_.{name} (payload : D{k}) ({args} : BitVec 64) :
    f{w} payload ≠ {tape} := by
  intro h
  cases payload <;> cases h
"
        ))
    }
}

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    parser: &Json,
    frame: &Json,
    root: &str,
) -> Option<Json> {
    let writer = frame["writer"]["function"].as_u64()? as usize;
    let projection = Expansion::project(ir, writer)?;
    if parser["input"] != projection.tape.family || parser["cell"] != projection.tape.cell {
        return None;
    }
    let selection = frame["guarded_return"]
        .get("complete")
        .and_then(|_| selection::discover(ir, frame, &projection.input));
    let mut proofs = vec![];
    let mut used = false;
    for (i, path) in parser["prefixes"].as_array()?.iter().enumerate() {
        let n = path["cells"].as_u64()? as usize;
        let name = format!("{root}_prefix{i}");
        if path["closed"] == true {
            let excluded = format!("{name}_excluded");
            if let Some(proof) = projection.exclude(&excluded, n) {
                out.push_str(&proof);
                proofs.push(excluded);
            }
        } else if let Some(sel) = &selection {
            if let Some(proof) = lift(ir, &projection, sel, frame, path, &name) {
                if !used {
                    out.push_str(&sel.proof);
                    used = true;
                }
                out.push_str(&proof);
                proofs.push(format!("{name}_bytes"));
                if let Some((proof, tokens)) =
                    literals::emit(ir, &projection, sel, parser, path, &name)
                {
                    out.push_str(&proof);
                    proofs.push(format!("{name}_literals"));
                    if let Some(extra) = tokens {
                        out.push_str(&extra);
                        proofs.push(format!("{name}_tokens"));
                    }
                }
            }
        }
    }
    (!proofs.is_empty()).then(|| json!(proofs))
}

fn lift(
    ir: &Program,
    exp: &Expansion,
    sel: &selection::Selection,
    frame: &Json,
    path: &Json,
    name: &str,
) -> Option<String> {
    let n = path["cells"].as_u64()? as usize;
    let first = sel.suffix + 2;
    let end = first + n.div_ceil(exp.words.len());
    let cells = exp.expand(ir, first..end)?;
    let (known, rest) = cells.split_at(n);
    let masks::Checks { tests, proof, args } =
        masks::derive(exp, path, known, first, sel.guards.clone())?;
    let gate = (0..sel.guards.len())
        .map(|i| format!(" h{i}"))
        .collect::<String>();
    let k = exp.input.family;
    let w = exp.writer;
    let reference = frame["reference"].as_u64()?;
    let selection::Selection {
        first: worker,
        select: selector,
        args: init,
        ..
    } = sel;
    let header = vars(0..first);
    let words = vars(0..end);
    let trailer = vars(2..first);
    let body = exp.input.prepend(first..end, "tail".into());
    let raw = exp
        .input
        .prepend(0..2, format!("(finish {trailer} {body})"));
    let expand = |xs: &[String], t| {
        xs.iter().rev().fold(t, |t, x| {
            format!("(D{}.c{} {x} {t})", exp.tape.family, exp.tape.cell)
        })
    };
    let after = expand(rest, format!("(f{w} tail)"));
    let tape = expand(known, after.clone());
    let params = conditions("h", &tests);
    let ws = known.join(" ");
    Some(format!(
        "
theorem _root_.{name}_bytes ({words} : BitVec 64) (tail : D{k}) (room : BitVec 64){params} :
    f{w} (f{selector} (f{worker} {raw} {init})) = {tape} ∧
    Continuation.Executes artifactBytes site parser (Pair.Input.image {raw}) room
      (Output.image (f{reference} {raw} room)) := by
  have expansion : f{w} (f{selector} (f{worker} {raw} {init})) = {tape} := by
    rw [selected {header} {body}{gate}]
    rfl
{proof}  exact ⟨expansion, {name} {raw} room {ws} {after}{args} expansion⟩
"
    ))
}

// Apply the packed source premise to the same raw input and room as
// the linked block caller. Neither theorem alone is an execution of
// the frame under just the byte conditions.
pub(in super::super) fn stream(
    ir: &Program,
    frame: &Json,
    source: &str,
    caller: &str,
    name: &str,
) -> Option<String> {
    let reference = frame["reference"].as_u64()?;
    let exp = Expansion::project(ir, frame["writer"]["function"].as_u64()? as usize)?;
    let sel = selection::discover(ir, frame, &exp.input)?;
    let upper = sel.suffix + 2;
    let header = vars(0..upper);
    let trailer = vars(2..upper);
    let k = exp.input.family;
    let raw = exp
        .input
        .prepend(0..2, format!("(finish {trailer} payload)"));
    let guards = conditions("h", &sel.guards);
    let hyps = (0..sel.guards.len())
        .map(|i| format!(" h{i}"))
        .collect::<String>();
    Some(format!(
        "
theorem _root_.{name} ({header} : BitVec 64) (payload : D{k})
    (earlier : List (List Tokens.Token)) (last : List Tokens.Token)
    (padding : List (BitVec 64)){guards}
    (packed : Literals.fields payload = Tokens.wire earlier last padding) (room : BitVec 64) :
    Continuation.Executes artifactBytes site parser (Pair.Input.image {raw}) room
      (Output.image (f{reference} {raw} room)) :=
  {caller} {raw} room ({source} {header} payload earlier last padding{hyps} packed)
"
    ))
}
