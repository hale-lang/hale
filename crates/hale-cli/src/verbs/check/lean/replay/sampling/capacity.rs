//! Recover a length limit from a separately checked universal range.
//! Rebinding is positional. A shared result range on an unrelated
//! function is insufficient, even when argument counts match.
use super::{word, Law};
use hale_model::proof::{Compare, Condition, Term};
use hale_types::proof::Evidence;

struct Bounds {
    ordinal: u32,
    inputs: usize,
    term: Term,
    args: Vec<usize>,
    lo: i64,
    hi: i64,
    reversed: bool,
}

#[derive(Default)]
pub(in crate::verbs::check::lean) struct Index(Vec<Bounds>);

fn constant(t: &Term) -> Option<i64> {
    match t {
        Term::Lit(k) => Some(*k),
        Term::Neg(x) => Some(constant(x)?.wrapping_neg()),
        _ => None,
    }
}

// Normalize lower and upper comparisons to value >= low or value <= high.
fn side(c: &Condition<usize>) -> Option<(&Term, i64, bool)> {
    let Condition::Compare(op @ (Compare::Le | Compare::Ge), a, b) = c else {
        return None;
    };
    if let Some(value) = constant(b) {
        Some((a, value, *op == Compare::Ge))
    } else {
        Some((b, constant(a)?, *op == Compare::Le))
    }
}

// Index free inputs by first use. Retain their source positions to
// specialize the universal theorem on this call's actual values.
fn canonical(t: &Term) -> (Term, Vec<usize>) {
    let mut args = vec![];
    let term = t
        .bind(&mut |i| {
            let pos = args.iter().position(|x| x == i).unwrap_or_else(|| {
                args.push(*i);
                args.len() - 1
            });
            Ok::<_, std::convert::Infallible>(Term::Arg(pos))
        })
        .unwrap();
    (term, args)
}

fn reduce(t: Term) -> Term {
    match t {
        Term::Add(x, y) => match (reduce(*x), reduce(*y)) {
            (Term::Lit(0), t) | (t, Term::Lit(0)) => t,
            (x, y) => Term::Add(x.into(), y.into()),
        },
        Term::Sub(x, y) => match reduce(*y) {
            Term::Lit(0) => reduce(*x),
            y => Term::Sub(reduce(*x).into(), y.into()),
        },
        Term::If(p, x, y) => Term::If(p, reduce(*x).into(), reduce(*y).into()),
        _ => t,
    }
}

// Widen before negating the most negative word. The negative endpoint
// includes -2^63, whereas the positive endpoint excludes +2^63.
fn limit(lo: i64, hi: i64) -> u64 {
    let mut n = u64::MAX;
    if lo < 0 {
        n = n.min((1u64 << 63) / lo.unsigned_abs());
    }
    if hi > 0 {
        n = n.min(i64::MAX as u64 / hi as u64);
    }
    n
}

impl Index {
    pub(in crate::verbs::check::lean) fn record(
        &mut self,
        evidence: &[Evidence<'_>],
        ordinal: u32,
    ) {
        let [Evidence::Universal {
            inputs,
            goal: Condition::And(a, b),
        }] = evidence
        else {
            return;
        };
        let (Some((x, u, first)), Some((y, v, second))) = (side(a), side(b)) else {
            return;
        };
        if first == second || x != y {
            return;
        }
        let (lo, hi) = if first { (u, v) } else { (v, u) };
        let (term, args) = canonical(x);
        self.0.push(Bounds {
            ordinal,
            inputs: *inputs,
            term,
            args,
            lo,
            hi,
            reversed: second,
        });
    }

    pub(in crate::verbs::check::lean) fn attach(&self, law: &mut Law<'_>) -> bool {
        let Law {
            ordinal,
            slot,
            inputs,
            members,
            reference,
            proof,
            row,
            ..
        } = law;
        for (id, entry) in members.iter() {
            if members.iter().filter(|(other, _)| id == other).count() != 1 {
                continue;
            }
            let t = entry
                .bind(&mut |i| {
                    Ok::<_, std::convert::Infallible>(if i == slot {
                        Term::Lit(0)
                    } else {
                        Term::Arg(*i)
                    })
                })
                .unwrap();
            let (actual, used) = canonical(&reduce(t));
            let Some(bounds) = self
                .0
                .iter()
                .filter(|b| b.term == actual)
                .max_by_key(|b| limit(b.lo, b.hi))
            else {
                continue;
            };
            let mut args = vec!["(0#64)".to_string(); bounds.inputs];
            for (&i, j) in bounds.args.iter().zip(used) {
                args[i] = format!("(ρ ⟨{j}, by decide⟩)");
            }
            let args = args.join(" ");
            let range = bounds.ordinal;
            let claim = if bounds.reversed {
                "And.intro h.2 h.1"
            } else {
                "h"
            };
            let (lo, hi) = (bounds.lo, bounds.hi);
            let count = limit(lo, hi);
            let body = word(entry);
            let name = format!("c_{ordinal}_sampling_{slot}_capacity");
            proof.push_str(&format!("
set_option linter.unusedSimpArgs false in
theorem {name} : HaleIR.Sampling.Capacity
    (@HaleIR.Sampling.sample {inputs} {reference} ⟨{slot}, by decide⟩) ({lo}) ({hi}) {count} := by
  refine HaleIR.Sampling.bounded c_{ordinal} ⟨{id}, {body}⟩ (by decide +kernel) rfl ?_ (by decide +kernel)
  intro ρ
  have h := c_{range} {args}
  have _source := {claim}
  simp (config := {{ decide := true }}) only [HaleIR.Sampling.sample, HaleIR.eval,
    HaleIR.Sampling.put, ite_true, ite_false, ne_eq, HaleIR.Sampling.negated_true,
    HaleIR.Sampling.implies, Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq,
    HaleIR.Sampling.zero_word, BitVec.zero_add, BitVec.add_zero, BitVec.sub_zero] at _source ⊢
    <;> exact _source
"));
            row["capacity"] = serde_json::json!({
                "theorem": name, "range_ordinal": range, "member": id,
                "minimum": lo, "maximum": hi, "max_chunk": count,
                "requires": "length_at_most_max_chunk", "discharges": "signed_chunk_totals"
            });
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asymmetric_signed_endpoints() {
        assert_eq!(limit(i64::MIN, i64::MAX), 1);
        assert_eq!(limit(-1, 0), 1u64 << 63);
        assert_eq!(limit(0, 1), i64::MAX as u64);
        assert_eq!(limit(-2, 1), 1u64 << 62);
        assert_eq!(limit(0, 0), u64::MAX);
    }
}
