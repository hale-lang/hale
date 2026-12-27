//! Replay the fixed point as ordinary predicates and implications.
//! A consumer can assume exactly the fields proved by its callers.
use super::{bound, comparison, helper, indexed, phase, sort, term, Proof, Sort, Value};
use hale_types::proof::structural::range::indexed::Requirement as Need;
use hale_types::proof::structural::range::{Bound, Fact, Transport};
use std::fmt::Write;

fn predicate(output: usize, ty: Sort, x: &str) -> String {
    match ty {
        Sort::Word => format!("{x}.toNat < 256"),
        Sort::Data(k) if k == output => format!("Exact (words {x})"),
        Sort::Data(k) => format!("selected_{k} {x}"),
    }
}

fn assumptions(
    output: usize,
    types: &[Sort],
    inputs: &[usize],
    owner: usize,
    t: &Transport,
) -> (String, String) {
    let mut premises = String::new();
    let mut names = String::new();
    for &j in inputs {
        write!(
            premises,
            "{} → ",
            indexed::premise(t.contracts.inputs[&(owner, j)], types, j, || predicate(
                output,
                types[j],
                &format!("x{j}")
            ))
        )
        .unwrap();
        write!(names, " h{j}").unwrap();
    }
    (premises, names)
}

struct Replay<'a> {
    p: &'a Proof<'a>,
    owner: usize,
    t: &'a Transport,
    output: usize,
    tail: usize,
}

impl Replay<'_> {
    fn projected(&self, k: usize, tag: usize, pos: usize) -> String {
        let index = self.t.fields[&k].range((tag, 0)..(tag, pos)).count();
        format!("h0{}.1", ".2".repeat(index))
    }
    fn bit(&self, arm: Option<(usize, usize)>, slot: usize) -> String {
        let (k, tag) = arm.expect("bit belongs to a matched input");
        let n = self.p.program.functions[self.owner].inputs.len();
        self.projected(k, tag, slot - n)
    }

    fn prove(
        &self,
        arm: Option<(usize, usize)>,
        fact: &Fact,
        value: &Value,
        ty: Sort,
        depth: usize,
    ) -> String {
        let sub = |f: &Fact, v: &Value, t| self.prove(arm, f, v, t, depth);
        match (fact, value) {
            (Fact::Input(i), _) => format!("h{i}"),
            (Fact::Field(pos), _) => {
                let (k, tag) = arm.expect("field of matched input");
                if k == self.output {
                    if *pos == self.tail {
                        "(tailExact h0)".into()
                    } else {
                        "(headExact h0)".into()
                    }
                } else {
                    let field = self.projected(k, tag, *pos);
                    if self.t.bits.contains(&(k, tag, *pos)) {
                        let upper = if self.t.contracts.fields.get(&(k, tag, *pos)) == Some(&Need::Nonnegative) {
                            "2^63"
                        } else {
                            "256"
                        };
                        format!("(Nat.lt_trans {field} (by decide +kernel : 2 < {upper}))")
                    } else {
                        field
                    }
                }
            }
            (Fact::Word(rule), _) => bound(rule, value),
            (Fact::Offset { gate, negated, mask_left, top, shift }, _) => {
                let lower = if *negated {
                    format!("(Int.le_of_not_gt _gate{gate})")
                } else {
                    format!("_gate{gate}")
                };
                let side = if *mask_left { "left" } else { "right" };
                let value = if shift.is_some() {
                    "BitVec.toNat_ushiftRight, Nat.shiftRight_eq_div_pow"
                } else {
                    "Nat.pow_zero, Nat.div_one"
                };
                let shift = shift.unwrap_or(0);
                format!("(offsetExact {top} {shift} {lower} (by rw [BitVec.toNat_and]; exact Nat.and_le_{side}) (by rw [{value}]) (by decide +kernel) (by decide +kernel) (by decide +kernel) (by decide +kernel))")
            }
            (Fact::Narrow(gate, proof), _) => format!(
                "(Index.low {} _gate{gate} (by decide +kernel))",
                sub(proof, value, Sort::Word)
            ),
            (Fact::Widen(rule), _) => format!(
                "(Nat.lt_trans {} (by decide +kernel : 256 < 2^63))",
                bound(rule, value)
            ),
            (Fact::NonnegativeMarker,Value::Apply(i,args))=>format!(
                "(Or.elim {} (fun h => Nat.lt_trans h (by decide +kernel : 256 < 2^63)) (fun h => by rw [h]; decide +kernel))",
                helper(*i,args,None,None)
            ),
            (Fact::Natural, _) => format!(
                "(Index.natural {} (by decide +kernel))",
                indexed::natural(value)
            ),
            (Fact::Current(j), _) => format!("(Index.current h{j})"),
            (Fact::Advance(j), _) => format!("(Index.advance h{j})"),
            (Fact::Take(small), Value::Apply(i, args)) => format!(
                "(Index.bounded (prefix_{i} {} {}) {})",
                term(&args[0]),
                term(&args[1]),
                sub(small, &args[1], Sort::Word)
            ),
            (Fact::Bit(rule), _) => match rule {
                Bound::Literal => "(by decide +kernel)".into(),
                Bound::MaskLeft => "(Band.maskLeft (by decide +kernel))".into(),
                Bound::MaskRight => "(Band.maskRight (by decide +kernel))".into(),
                _ => unreachable!(),
            },
            (Fact::HighBit, _) => {
                "(by rw [BitVec.toNat_ushiftRight, Nat.shiftRight_eq_div_pow]; exact (Nat.div_lt_iff_lt_mul (by decide +kernel)).mpr (BitVec.isLt _))".into()
            }
            (Fact::ShiftedBit { mask_left }, _) => {
                let side = if *mask_left { "left" } else { "right" };
                format!("(by rw [BitVec.toNat_ushiftRight, Nat.shiftRight_eq_div_pow, BitVec.toNat_and]; exact Nat.lt_of_le_of_lt (Nat.div_le_div_right Nat.and_le_{side}) (by decide +kernel))")
            }
            (Fact::Computed(Some(proof)), _) => {
                phase::prove(self.owner, &self.t.states[&self.owner], proof, value, |j| {
                    self.bit(arm, j)
                })
            }
            (Fact::Constructor(fields), Value::Construct(k, tag, xs)) => {
                let types = &self.p.program.families[*k].variants[*tag].1;
                let field = |(i, rule): &(usize, Fact)| sub(rule, &xs[*i], types[*i]);
                if *k == self.output {
                    if fields.is_empty() {
                        "nilExact".into()
                    } else {
                        format!(
                            "(consExact {} {})",
                            field(&fields[1 - self.tail]),
                            field(&fields[self.tail])
                        )
                    }
                } else {
                    fields
                        .iter()
                        .rev()
                        .fold("True.intro".into(), |proof, item| {
                            format!("(And.intro {} {proof})", field(item))
                        })
                }
            }
            (Fact::Either(a, b, need), Value::Branch(op, test, x, y)) => {
                let cond = comparison(*op, &term(&test[0]), &term(&test[1]));
                format!(
                    "(branchExact (fun (w : {}) => {}) {cond} {} {} (fun _gate{depth} => {}) (fun _gate{depth} => {}))",
                    sort(ty),
                    if *need==Need::Nonnegative{"w.toNat < 2^63".into()}else{predicate(self.output,ty,"w")},
                    term(x),
                    term(y),
                    self.prove(arm,a,x,ty,depth+1),
                    self.prove(arm,b,y,ty,depth+1)
                )
            }
            (
                Fact::Call {
                    child,
                    premises,
                    entry,
                },
                Value::Apply(i, args),
            ) => {
                let types = &self.p.program.functions[*i].inputs;
                let mut evidence = premises
                    .iter()
                    .map(|(j, f)| match f {
                        Fact::Start(length) => {
                            format!("(Index.start {})", sub(length, &args[0], types[0]))
                        }
                        _ => sub(f, &args[*j], types[*j]),
                    })
                    .collect::<Vec<_>>();
                if let Some(proof) = entry {
                    evidence.push(phase::prove(*i, &self.t.states[i], proof, value, |j| {
                        self.bit(arm, j)
                    }));
                }
                helper(
                    *i,
                    args,
                    *child,
                    (!evidence.is_empty()).then(|| evidence.join(" ")),
                )
            }
            _ => unreachable!("transport step follows projected equation"),
        }
    }
}

pub(super) fn emit(
    out: &mut String,
    p: &Proof<'_>,
    t: &Transport,
    tail: usize,
    output: usize,
) -> (String, String) {
    indexed::size(out, p, &t.contracts);
    // The projection orders embedded families before their users.
    for (&k, fields) in &t.fields {
        if k == output {
            continue;
        }
        writeln!(out, "def selected_{k} : D{k} → Prop").unwrap();
        for (tag, (_, types)) in p.program.families[k].variants.iter().enumerate() {
            write!(out, "  | .c{tag}").unwrap();
            for j in 0..types.len() {
                if fields.contains(&(tag, j)) {
                    write!(out, " w{j}").unwrap();
                } else {
                    out.push_str(" _");
                }
            }
            out.push_str(" => ");
            for &(_, j) in fields.range((tag, 0)..=(tag, usize::MAX)) {
                if t.bits.contains(&(k, tag, j)) {
                    write!(out, "w{j}.toNat < 2 ∧ ").unwrap();
                } else if t.contracts.fields.get(&(k, tag, j)) == Some(&Need::Nonnegative) {
                    write!(out, "w{j}.toNat < 2^63 ∧ ").unwrap();
                } else {
                    write!(out, "{} ∧ ", predicate(output, types[j], &format!("w{j}"))).unwrap();
                }
            }
            out.push_str("True\n");
        }
    }
    for transfer in &t.functions {
        let i = transfer.function;
        let f = &p.program.functions[i];
        let replay = Replay {
            p,
            t,
            output,
            tail,
            owner: i,
        };
        let (mut premises, mut names) = assumptions(output, &f.inputs, &transfer.inputs, i, t);
        if let Some(state) = t.states.get(&i) {
            premises.push_str(&phase::predicate(out, i, state));
            names.push_str(" hphase");
            // Each arithmetic arm checks every reachable counter value.
            // Limit the extra elaboration work to this induction alone.
            out.push_str("set_option maxHeartbeats 2000000 in\n");
        }
        let unfold = t.contracts.inputs.get(&(i, 0)) == Some(&Need::Selected)
            && matches!(f.inputs[0],Sort::Data(k) if k!=output);
        super::induction(
            out,
            p,
            i,
            super::Inputs {
                premises: &premises,
                names: &names,
                unfold,
            },
            |x| {
                if f.result == Sort::Word {
                    format!("{x}.toNat < 2^63")
                } else {
                    predicate(output, f.result, x)
                }
            },
            |arm, value| {
                replay.prove(
                    arm,
                    &transfer.arms[arm.map_or(0, |(_, tag)| tag)],
                    value,
                    f.result,
                    0,
                )
            },
        );
    }
    assumptions(
        output,
        &p.program.functions[p.spec.1].inputs,
        &t.inputs,
        p.spec.1,
        t,
    )
}
