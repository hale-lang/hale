//! An initialized writer followed by a reader. A fixed register is
//! justified at entry and by *each* recursive successor. Recompute the
//! projected rows under just those substitutions. The emitted induction
//! must still match the original equations and the decoded frames.
use super::*;

pub struct Framed {
    /// The prefix belongs to the caller of both stages, without a
    /// separate writer return or a standalone writer symbol.
    pub inline: bool,
    /// A single retained helper supplies the seed at all leaves.
    pub terminal: usize,
    /// In the helper's own slots, before the caller specializes fixed
    /// words. Only a hint for a checked native plan.
    pub symbolic_terminal: Option<Terminal>,
    pub middle: usize,
    pub prefix: Vec<Piece>,
    pub worker: usize,
    pub initial: Vec<i64>,
    /// Positional, starting with the first argument after the input.
    pub fixed: Vec<bool>,
    pub arms: Vec<Frame>,
}

pub struct Frame {
    /// Appended after the recursive return or terminal helper, in
    /// construction order (the innermost constructor comes first).
    pub pieces: Vec<Piece>,
    pub arguments: Vec<Value>,
    /// None denotes recursion on the immediate child.
    pub terminal: Option<Terminal>,
}

pub struct Terminal {
    pub function: usize,
    pub empty: usize,
    pub pieces: Vec<Piece>,
}

struct Search<'a> {
    p: &'a Program,
    output: usize,
    fuel: usize,
}

impl Search<'_> {
    // Resolve pure scalar calls by conversion alone. Keep the register
    // slots of the enclosing writer, including in the terminal helper.
    fn scalar(&mut self, v: &Value) -> Option<Value> {
        spend(&mut self.fuel, size(v)).ok()?;
        let value = reduce_with(
            Reduction::Conversion,
            self.p,
            v.clone(),
            None,
            DEPTH,
            &mut self.fuel,
        )
        .ok()?;
        fn pure(x: &Value) -> bool {
            match x {
                Slot(_) | Lit(_) => true,
                Binary(_, a, b) => pure(a) && pure(b),
                Branch(_, t, a, b) => t.iter().all(pure) && pure(a) && pure(b),
                _ => false,
            }
        }
        pure(&value).then_some(value)
    }

    fn strip<'a>(&mut self, mut v: &'a Value) -> Option<(Vec<Piece>, &'a Value)> {
        let mut pieces = Vec::new();
        let data = Sort::Data(self.output);
        loop {
            spend(&mut self.fuel, 1).ok()?;
            if pieces.len() >= usize::from(DEPTH) {
                return None;
            }
            match v {
                Construct(k, tag, xs) if *k == self.output && !xs.is_empty() => {
                    let [word, tail] = xs.as_slice() else {
                        return None;
                    };
                    pieces.push(Piece::Push(*tag, self.scalar(word)?));
                    v = tail;
                }
                Apply(i, xs) if self.p.functions[*i].inputs == [Sort::Word, data] => {
                    let f = &self.p.functions[*i];
                    let Ok(Equations::Return(Construct(k, tag, fields))) = &f.equations else {
                        return None;
                    };
                    let [head, Slot(1)] = fields.as_slice() else {
                        return None;
                    };
                    let [word, tail] = xs.as_slice() else {
                        return None;
                    };
                    if *k != self.output || f.result != data || !transport::independent(head, 1) {
                        return None;
                    }
                    let w = bind_with(
                        Reduction::Conversion,
                        head,
                        std::slice::from_ref(word),
                        &mut self.fuel,
                    )
                    .ok()?;
                    pieces.push(Piece::Copy);
                    pieces.push(Piece::Push(*tag, self.scalar(&w)?));
                    v = tail;
                }
                _ => break,
            }
        }
        pieces.reverse();
        // In addition to the return of each inlined helper, the
        // enclosing arena returns its own deep copy.
        pieces.push(Piece::Copy);
        Some((pieces, v))
    }

    fn terminal(&mut self, i: usize, args: &[Value]) -> Option<Terminal> {
        let f = &self.p.functions[i];
        let Ok(Equations::Return(body)) = &f.equations else {
            return None;
        };
        if f.inputs.len() != args.len()
            || f.inputs.iter().any(|s| *s != Sort::Word)
            || f.result != Sort::Data(self.output)
        {
            return None;
        }
        let expanded = bind_with(Reduction::Conversion, body, args, &mut self.fuel).ok()?;
        let (pieces, end) = self.strip(&expanded)?;
        let Construct(k, empty, fields) = end else {
            return None;
        };
        (*k == self.output && fields.is_empty()).then_some(Terminal {
            function: i,
            empty: *empty,
            pieces,
        })
    }

    fn arm(&mut self, worker: usize, body: &Value, recursive: bool) -> Option<Frame> {
        let (pieces, tail) = self.strip(body)?;
        let Apply(i, args) = tail else { return None };
        let args = if recursive {
            let arity = self.p.functions[worker].inputs.len();
            if *i != worker || args.len() != arity || args.first()? != &Slot(arity + 1) {
                return None;
            }
            &args[1..]
        } else {
            // The linked terminal has the same scalar signature as
            // the worker, without the worker's leading data pointer.
            if args.len() + 1 != self.p.functions[worker].inputs.len() {
                return None;
            }
            &args[..]
        };
        let arguments = args
            .iter()
            .map(|w| self.scalar(w))
            .collect::<Option<Vec<_>>>()?;
        let terminal = if recursive {
            None
        } else {
            Some(self.terminal(*i, &arguments)?)
        };
        Some(Frame {
            pieces,
            arguments,
            terminal,
        })
    }
}

pub fn writer(p: &Program, adapter: usize) -> Option<Framed> {
    let f = p.functions.get(adapter)?;
    let ([Sort::Data(input)], Sort::Data(middle), Ok(Equations::Return(source))) =
        (f.inputs.as_slice(), &f.result, &f.equations)
    else {
        return None;
    };
    project(p, *input, *middle, source, false)
}

pub(super) fn project(
    p: &Program,
    input: usize,
    middle: usize,
    source: &Value,
    inline: bool,
) -> Option<Framed> {
    let mut search = Search {
        p,
        output: middle,
        fuel: NORMALIZATION,
    };
    let (mut prefix, tail) = search.strip(source)?;
    if inline {
        // The prefix feeds the reader in the same frame. Only calls
        // inside that expression return copies of the intermediate.
        prefix.pop()?;
    }
    let Apply(worker, xs) = tail else { return None };
    let [Slot(0), init @ ..] = xs.as_slice() else {
        return None;
    };
    let w = &p.functions[*worker];
    let Ok(Equations::Cases(bodies)) = &w.equations else {
        return None;
    };
    let variants = &p.families[input].variants;
    if init.is_empty()
        || init.len() > CONTEXT
        || w.inputs.len() != xs.len()
        || w.inputs[0] != Sort::Data(input)
        || w.inputs[1..].iter().any(|s| *s != Sort::Word)
        || w.result != Sort::Data(middle)
        || variants.len() != bodies.len()
        || !linear(p, middle)
    {
        return None;
    }
    let initial = init
        .iter()
        .map(|x| if let Lit(n) = x { Some(*n) } else { None })
        .collect::<Option<Vec<_>>>()?;
    let mut fixed = vec![true; init.len()];
    let mut recursive = false;
    let mut terminal = None;
    for ((_, fields), body) in variants.iter().zip(bodies) {
        match fields.as_slice() {
            [] => (),
            [Sort::Word, Sort::Data(k)] if *k == input => {
                recursive = true;
                let step = search.arm(*worker, body, true)?;
                for (j, v) in step.arguments.iter().enumerate() {
                    fixed[j] &= *v == Slot(j + 1);
                }
            }
            _ => return None,
        }
    }
    if !recursive {
        return None;
    }
    let mut slots = (0..xs.len() + 2).map(Slot).collect::<Vec<_>>();
    for (j, &keep) in fixed.iter().enumerate() {
        if keep {
            slots[j + 1] = Lit(initial[j]);
        }
    }
    let mut arms = vec![];
    for ((_, fields), body) in variants.iter().zip(bodies) {
        let step = bind_with(Reduction::Conversion, body, &slots, &mut search.fuel).ok()?;
        let arm = search.arm(*worker, &step, !fields.is_empty())?;
        if let Some(end) = &arm.terminal {
            if terminal
                .replace(end.function)
                .is_some_and(|old| old != end.function)
            {
                return None;
            }
        }
        arms.push(arm);
    }
    // Spend only remaining fuel on the hint. Exhaustion here must not
    // reject an otherwise complete projection.
    let terminal = terminal?;
    let args = (0..initial.len()).map(Slot).collect::<Vec<_>>();
    let symbolic_terminal = search.terminal(terminal, &args);
    Some(Framed {
        inline,
        terminal,
        symbolic_terminal,
        middle: middle,
        prefix,
        worker: *worker,
        initial,
        fixed,
        arms,
    })
}
