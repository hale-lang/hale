//! Recover the two-input consumer from the checked parser call. Project
//! strict data calls in evaluation order, keeping repeated subexpressions
//! as distinct calls. This is independent worker evidence, never a binding.
mod blocks;
mod prefix;
use super::*;
use hale_model::proof::{structural::Equations, Compare};
use serde_json::Value as Json;
use Value::*;

const LIBRARY: &str = concat!(
    include_str!("../../../../../../../../../../../lean/Verification/StructuralAppend.lean"),
    include_str!("../../../../../../../../../../../lean/Verification/StructuralParserResult.lean"),
);

pub(super) fn emit(out: &mut String, bytes: &[u8], n: u32, ir: &Program, helpers: &mut Components) {
    for transfer in &helpers.byte_transfers {
        for site in transfer["source_calls"].as_array().into_iter().flatten() {
            for frame in site["prepared"]["frames"].as_array().into_iter().flatten() {
                if frame["ordinal"] != n || frame.get("parser_call").is_none() {
                    continue;
                }
                let Some(i) = frame["writer"]["consumer"].as_u64() else {
                    continue;
                };
                if helpers
                    .parsers
                    .iter()
                    .any(|p| p["ordinal"] == n && p["function"] == i)
                {
                    continue;
                }
                if let Some((body, row)) = worker(ir, bytes, i as usize, n, frame, transfer) {
                    if !out.contains(LIBRARY) {
                        out.push_str(LIBRARY);
                    }
                    out.push_str(&body);
                    helpers.parsers.push(row);
                }
            }
        }
    }
}

// Slots 0 and 1 hold arbitrary head words. The first tail is the
// induction variable, the second may be opaque or a known constructor.
fn cell(k: usize, tag: usize, word: usize, tail: Value) -> Value {
    Construct(k, tag, vec![Slot(word), tail])
}

fn arm<'a>(p: &'a Program, f: usize, args: &mut Vec<Value>) -> Option<&'a Value> {
    match p.functions[f].equations.as_ref().ok()? {
        Equations::Return(v) => Some(v),
        Equations::Cases(arms) => {
            let Construct(_, tag, fields) = args.first()?.clone() else {
                return None;
            };
            args.extend(fields);
            arms.get(tag)
        }
    }
}

// Inline only projected equations. An opaque tail cannot be inspected.
// Both this specialization and the resulting source value are independently
// checked by reduction of the original equations in the emitted theorem.
pub(super) fn reduce(
    p: &Program,
    v: &Value,
    args: &[Value],
    keep: &[usize],
    fuel: &mut usize,
) -> Option<Value> {
    *fuel = fuel.checked_sub(1)?;
    let mut sub = |x| reduce(p, x, args, keep, fuel);
    Some(match v {
        Slot(i) => args.get(*i)?.clone(),
        Lit(_) => v.clone(),
        Binary(op, a, b) => Binary(*op, Box::new(sub(a)?), Box::new(sub(b)?)),
        Branch(Compare::Eq, ab, a, b) => {
            let x = sub(&ab[0])?;
            let y = sub(&ab[1])?;
            if let (Lit(i), Lit(j)) = (&x, &y) {
                sub(if i == j { a } else { b })?
            } else {
                Branch(
                    Compare::Eq,
                    Box::new([x, y]),
                    Box::new(sub(a)?),
                    Box::new(sub(b)?),
                )
            }
        }
        Branch(..) => return None,
        Construct(k, t, xs) => Construct(*k, *t, xs.iter().map(sub).collect::<Option<_>>()?),
        Apply(f, vs) => {
            let mut xs = vs.iter().map(sub).collect::<Option<Vec<_>>>()?;
            if keep.contains(f) {
                Apply(*f, xs)
            } else {
                reduce(p, arm(p, *f, &mut xs)?, &xs, keep, fuel)?
            }
        }
    })
}

fn target(p: &Program, i: usize, erased: Option<usize>) -> Option<String> {
    let f = &p.functions[i];
    let (Sort::Data(k), Sort::Data(j)) = (*f.inputs.first()?, f.result) else {
        return None;
    };
    let (right, n) = match f.inputs.get(1) {
        Some(Sort::Data(r)) => (format!("some {}", layout(p, *r)), 2),
        _ => ("none".into(), 1),
    };
    let words = &f.inputs[n..];
    if !words.iter().all(|s| *s == Sort::Word) {
        return None;
    }
    Some(format!(
        "⟨⟨{},{},{},{},{}⟩,{}⟩",
        lean_list(f.name.as_bytes()),
        lean_list(copier(p, j).as_bytes()),
        layout(p, k),
        layout(p, j),
        words.len().checked_sub(usize::from(erased.is_some()))?,
        right
    ))
}

fn collect(p: &Program, bytes: &[u8], v: &Value, ids: &mut Vec<usize>) {
    match v {
        Apply(i, args) => {
            for x in args {
                collect(p, bytes, x, ids);
            }
            if matches!(p.functions[*i].result, Sort::Data(_))
                && candidate(bytes, &p.functions[*i].name)
                && !ids.contains(i)
            {
                ids.push(*i);
            }
        }
        Construct(_, _, args) => {
            for x in args {
                collect(p, bytes, x, ids);
            }
        }
        Branch(_, ab, x, y) => {
            for a in [&ab[0], &ab[1], x, y] {
                collect(p, bytes, a, ids);
            }
        }
        _ => {}
    }
}

#[derive(Clone)]
struct Proofs<'a> {
    p: &'a Program,
    ids: Vec<usize>,
    input: usize,
    end: usize,
    push: usize,
    erased: BTreeMap<usize, usize>,
    plans: Vec<String>,
    paths: BTreeMap<(usize, String, String), String>,
    lemmas: String,
    copies: BTreeSet<(usize, usize)>,
    // Execution of the selected subexpression in a prefix branch.
    fact: Option<(usize, Value, Value)>,
}

fn focus(v: &Value) -> Option<(String, String, String)> {
    match v {
        Construct(_, k, xs) if xs.is_empty() => Some((
            format!("(.stop {k})"),
            format!("(some ({k},false))"),
            "0".into(),
        )),
        Construct(_, k, xs) => {
            let [Slot(i), tail] = xs.as_slice() else {
                return None;
            };
            let tail = match tail {
                Slot(n) if *n >= 2 => term(tail),
                Construct(..) => term(tail),
                _ => return None,
            };
            Some((
                format!("(.more {k} x{i} (Input.image {tail}))"),
                format!("(some ({k},true))"),
                format!("x{i}"),
            ))
        }
        Slot(4) => Some(("(.opaqueRef (.word 0))".into(), "none".into(), "0".into())),
        _ => None,
    }
}

struct Calls {
    requests: Vec<String>,
    proofs: Vec<String>,
}

impl Proofs<'_> {
    fn register(&mut self, plan: &str) -> usize {
        self.plans
            .iter()
            .position(|q| q == plan)
            .unwrap_or_else(|| {
                self.plans.push(plan.to_owned());
                self.plans.len() - 1
            })
    }

    fn stage(&mut self, plan: &str) -> Option<usize> {
        let index = self.register(plan);
        (index < machine::STAGES_PER_PROOF).then_some(index)
    }

    fn read(
        &mut self,
        id: usize,
        x: &Value,
        y: &Value,
        words: &[String],
        expected: &str,
    ) -> Option<(String, String, String)> {
        let (l, ls, a) = focus(x)?;
        let (r, rs, b) = focus(y)?;
        let plan = format!("ParserResult.read artifactBytes group {id} {ls} {rs}");
        self.stage(&plan)?;
        let registers = [vec![a, b], words.to_vec()].concat();
        let proof = self.path(&plan, &registers, expected);
        Some((l, r, proof))
    }

    fn path(&mut self, plan: &str, registers: &[String], expected: &str) -> String {
        let slot = self.register(plan);
        let regs = lean_list(registers);
        // Reuse the equation, not the call result. Two evaluations still
        // require two distinct slots and two execution derivations.
        let key = (slot, regs.clone(), expected.to_owned());
        if let Some(proof) = self.paths.get(&key) {
            return proof.clone();
        }
        let group = slot / machine::STAGES_PER_PROOF;
        let slot = slot % machine::STAGES_PER_PROOF;
        let name = format!("path{}", self.paths.len());
        let mut bind = String::new();
        let mut apply = name.clone();
        for v in ["x0", "x1"] {
            if registers.iter().any(|s| s == v) {
                write!(bind, " ({v} : BitVec 64)").unwrap();
                write!(apply, " {v}").unwrap();
            }
        }
        writeln!(
            self.lemmas,
            "theorem {name}{bind} :
    ParserResult.eval {regs} ({plan}) = {expected} := by
  have hs := congrArg (fun ps : List ParserResult.Path => ps[{slot}]?.getD .reject) knownStages{group}
  simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at hs
  rw [hs]"
        )
        .unwrap();
        accumulator::simplify_action(&mut self.lemmas, ", ParserResult.eval", "parser transition");
        self.paths.insert(key, apply.clone());
        apply
    }

    // The empty field list is essential. A result with children needs
    // the induction over the output family, never a tag-only copy.
    fn terminal(&mut self, id: usize, tag: usize) -> String {
        self.copies.insert((id, tag));
        format!("copy{id}_{tag}")
    }

    // A nonrecursive return path of a retained callee. The second data
    // argument, if unused, remains opaque and can be any image.
    fn leaf(&mut self, id: usize, args: Vec<Value>) -> Option<(Value, String)> {
        let f = self.ids[id];
        if let Some((index, arg, result)) = &self.fact {
            if *index == id && args.as_slice() == std::slice::from_ref(arg) {
                return Some((result.clone(), "actual".to_owned()));
            }
        }
        let mut slots = args.clone();
        let v = reduce(
            self.p,
            arm(self.p, f, &mut slots)?,
            &slots,
            &self.ids,
            &mut 128,
        )?;
        let Construct(_, tag, fs) = &v else {
            return None;
        };
        if !fs.is_empty() {
            return None;
        }
        let x = &args[0];
        let binary = matches!(self.p.functions[f].inputs.get(1), Some(Sort::Data(_)));
        let y = if let Construct(_, _, xs) = x {
            if !binary && !xs.is_empty() {
                xs.get(1)?.clone()
            } else {
                Slot(4)
            }
        } else {
            return None;
        };
        let ws = args[1 + usize::from(binary)..]
            .iter()
            .map(literal)
            .collect::<Option<Vec<_>>>()?;
        let (x, y, h) = self.read(id, x, &y, &ws, &format!("some ([], .make {tag} [] none)"))?;
        let copy = self.terminal(id, *tag);
        let right = if binary {
            let family = if self.p.functions[f].inputs[1] == Sort::Data(self.input) {
                "Input"
            } else {
                "Output"
            };
            format!("(.opaqueRef ({family}.image {}))", term(&args[1]))
        } else {
            y.clone()
        };
        let inputs = if binary {
            "rfl"
        } else if y.contains("opaqueRef") {
            "⟨rfl,Or.inl rfl⟩"
        } else {
            "⟨rfl,Or.inr rfl⟩"
        };
        Some((v,format!("(ParserResult.execute (t := t{id}) {x} {right} rfl {inputs} rfl ({h}) (.done rfl) {copy})")))
    }

    // Number result slots in evaluation order, even for equal source
    // expressions. A request cannot consume itself or a future reply.
    fn operand(
        &mut self,
        v: &Value,
        inputs: &[Value; 2],
        calls: &mut Calls,
    ) -> Option<(usize, Value)> {
        if v == &Slot(2) {
            return Some((2, v.clone()));
        }
        if let Some(i) = inputs.iter().position(|x| x == v) {
            return Some((i, v.clone()));
        }
        let Apply(f, args) = v else { return None };
        let id = self.ids.iter().position(|i| i == f)?;
        let mut refs = vec![];
        let mut words = vec![];
        let mut reduced = vec![];
        let mut images = vec![];
        for (arg, sort) in args.iter().zip(&self.p.functions[*f].inputs) {
            if let Sort::Data(k) = sort {
                let (slot, value) = self.operand(arg, inputs, calls)?;
                refs.push(slot);
                let family = if *k == self.input { "Input" } else { "Output" };
                images.push(format!("{family}.image {}", term(&value)));
                reduced.push(value);
            } else {
                words.push(literal(arg)?);
                reduced.push(arg.clone());
            }
        }
        let (value, proof) = if id == 0 {
            let [Slot(2), y] = reduced.as_slice() else {
                return None;
            };
            if *y != inputs[1] && *y != Construct(self.input, self.end, vec![]) {
                return None;
            }
            let proof = if self.ids.len() == 1 {
                format!("(ih {})", term(y))
            } else {
                format!("(ih {} (by trivial))", term(y))
            };
            (Apply(*f, reduced), proof)
        } else {
            self.leaf(id, reduced)?
        };
        let slot = 3 + calls.requests.len();
        calls
            .requests
            .push(format!("⟨{id},{},{}⟩", lean_list(&refs), lean_list(&words)));
        calls.proofs.push(format!(
            "(.call (args := {}) rfl {proof}",
            lean_list(&images)
        ));
        Some((slot, value))
    }

    fn result(&mut self, v: &Value, inputs: &[Value; 2]) -> Option<(String, String)> {
        let mut calls = Calls {
            requests: vec![],
            proofs: vec![],
        };
        let (finish, value) = if let Construct(k, t, xs) = v {
            let (fs, link) = match xs.as_slice() {
                [] => ("[]".to_owned(), "none".to_owned()),
                [word, tail] if matches!(word, Binary(..) | Slot(0 | 1) | Lit(..)) => {
                    let (j, _) = self.operand(tail, inputs, &mut calls)?;
                    (format!("[some {},none]", term(word)), format!("(some {j})"))
                }
                _ => return None,
            };
            if self.p.functions[self.ids[0]].result != Sort::Data(*k) {
                return None;
            }
            (format!(".make {t} {fs} {link}"), v.clone())
        } else {
            let (j, y) = self.operand(v, inputs, &mut calls)?;
            (format!(".pass {j}"), y)
        };
        let copy = if self.ids.len() == 1 {
            format!("(copyResult {})", term(&value))
        } else {
            let Construct(_, tag, fs) = value else {
                return None;
            };
            if !fs.is_empty() {
                return None;
            }
            self.terminal(0, tag)
        };
        let chain = format!(
            "{} (.done rfl){}",
            calls.proofs.join(" "),
            ")".repeat(calls.proofs.len())
        );
        Some((
            format!("some ({}, {finish})", lean_list(&calls.requests)),
            format!("{chain} {copy}"),
        ))
    }

    fn case(&mut self, inputs: [Value; 2]) -> Option<String> {
        let mut args = inputs.to_vec();
        let v = reduce(
            self.p,
            arm(self.p, self.ids[0], &mut args)?,
            &args,
            &self.ids,
            &mut 128,
        )?;
        let run = |this: &mut Self, goal: &str| {
            let (x, y, h) = this.read(0, &inputs[0], &inputs[1], &[], goal)?;
            Some((
                h,
                format!(
                    "ParserResult.execute (g := group) (i := 0) (t := t0) {x} {y} rfl rfl rfl step"
                ),
            ))
        };
        if let Branch(Compare::Eq, ab, y, n) = &v {
            let cond = replay::structural_comparison(Compare::Eq, &term(&ab[0]), &term(&ab[1]));
            let (yes, positive) = self.result(y, &inputs)?;
            let (no, negative) = self.result(n, &inputs)?;
            let (step, exec) = run(self, &format!("(if {cond} then {yes} else {no})"))?;
            // Ask the kernel to check the specialized source expression
            // definitionally before rewriting its guard. The equation
            // compiler can hide a guard under the recursive match.
            let [left, right] = inputs.each_ref().map(term);
            let source = term(&v);
            let rewrite = if self.fact.is_some() {
                "\nrw [answer]"
            } else {
                ""
            };
            Some(format!(
                "have step := {step}
change ParserResult.Runs artifactBytes group (Input.image {left}) (Input.image {right}) (Output.image {source}){rewrite}
by_cases choice : {cond}
· rw [ite_eq_left choice] at step ⊢
  exact {exec} {positive}
· rw [ite_eq_right choice] at step ⊢
  exact {exec} {negative}"
            ))
        } else {
            let (goal, proof) = self.result(&v, &inputs)?;
            let (step, exec) = run(self, &goal)?;
            Some(format!("have step := {step}\nexact {exec} {proof}"))
        }
    }

    fn induction(&mut self) -> Option<String> {
        let k = self.input;
        let (e, m) = (self.end, self.push);
        let end = Construct(k, e, vec![]);
        let mut proof = String::from("  intro fuel tape\n");
        if self.ids.len() > 1 {
            proof.push_str("  intro domain\n");
        }
        proof.push_str("  induction fuel generalizing tape with\n");
        for (x, bind) in [
            (end.clone(), format!("c{e}")),
            (cell(k, m, 0, Slot(2)), format!("c{m} x0 x2 ih")),
        ] {
            writeln!(proof, "  | {bind} =>\n    cases tape with").unwrap();
            let body = self.case([x.clone(), end.clone()])?;
            writeln!(
                proof,
                "    | c{e} =>\n      {}",
                body.replace('\n', "\n      ")
            )
            .unwrap();
            let bounded = self.ids.len() > 1 && x != end;
            let tail = if bounded { end.clone() } else { Slot(3) };
            let body = self.case([x, cell(k, m, 1, tail)])?;
            writeln!(proof, "    | c{m} x1 x3 =>").unwrap();
            let pad = if bounded {
                writeln!(
                    proof,
                    "      cases x3 with\n      | c{m} => cases domain\n      | c{e} =>"
                )
                .unwrap();
                "        "
            } else {
                "      "
            };
            writeln!(proof, "{pad}{}", body.replace('\n', &format!("\n{pad}"))).unwrap();
        }
        Some(proof)
    }
}

fn literal(v: &Value) -> Option<String> {
    matches!(v, Lit(_)).then(|| term(v))
}
use replay::structural_term as term;

// Keep a separate equation for every reached entry and tag. Batching
// their decisions lets the kernel share decoding the same linked bytes.
fn terminal_copies(out: &mut String, copies: &BTreeSet<(usize, usize)>) {
    let ordered = copies.iter().copied().collect::<Vec<_>>();
    for (n, group) in ordered.chunks(machine::STAGES_PER_PROOF).enumerate() {
        let checks = group
            .iter()
            .map(|(id, tag)| format!("plan artifactBytes t{id}.entry .copy {tag} = .done {tag} []"))
            .collect::<Vec<_>>()
            .join(" ∧\n  ");
        writeln!(
            out,
            "private theorem copies{n} :\n  {checks} := by decide +kernel"
        )
        .unwrap();
        let mut rest = format!("copies{n}");
        for (at, (id, tag)) in group.iter().enumerate() {
            let head = if at + 1 == group.len() { "" } else { ".1" };
            writeln!(out, "theorem copy{id}_{tag} : Runs artifactBytes t{id}.entry .copy (.node {tag} []) (.node {tag} []) :=
  ParserResult.terminal rfl {rest}{head}").unwrap();
            rest.push_str(".2");
        }
    }
}

fn worker(
    ir: &Program,
    bytes: &[u8],
    i: usize,
    n: u32,
    frame: &Json,
    transfer: &Json,
) -> Option<(String, Json)> {
    let f = &ir.functions[i];
    let ([Sort::Data(k), Sort::Data(r)], Sort::Data(j), Ok(Equations::Cases(arms))) =
        (f.inputs.as_slice(), f.result, &f.equations)
    else {
        return None;
    };
    let k = *k;
    if k != *r || k == j || arms.len() != 2 || !candidate(bytes, &f.name) {
        return None;
    }
    let tags = &ir.families[k].variants;
    let end = tags.iter().position(|(_, fs)| fs.is_empty())?;
    let push = tags
        .iter()
        .position(|(_, fs)| fs == &[Sort::Word, Sort::Data(k)])?;
    let mut ids = vec![i];
    for v in arms {
        collect(ir, bytes, v, &mut ids);
    }
    let full = ids.len() == 1;
    let owner = transfer["ordinal"].as_u64()?;
    let member = transfer["function"].as_u64()?;
    let parent = format!("Frame{n}_{owner}_{member}");
    let ns = format!("Parser{n}_{i}");
    let root = format!("structural_parser_{n}_{i}");
    let mut out = format!(
        "\nnamespace {ns}
open HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}
set_option maxRecDepth 32768
set_option linter.unusedSimpArgs false
set_option linter.unusedVariables false
namespace Input
abbrev image := {parent}.Pair.Output.image
end Input
namespace Output
abbrev image := {parent}.Input.image
end Output\n"
    );
    if full
        && ir.families[j]
            .variants
            .iter()
            .any(|(_, fs)| fs.iter().any(|s| matches!(s,Sort::Data(f) if *f!=j)))
    {
        return None;
    }
    let mut p = Proofs {
        p: ir,
        ids,
        input: k,
        end,
        push,
        erased: BTreeMap::new(),
        plans: vec![],
        paths: BTreeMap::new(),
        lemmas: String::new(),
        copies: BTreeSet::new(),
        fact: None,
    };
    let proof = p.induction()?;
    let (additional, prefixes, reader) = if full {
        (String::new(), vec![], None)
    } else {
        prefix::prove(
            &mut p,
            bytes,
            &root,
            j,
            frame.get("continuation").map(|_| parent.as_str()),
        )
    };
    let blocks = reader.as_ref().and_then(|detail| {
        // Keep a partial traversal out of the existing reader proof.
        let mut trial = p.clone();
        let blocks = blocks::prove(&mut trial, &root, detail, &prefixes, j)?;
        p = trial;
        Some(blocks)
    });
    let mut targets = vec![];
    for (id, f) in p.ids.iter().enumerate() {
        let Sort::Data(o) = ir.functions[*f].result else {
            return None;
        };
        if !candidate(bytes, &copier(ir, o)) {
            return None;
        }
        writeln!(
            out,
            "def t{id} : ParserResult.Target := {}",
            target(ir, *f, p.erased.get(&id).copied())?
        )
        .unwrap();
        targets.push(format!("t{id}"));
    }
    writeln!(
        out,
        "def group : ParserResult.Group := ⟨t0,{}⟩",
        lean_list(&targets[1..])
    )
    .unwrap();
    machine::known_stages(&mut out, &p.plans);
    out.push_str(&p.lemmas);
    terminal_copies(&mut out, &p.copies);
    writeln!(out, "abbrev entry := t0.entry").unwrap();
    let domain = if full {
        copy(&root, &mut out, ir, j);
        writeln!(out, "abbrev copyResult := {root}_copy").unwrap();
        ""
    } else {
        writeln!(
            out,
            "def Domain (fuel tape : D{k}) : Prop :=
  match tape with
  | .c{push} _ (.c{push} ..) => match fuel with
    | .c{push} .. => False
    | _ => True
  | _ => True"
        )
        .unwrap();
        "Domain fuel tape → "
    };
    writeln!(
        out,
        "theorem _root_.{root} : ∀ fuel tape : D{k}, {domain}ParserResult.Runs artifactBytes group
    (Input.image fuel) (Input.image tape) (Output.image (f{i} fuel tape)) := by
{proof}{additional}"
    )
    .unwrap();
    let targets = p
        .ids
        .iter()
        .map(|&f| json!({"function":f,"symbol":ir.functions[f].name}))
        .collect::<Vec<_>>();
    let mut row = json!({"parser_execution":root,"ordinal":n,"function":i,"frame":frame["theorem"],
        "scope":"worker","domain":if full {"all"} else {"empty_first_or_short_second"},
        "targets":targets,"input":k,"output":j,"cell":push});
    if !prefixes.is_empty() {
        row["prefixes"] = json!(prefixes);
    }
    if let Some(reader) = reader {
        row["reader"] = reader;
    }
    if let Some((text, detail)) = blocks {
        out.push_str(&text);
        row["blocks"] = detail;
    }
    writeln!(out, "end {ns}").unwrap();
    Some((out, row))
}
