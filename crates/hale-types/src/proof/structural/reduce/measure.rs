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

// Carry a query into a helper only if substituting its actual
// arguments recovers the exact caller expression. An unchanged
// literal need not specialize the whole helper to that literal.
fn transport(term: &Value, args: &[Value]) -> Option<Value> {
    if matches!(term, Lit(_)) {
        return Some(term.clone());
    }
    if let Some(i) = args.iter().position(|arg| arg == term) {
        return Some(Slot(i));
    }
    let Binary(op, x, y) = term else {
        return None;
    };
    Some(Binary(
        *op,
        transport(x, args)?.into(),
        transport(y, args)?.into(),
    ))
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
    fn helper(&mut self, f: usize, args: &[Value], query: &[Value], depth: u8) -> Option<usize> {
        let mut parameters = Vec::new();
        for q in query {
            spend(&mut self.fuel, size(q)).ok()?;
            let local = transport(q, args)?;
            if bind_with(Reduction::Conversion, &local, args, &mut self.fuel).ok()? != *q {
                return None;
            }
            parameters.push(local);
        }
        if let Some(i) = self.steps.iter().position(|s| s.function == f) {
            return (self.steps[i].parameters == parameters).then_some(i);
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
            let yes = self.change(a, input, &parameters, depth)?;
            let no = self.change(b, input, &parameters, depth)?;
            Branch(*op, test.clone(), yes.into(), no.into())
        } else {
            self.change(v, input, &parameters, depth)?
        };
        if size(&delta) > 1024 {
            return None;
        }
        let index = self.steps.len();
        self.steps.push(Increment {
            function: f,
            input,
            parameters,
            delta,
        });
        Some(index)
    }

    fn change(&mut self, v: &Value, source: usize, query: &[Value], depth: u8) -> Option<Value> {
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
                // Constructor fields follow the original value and all
                // observer parameters. Every recursive call must keep
                // those parameters unchanged.
                let Binary(Op::Add, a, b) = &rows[*tag] else {
                    return None;
                };
                let (args, weight) = match (&**a, &**b) {
                    (Apply(f, args), w) | (w, Apply(f, args)) if *f == self.observer => (args, w),
                    _ => return None,
                };
                let [Slot(t), rest @ ..] = args.as_slice() else {
                    return None;
                };
                if rest.len() != query.len()
                    || rest.iter().enumerate().any(|(i, v)| *v != Slot(i + 1))
                {
                    return None;
                }
                let prior =
                    self.change(fields.get(t.checked_sub(args.len())?)?, source, query, d)?;
                if !plain(weight)
                    && !matches!(weight,
                    Branch(Compare::Eq, test, yes, no) if test.iter().all(plain) && plain(yes) && plain(no))
                {
                    return None;
                }
                spend(&mut self.fuel, size(v)).ok()?;
                let mut vars = vec![Slot(source)];
                vars.extend_from_slice(query);
                vars.extend_from_slice(fields);
                let charge = bind(weight, &vars, &mut self.fuel).ok()?;
                plain(&charge).then(|| plus(prior, charge))
            }
            Apply(f, args) => {
                let j = self.helper(*f, args, query, d)?;
                let k = self.steps[j].input;
                if args.iter().enumerate().any(|(i, x)| i != k && !plain(x)) {
                    return None;
                }
                let prior = self.change(&args[k], source, query, d)?;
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
    let [Apply(root, args), query @ ..] = xs.as_slice() else {
        return None;
    };
    let [Sort::Data(family), types @ ..] = ir.functions[*h].inputs.as_slice() else {
        return None;
    };
    let Binary(Op::Add, base, expected) = def(spec)? else {
        return None;
    };
    if !types.iter().all(|t| *t == Sort::Word) || !query.iter().all(plain) {
        return None;
    }
    let mut original = vec![Slot(0)];
    original.extend_from_slice(query);
    if **base != Apply(*h, original) || !plain(expected) {
        return None;
    }
    let mut scan = Scan {
        ir,
        observer: *h,
        family: *family,
        steps: vec![],
        fuel: 32768,
    };
    let j = scan.helper(*root, args, query, 64)?;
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
