//! The same typed program is projected into independent inductive
//! families for each claim. Transport only the linked functions, by
//! constructor induction. No cast or equality of source names suffices.
use super::*;

fn calls(v: &Value, work: &mut Vec<usize>) {
    match v {
        Value::Slot(_) | Value::Lit(_) => {}
        Value::Apply(i, args) | Value::Construct(i, _, args) => {
            if matches!(v, Value::Apply(..)) {
                work.push(*i);
            }
            for arg in args {
                calls(arg, work);
            }
        }
        Value::Branch(_, test, x, y) => {
            for arg in test.iter() {
                calls(arg, work);
            }
            calls(x, work);
            calls(y, work);
        }
        Value::Binary(_, x, y) => {
            calls(x, work);
            calls(y, work);
        }
    }
}

fn lift(t: Sort, v: String) -> String {
    match t {
        Sort::Word => v,
        Sort::Data(k) => format!("(lift{k} {v})"),
    }
}

pub(super) fn emit(
    out: &mut String,
    p: &Proof<'_>,
    reader: u64,
    mut work: Vec<usize>,
) -> Option<()> {
    let ir = p.program;
    let mut needed = BTreeSet::new();
    while let Some(i) = work.pop() {
        if needed.insert(i) {
            match ir.functions[i].equations.as_ref().ok()? {
                Equations::Return(v) => calls(v, &mut work),
                Equations::Cases(arms) => {
                    for v in arms {
                        calls(v, &mut work);
                    }
                }
            }
        }
    }
    let order = p
        .order
        .iter()
        .copied()
        .filter(|i| needed.contains(i))
        .collect::<Vec<_>>();
    if order.len() != needed.len() {
        return None;
    }
    let ns = format!("HaleIR.Equations{reader}");
    let mut rules = String::new();
    for k in hale_types::proof::structural::families(ir, &order) {
        writeln!(out, "def lift{k} : D{k} → {ns}.D{k}").unwrap();
        for (tag, (_, fields)) in ir.families[k].variants.iter().enumerate() {
            let args = (0..fields.len())
                .map(|j| format!(" x{j}"))
                .collect::<String>();
            let mapped = fields
                .iter()
                .enumerate()
                .map(|(j, t)| format!(" {}", lift(*t, format!("x{j}"))))
                .collect::<String>();
            writeln!(out, "  | .c{tag}{args} => .c{tag}{mapped}").unwrap();
        }
        write!(rules, ", lift{k}, apply_ite lift{k}").unwrap();
    }
    for i in order {
        let f = &ir.functions[i];
        let (bind, args) = caller::arguments(&f.inputs);
        let mapped = f
            .inputs
            .iter()
            .enumerate()
            .map(|(j, t)| format!(" {}", lift(*t, format!("x{j}"))))
            .collect::<String>();
        let result = lift(f.result, format!("(f{i}{args})"));
        writeln!(
            out,
            "theorem commute{i}{bind} : {result} = {ns}.f{i}{mapped} := by"
        )
        .unwrap();
        if matches!(f.equations, Ok(Equations::Cases(_))) {
            let tail = (1..f.inputs.len())
                .map(|j| format!(" x{j}"))
                .collect::<String>();
            let generalize = if tail.is_empty() {
                tail
            } else {
                format!(" generalizing{tail}")
            };
            writeln!(out, "  induction x0{generalize}").unwrap();
        }
        writeln!(out, "  all_goals simp only [f{i}, {ns}.f{i}{rules}, *]").unwrap();
        write!(rules, ", commute{i}").unwrap();
    }
    Some(())
}
