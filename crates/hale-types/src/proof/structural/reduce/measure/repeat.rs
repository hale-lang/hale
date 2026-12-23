//! Find a uniform constructor, independent of what the reader inspects.
//! Compare complete cells after substituting each actual call's arguments.
//! A heterogeneous prefix can still have an ordinary countdown proof.
use super::*;

struct Cells<'a> {
    ir: &'a Program,
    steps: &'a [Increment],
    built: Vec<Value>,
    fuel: usize,
}

impl Cells<'_> {
    // In a helper with n inputs, slot n stands for the new suffix.
    // It cannot collide with a helper argument or depend on the reader.
    fn specialize(&mut self, index: usize, args: &[Value], suffix: usize) -> Option<Value> {
        for arg in args {
            spend(&mut self.fuel, size(arg)).ok()?;
        }
        let mut vars = args.to_vec();
        vars.push(Slot(suffix));
        bind_with(
            Reduction::Conversion,
            self.built.get(index)?,
            &vars,
            &mut self.fuel,
        )
        .ok()
    }

    fn collect(
        &mut self,
        v: &Value,
        input: usize,
        suffix: usize,
        cell: &mut Option<Value>,
    ) -> Option<()> {
        spend(&mut self.fuel, 1).ok()?;
        let (prior, here) = match v {
            Slot(i) if *i == input => return Some(()),
            Branch(_, _, a, b) => {
                self.collect(a, input, suffix, cell)?;
                return self.collect(b, input, suffix, cell);
            }
            Construct(family, tag, fields) => {
                let types = &self.ir.families[*family].variants[*tag].1;
                let tail = types.iter().position(|t| *t == Sort::Data(*family))?;
                spend(&mut self.fuel, size(v)).ok()?;
                let mut xs = fields.clone();
                xs[tail] = Slot(suffix);
                (&fields[tail], Construct(*family, *tag, xs))
            }
            Apply(i, args) => {
                let j = self.steps.iter().position(|s| s.function == *i)?;
                let k = self.steps[j].input;
                (&args[k], self.specialize(j, args, suffix)?)
            }
            _ => return None,
        };
        if let Some(known) = cell {
            if *known != here {
                return None;
            }
        } else {
            *cell = Some(here);
        }
        self.collect(prior, input, suffix, cell)
    }
}

pub(super) fn discover(
    ir: &Program,
    steps: &[Increment],
    root: usize,
    args: &[Value],
    arity: usize,
) -> Option<Repetition> {
    let mut cells = Cells {
        ir,
        steps,
        built: vec![],
        fuel: 32768,
    };
    for step in steps {
        let f = &ir.functions[step.function];
        let Equations::Return(v) = f.equations.as_ref().ok()? else {
            return None;
        };
        let mut cell = None;
        cells.collect(v, step.input, f.inputs.len(), &mut cell)?;
        cells.built.push(cell?);
    }
    let result = cells.specialize(root, args, arity)?;
    Some(Repetition {
        cells: cells.built,
        result,
    })
}
