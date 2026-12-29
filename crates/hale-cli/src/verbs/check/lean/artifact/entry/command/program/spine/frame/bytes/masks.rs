//! Pull path conditions through the projected field masks. A packed
//! condition is proposed only for compatible bit constraints. Lean
//! projects each bit back out before applying the original worker.
use super::*;
use hale_model::proof::structural::Op;

pub(super) struct Checks {
    pub tests: Vec<String>,
    pub proof: String,
    pub args: String,
}

fn bit(word: &Value) -> Option<u32> {
    let Binary(Op::BitAnd, field, mask) = word else {
        return None;
    };
    if **mask != Lit(1) {
        return None;
    }
    match &**field {
        Slot(1) => Some(0),
        Binary(Op::Shr, a, b) if **a == Slot(1) => match **b {
            Lit(n @ 0..=63) => Some(n as u32),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn derive(
    exp: &Expansion,
    path: &Json,
    known: &[String],
    first: usize,
    mut tests: Vec<String>,
) -> Option<Checks> {
    let mut required = BTreeMap::new();
    let mut args = String::new();
    let guards = path["guards"].as_array()?;
    if guards.is_empty() {
        return None;
    }
    for g in guards {
        let i = g["word"].as_u64()? as usize;
        let equal = g["equal"].as_bool()?;
        let value = match g["value"].as_i64()? {
            v @ 0..=1 => v,
            _ => return None,
        };
        let need = if equal { value } else { 1 - value };
        if required.insert(i, need).is_some_and(|old| old != need) {
            return None;
        }
        if equal {
            write!(args, " b{i}").unwrap();
        } else {
            write!(args, " (by rw [b{i}]; decide)").unwrap();
        }
    }
    if let Some(f) = path.get("fold") {
        // A zero slice suffices at any scale. Replay still checks the
        // original wrapping multiply-add chain in its original order.
        if f["seed"] != 0 || f["value"] != 0 {
            return None;
        }
        let start = f["start"].as_u64()? as usize;
        if start >= known.len() {
            return None;
        }
        let mut zeros = vec![];
        for i in start..known.len() {
            if required.insert(i, 0).is_some_and(|old| old != 0) {
                return None;
            }
            zeros.push(format!("b{i}"));
        }
        write!(args, " (by simp only [{}] <;> rfl)", zeros.join(", ")).unwrap();
    }
    let mut packed = BTreeMap::new();
    let mut proof = String::new();
    let width = exp.words.len();
    for (i, v) in required {
        let cell = known.get(i)?;
        let j = first + i / width;
        let shift = bit(&exp.words[i % width])?;
        let next = tests.len() + packed.len();
        let (h, mask, value) = packed.entry(j).or_insert((next, 0i64, 0i64));
        let flag = 1i64 << shift;
        if *mask & flag != 0 && *value & flag != v << shift {
            return None;
        }
        *mask |= flag;
        *value |= v << shift;
        let (field, rules) = if matches!(&exp.words[i % width], Binary(_, a, _) if **a == Slot(1)) {
            ("u".to_owned(), "")
        } else {
            (
                format!("(u >>> ({shift} : Nat))"),
                "BitVec.ushiftRight_and_distrib, ",
            )
        };
        let rhs = term(&Lit(v));
        writeln!(
            proof,
            "  have b{i} : {cell} = {rhs} := by
    have part := congrArg (fun u : BitVec 64 => {field} &&& (1#64)) h{h}
    simp only [{rules}BitVec.and_assoc] at part
    exact part"
        )
        .unwrap();
    }
    for (j, (_, mask, value)) in packed {
        tests.push(format!(
            "(x{j} &&& {}) = {}",
            term(&Lit(mask)),
            term(&Lit(value))
        ));
    }
    Some(Checks { tests, proof, args })
}
