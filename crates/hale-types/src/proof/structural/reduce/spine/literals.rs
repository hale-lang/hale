//! Recover a finite prefix code from a binary reader. Discovery proposes
//! an induction step. Replay checks the consumer on each
//! symbol with an arbitrary suffix, including its complete return state.
use super::*;
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct LiteralCodes {
    /// The common constructor emitted before the next recursive result.
    pub row: usize,
    /// Indexed by output symbol. Each pair is (bit count, most-significant
    /// bit first code). A leading zero still consumes an input cell.
    pub codes: Vec<(usize, usize)>,
}

// A hidden call cannot be discharged by a direct reader transition.
fn word_only(v: &Value) -> bool {
    match v {
        Slot(_) | Lit(_) => true,
        Binary(_, a, b) => word_only(a) && word_only(b),
        _ => false,
    }
}

/// Follow only a direct recursive descent on the unread child. Words
/// other than the two reader registers must stay fixed even between
/// symbols. Stop at the first output, never search past a delegation.
pub fn literal_codes(
    ir: &Program,
    reader: usize,
    cell: usize,
    initial: &[i64],
    changing: [usize; 2],
    forwarded: usize,
) -> Option<LiteralCodes> {
    let f = ir.functions.get(reader)?;
    let (Sort::Data(output), Equations::Cases(arms)) = (f.result, f.equations.as_ref().ok()?)
    else {
        return None;
    };
    let input = f.inputs.len();
    if input != initial.len() + 1
        || changing[0] == changing[1]
        || changing
            .iter()
            .any(|&i| i >= initial.len() || i == forwarded)
        || forwarded >= initial.len()
    {
        return None;
    }
    let mut codes = BTreeMap::new();
    let mut row = None;
    let mut fuel = NORMALIZATION;
    let mut pending = vec![(0usize, 0usize, initial.to_owned())];
    while let Some((length, prior, state)) = pending.pop() {
        // Bound discovery, never the length of the sequence to be proved.
        if length >= 16 {
            return None;
        }
        let mut slots = vec![Slot(0)];
        slots.extend(state.iter().copied().map(Lit));
        'edge: for bit in 0..=1 {
            let code = prior * 2 + bit;
            slots.truncate(input);
            slots.push(Lit(bit as i64));
            let mut word = |v: &Value| {
                let Lit(n) = reduce_with(
                    Reduction::Phase(Some(&slots), &[]),
                    ir,
                    v.clone(),
                    None,
                    DEPTH,
                    &mut fuel,
                )
                .ok()?
                else {
                    return None;
                };
                Some(n)
            };
            let mut v = arms.get(cell)?;
            while let Branch(op, ab, yes, no) = v {
                if !ab.iter().all(word_only) {
                    continue 'edge;
                }
                v = if op.holds(word(&ab[0])?, word(&ab[1])?) {
                    yes
                } else {
                    no
                };
            }
            let mut head = None;
            if let Construct(k, tag, fields) = v {
                let [value, rest] = fields.as_slice() else {
                    continue;
                };
                if *k != output || !word_only(value) {
                    continue;
                }
                head = Some((*tag, value));
                v = rest;
            }
            let Apply(i, args) = v else { continue };
            if *i != reader
                || args.len() != input
                || args[0] != Slot(input + 1)
                || !args[1..].iter().all(word_only)
            {
                continue;
            }
            // The worker transition requires the control operand itself.
            // A constant equal to its selected value would hide a changed
            // call on another entry. Match every fixed register before
            // reducing arithmetic on the changing words.
            let mut next = state.clone();
            for (i, arg) in args[1..].iter().enumerate() {
                if changing.contains(&i) {
                    next[i] = word(arg)?;
                } else if *arg != Slot(i + 1) && (i == forwarded || *arg != Lit(initial[i])) {
                    continue 'edge;
                }
            }
            if let Some((tag, value)) = head {
                if next != initial || row.replace(tag).is_some_and(|old| old != tag) {
                    return None;
                }
                let symbol = usize::try_from(word(value)?).ok()?;
                if codes.insert(symbol, (length + 1, code)).is_some() {
                    return None;
                }
            } else {
                pending.push((length + 1, code, next));
            }
        }
    }
    if codes.keys().copied().ne(0..codes.len()) {
        return None;
    }
    Some(LiteralCodes {
        row: row?,
        codes: codes.into_values().collect(),
    })
}
