//! A local observation of one row in an inductive map. Keep calls on
//! children separate from the words. Each projected word must depend
//! only on the same small input window, including its branch tests.
use super::*;

pub struct Row {
    pub tag: usize,
    pub fields: Vec<Option<Value>>,
    /// Input slot one in the projected fields denotes the masked word.
    pub window: Option<(i64, Vec<Option<Value>>)>,
}

fn abstract_word(value: &mut Value, mask: &Value) -> Option<()> {
    if value == mask {
        *value = Slot(1);
        return Some(());
    }
    match value {
        Lit(_) => {}
        Slot(_) | Construct(..) => return None,
        Apply(_, xs) => {
            for x in xs {
                abstract_word(x, mask)?;
            }
        }
        Branch(_, test, x, y) => {
            for operand in test.iter_mut() {
                abstract_word(operand, mask)?;
            }
            abstract_word(x, mask)?;
            abstract_word(y, mask)?;
        }
        Binary(_, x, y) => {
            abstract_word(x, mask)?;
            abstract_word(y, mask)?;
        }
    }
    Some(())
}

fn linear(program: &Program, k: usize) -> bool {
    program.families[k].variants.iter().all(|(_, fields)| {
        fields.iter().filter(|t| **t != Sort::Word).count() <= 1
            && fields
                .iter()
                .all(|t| matches!(t, Sort::Word) || *t == Sort::Data(k))
    })
}

/// Infer a complete table, never a selected path from a closed command.
/// The linked interpreter still has to verify every load and field, the
/// actual window and both the recursive call and the copy.
pub fn rows(program: &Program, member: usize) -> Option<Vec<Row>> {
    let f = &program.functions[member];
    let ([Sort::Data(input)], Sort::Data(output), Ok(Equations::Cases(arms))) =
        (f.inputs.as_slice(), f.result, &f.equations)
    else {
        return None;
    };
    if !linear(program, *input) || !linear(program, output) {
        return None;
    }
    let mut fuel = NORMALIZATION;
    let mut rows = vec![];
    for ((_, slots), arm) in program.families[*input].variants.iter().zip(arms) {
        let Construct(k, tag, values) = arm else {
            return None;
        };
        let types = &program.families[output].variants[*tag].1;
        let child = slots.iter().position(|s| *s == Sort::Data(*input));
        if *k != output || types.contains(&Sort::Data(output)) != child.is_some() {
            return None;
        }
        let mut fields = vec![];
        for (t, v) in types.iter().zip(values) {
            if *t == Sort::Word {
                fields.push(Some(v.clone()));
            } else if matches!(v, Apply(i,args) if *i == member && *args == [Slot(child? + 1)]) {
                fields.push(None);
            } else {
                return None;
            }
        }
        let window = if slots.is_empty() {
            None
        } else {
            if !matches!(slots.as_slice(), [Sort::Word] | [Sort::Word, Sort::Data(_)]) {
                return None;
            }
            let mask = masked::windows(arm, &Lit(0), &mut fuel)?
                .into_iter()
                .next()?;
            let Binary(_, a, b) = &mask else { return None };
            let (Slot(1), Lit(bits)) = (&**a, &**b) else {
                return None;
            };
            let mut projected = fields.clone();
            for value in projected.iter_mut().flatten() {
                abstract_word(value, &mask)?;
            }
            Some((*bits, projected))
        };
        rows.push(Row {
            tag: *tag,
            fields,
            window,
        });
    }
    (rows.len() == arms.len()).then_some(rows)
}

mod machine;
pub use machine::{machine, Machine, Step};
