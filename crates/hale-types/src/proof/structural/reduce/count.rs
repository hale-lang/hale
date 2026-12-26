//! Derive exact counts from the same constructor equations used by
//! refinement. Count the unique recursive field, independent of any
//! extra payload. A fixed-size suffix or a cyclic alignment is admissible
//! only if every input tag agrees on the transition and terminal count.
use super::*;

#[derive(Debug)]
pub struct MapSize {
    pub worker: usize,
    pub input_tails: Vec<Option<usize>>,
    pub output: usize,
    pub output_tails: Vec<Option<usize>>,
    pub count: MapCount,
}

#[derive(Debug)]
pub enum MapCount {
    Fixed {
        stride: usize,
        suffix: usize,
    },
    /// The phase at each offset, starting with the actual initializer.
    Aligned {
        phases: Vec<i64>,
    },
}

fn agree<T: Eq>(seen: &mut Option<T>, value: T) -> Option<()> {
    if seen.as_ref().is_some_and(|old| *old != value) {
        return None;
    }
    *seen = Some(value);
    Some(())
}

// None as the remainder denotes a terminal constructor. A recursive
// arm must instead end at a call using this arm's own child.
fn segment<'a>(
    mut v: &'a Value,
    output: usize,
    tails: &[Option<usize>],
) -> Option<(usize, Option<&'a Value>)> {
    let mut cells = 0;
    while let Construct(k, tag, fields) = v {
        if *k != output {
            return None;
        }
        let Some(next) = tails[*tag] else {
            return Some((cells, None));
        };
        cells += 1;
        v = &fields[next];
    }
    Some((cells, Some(v)))
}

impl MapSize {
    pub(in super::super) fn discover(p: &Program, reference: usize) -> Option<Self> {
        let f = &p.functions[reference];
        let ([Sort::Data(input), ..], Sort::Data(output)) = (f.inputs.as_slice(), f.result) else {
            return None;
        };
        let (worker, initial) = match f.equations.as_ref().ok()? {
            Equations::Cases(_) => (reference, None),
            Equations::Return(Apply(i, xs)) => match xs.as_slice() {
                [Slot(0)] => (*i, None),
                [Slot(0), Lit(n)] => (*i, Some(*n)),
                _ => return None,
            },
            _ => return None,
        };
        let step = &p.functions[worker];
        if step.inputs.len() != 1 + usize::from(initial.is_some())
            || step.inputs.first() != Some(&Sort::Data(*input))
            || step.result != f.result
            || !matches!(&step.equations, Ok(Equations::Cases(_)))
        {
            return None;
        }
        let input_tails = Capacity::tails(p, *input)?;
        let output_tails = Capacity::tails(p, output)?;
        let mut fuel = NORMALIZATION;
        let mut phase = initial;
        let mut phases = Vec::new();
        let mut suffixes = Vec::new();
        let count = loop {
            let (mut suffix, mut advance) = (None, None);
            for (tag, &tail) in input_tails.iter().enumerate() {
                let arity = p.families[*input].variants[tag].1.len();
                let cell = Construct(*input, tag, (0..arity).map(Slot).collect());
                let mut args = vec![cell];
                args.extend(phase.map(Lit));
                let arm = reduce_with(
                    Reduction::Conversion,
                    p,
                    Apply(worker, args),
                    None,
                    DEPTH,
                    &mut fuel,
                )
                .ok()?;
                let (cells, rest) = segment(&arm, output, &output_tails)?;
                if let Some(child) = tail {
                    let Apply(i, xs) = rest? else { return None };
                    if *i != worker || cells == 0 {
                        return None;
                    }
                    let next = match xs.as_slice() {
                        [Slot(j)] if *j == child && phase.is_none() => None,
                        [Slot(j), Lit(n)] if *j == child && phase.is_some() => Some(*n),
                        _ => return None,
                    };
                    agree(&mut advance, (cells, next))?;
                } else {
                    if rest.is_some() {
                        return None;
                    }
                    agree(&mut suffix, cells)?;
                }
            }
            let (stride, next) = advance?;
            let suffix = suffix?;
            let Some(current) = phase else {
                break MapCount::Fixed { stride, suffix };
            };
            if stride != 1 || phases.len() == CONTEXT || phases.contains(&current) {
                return None;
            }
            phases.push(current);
            suffixes.push(suffix);
            if next == initial {
                let width = phases.len();
                if width < 2
                    || suffixes
                        .iter()
                        .enumerate()
                        .any(|(i, &n)| n != (width - i) % width)
                {
                    return None;
                }
                break MapCount::Aligned { phases };
            }
            phase = next;
        };
        Some(Self {
            worker,
            input_tails,
            output,
            output_tails,
            count,
        })
    }
}
