//! Propagate a word observation of a sequence across a straight-line
//! builder. A builder may accumulate into any one argument. The accepted
//! equation has to mention the same observer and the same original tail.
use super::*;

fn plain(x: &Value) -> bool {
    match x {
        Slot(_) | Lit(_) => true,
        Binary(_, a, b) => plain(a) && plain(b),
        _ => false,
    }
}

fn plus(a: Value, b: Value) -> Value {
    match (a, b) {
        (Lit(0), x) | (x, Lit(0)) => x,
        (Lit(x), Lit(y)) => Lit(x.wrapping_add(y)),
        (x, y) => Binary(Op::Add, x.into(), y.into()),
    }
}

struct Scan<'a> {
    ir: &'a Program,
    observer: usize,
    family: usize,
    steps: Vec<Increment>,
    fuel: usize,
}

impl Scan<'_> {
    // Acyclicity and resolved argument types were checked by visit.
    fn helper(&mut self, f: usize, depth: u8) -> Option<usize> {
        if let Some(i) = self.steps.iter().position(|s| s.function == f) {
            return Some(i);
        }
        let fun = &self.ir.functions[f];
        let mut source = None;
        for (i, t) in fun.inputs.iter().enumerate() {
            match t {
                Sort::Word => {}
                Sort::Data(k) if *k == self.family && source.is_none() => source = Some(i),
                _ => return None,
            }
        }
        let input = source?;
        let Equations::Return(v) = fun.equations.as_ref().ok()? else {
            return None;
        };
        // One optional decision per definition. Its branches can call
        // other guarded definitions whose increments are already known.
        let delta = if let Branch(op, test, a, b) = v {
            if !test.iter().all(plain) {
                return None;
            }
            spend(&mut self.fuel, size(&test[0]) + size(&test[1])).ok()?;
            let yes = self.change(a, input, depth)?;
            let no = self.change(b, input, depth)?;
            Branch(*op, test.clone(), yes.into(), no.into())
        } else {
            self.change(v, input, depth)?
        };
        if size(&delta) > 1024 {
            return None;
        }
        let index = self.steps.len();
        self.steps.push(Increment {
            function: f,
            input,
            delta,
        });
        Some(index)
    }

    fn change(&mut self, v: &Value, source: usize, depth: u8) -> Option<Value> {
        spend(&mut self.fuel, 1).ok()?;
        let d = depth.checked_sub(1)?;
        match v {
            Slot(i) if *i == source => Some(Lit(0)),
            Construct(k, tag, fields) if *k == self.family => {
                let Equations::Cases(rows) =
                    self.ir.functions[self.observer].equations.as_ref().ok()?
                else {
                    return None;
                };
                // Read the actual observer arm. Slot zero is the input
                // value and the constructor fields follow in source order.
                let Binary(Op::Add, left, weight) = &rows[*tag] else {
                    return None;
                };
                let Apply(f, args) = &**left else { return None };
                let [Slot(t)] = args.as_slice() else {
                    return None;
                };
                if *f != self.observer || !plain(weight) {
                    return None;
                }
                let prior = self.change(fields.get(t.checked_sub(1)?)?, source, d)?;
                spend(&mut self.fuel, size(v)).ok()?;
                let mut vars = vec![Slot(source)];
                vars.extend_from_slice(fields);
                let charge = bind(weight, &vars, &mut self.fuel).ok()?;
                plain(&charge).then(|| plus(prior, charge))
            }
            Apply(f, args) => {
                let j = self.helper(*f, d)?;
                let k = self.steps[j].input;
                if args.iter().enumerate().any(|(i, x)| i != k && !plain(x)) {
                    return None;
                }
                let prior = self.change(&args[k], source, d)?;
                let extra = bind_with(
                    Reduction::Conversion,
                    &self.steps[j].delta,
                    args,
                    &mut self.fuel,
                )
                .ok()?;
                Some(plus(prior, extra))
            }
            _ => None,
        }
    }
}

pub(super) fn discover(ir: &Program, target: usize, spec: usize) -> Option<Measure> {
    let def = |i: usize| match ir.functions[i].equations.as_ref().ok()? {
        Equations::Return(v) => Some(v),
        _ => None,
    };
    let Apply(h, xs) = def(target)? else {
        return None;
    };
    let [Apply(root, args)] = xs.as_slice() else {
        return None;
    };
    let [Sort::Data(family)] = ir.functions[*h].inputs.as_slice() else {
        return None;
    };
    let Binary(Op::Add, base, expected) = def(spec)? else {
        return None;
    };
    if **base != Apply(*h, vec![Slot(0)]) || !plain(expected) {
        return None;
    }
    let mut scan = Scan {
        ir,
        observer: *h,
        family: *family,
        steps: vec![],
        fuel: 32768,
    };
    let j = scan.helper(*root, 64)?;
    let step = &scan.steps[j];
    if args[step.input] != Slot(0)
        || args
            .iter()
            .enumerate()
            .any(|(i, x)| i != step.input && !plain(x))
    {
        return None;
    }
    let actual = bind_with(Reduction::Conversion, &step.delta, args, &mut scan.fuel).ok()?;
    let mut laws = vec![];
    if actual != **expected && !bit_law(&actual, expected, false, &mut laws) {
        return None;
    }
    Some(Measure {
        observer: *h,
        steps: scan.steps,
        laws,
    })
}
