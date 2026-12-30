//! A local observation of one row in an inductive map. Keep calls on
//! children separate from the words. Branch tables need one common
//! masked input. Straight-line fields may use several payload words.
use super::*;

pub struct Row {
    pub tag: usize,
    /// More constructed rows between this record and its recursive result.
    pub following: Vec<(usize, Vec<Option<Value>>)>,
    /// A closed child constructed at termination, without a recursive call.
    pub suffix: Option<(usize, Vec<Option<Value>>)>,
    pub fields: Vec<Option<Value>>,
    /// Input slot one in the projected fields denotes the masked word.
    pub window: Option<(i64, Vec<Option<Value>>)>,
    /// Typed output expressions indexed by the original payload slots.
    pub routed: Option<Vec<Option<Term>>>,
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

// Read the output spine in source order and require exactly one
// recursive edge, on the input child. Pure word expressions on a
// multi-row path are checked symbolically, without a finite table.
fn following(
    p: &Program,
    member: usize,
    output: usize,
    child: usize,
    mut v: &Value,
    fuel: &mut usize,
) -> Option<Vec<(usize, Vec<Option<Value>>)>> {
    let mut result = Vec::new();
    while let Construct(k, tag, xs) = v {
        spend(fuel, 1 + xs.len()).ok()?;
        if *k != output {
            return None;
        }
        let mut next = None;
        let mut fields = Vec::new();
        for (t, x) in p.families[*k].variants[*tag].1.iter().zip(xs) {
            if *t == Sort::Word {
                fields.push(Some(x.clone()));
            } else {
                next = Some(x);
                fields.push(None);
            }
        }
        result.push((*tag, fields));
        v = next?;
    }
    matches!(v,Apply(i,args) if *i==member && *args==[Slot(child)]).then_some(result)
}

fn straight(x: &Value, input: usize) -> bool {
    match x {
        Slot(i) => *i == input,
        Lit(_) => true,
        Binary(op, a, b) => *op != Op::Rem && straight(a, input) && straight(b, input),
        _ => false,
    }
}

// Keep the slot indices used by Row.words, including the position of
// a recursive link. A pointer cannot supply a scalar expression.
fn routes(
    p: &Program,
    slots: &[Sort],
    fields: &[Option<Value>],
    fuel: &mut usize,
) -> Option<Vec<Option<Term>>> {
    let mut names: Vec<_> = slots
        .iter()
        .enumerate()
        .map(|(i, s)| if *s == Sort::Word { i + 1 } else { usize::MAX })
        .collect();
    let mut result = Vec::new();
    for field in fields {
        let Some(v) = field else {
            result.push(None);
            continue;
        };
        let v = reduce_with(Reduction::Conversion, p, v.clone(), None, DEPTH, fuel).ok()?;
        let t = word(&v, &mut names)?;
        if names.len() != slots.len() || t.nodes() > 256 || !crate::proof::bits::supported(&t) {
            return None;
        }
        result.push(Some(t));
    }
    Some(result)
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
        if *k != output || (child.is_some() && !types.contains(&Sort::Data(output))) {
            return None;
        }
        let mut fields = vec![];
        let mut suffix = None;
        let mut more = Vec::new();
        for (t, v) in types.iter().zip(values) {
            if *t == Sort::Word {
                fields.push(Some(v.clone()));
            } else if let Some(j) = child {
                more = following(program, member, output, j + 1, v, &mut fuel)?;
                fields.push(None);
            } else if let Construct(family, t, args) = v {
                if !slots.is_empty()
                    || *family != output
                    || program.families[output].variants[*t]
                        .1
                        .iter()
                        .any(|t| *t != Sort::Word)
                {
                    return None;
                }
                suffix = Some((*t, args.iter().cloned().map(Some).collect()));
                fields.push(None);
            } else {
                return None;
            }
        }
        let mut routed = None;
        let window = if !more.is_empty() {
            if !matches!(slots.as_slice(), [Sort::Word, Sort::Data(_)])
                || !fields
                    .iter()
                    .chain(more.iter().flat_map(|(_, fs)| fs))
                    .flatten()
                    .all(|x| straight(x, 1))
            {
                return None;
            }
            None
        } else if slots.is_empty() {
            None
        } else {
            let window = (|| {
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
            })();
            if window.is_none() {
                let inputs = slots.iter().filter(|s| **s == Sort::Word).count();
                if inputs < 2 && fields.iter().flatten().count() < 2 {
                    return None;
                }
                routed = Some(routes(program, slots, &fields, &mut fuel)?);
            }
            window
        };
        rows.push(Row {
            tag: *tag,
            following: more,
            suffix,
            fields,
            window,
            routed,
        });
    }
    (rows.len() == arms.len()).then_some(rows)
}

mod accumulator;
pub use accumulator::{accumulator, lookup, Accumulator, Lookup, Scalar};
mod builder;
pub use builder::{Choice, Helper, Piece, Writer};
mod machine;
pub use machine::{machine, register_pair, register_pass, Forward, Machine, RegisterPass, Step};

/// A reference of the form observe(read(input), room). Only the
/// reader runs as a second implementation. The observer is an
/// ordinary projected definition, including all its terminal cases.
#[derive(Debug)]
pub struct ObservedReader {
    pub adapter: usize,
    pub observer: usize,
    pub machine: Machine,
}

pub(crate) fn observed_reader(proof: &Proof<'_>) -> Option<ObservedReader> {
    let p = proof.program;
    let r = proof.spec.1;
    let bound = proof.capacity.as_ref()?;
    let f = &p.functions[r];
    let Ok(Equations::Return(Apply(observer, args))) = &f.equations else {
        return None;
    };
    let [Apply(adapter, xs), Slot(1)] = args.as_slice() else {
        return None;
    };
    let data = Sort::Data(proof.family);
    if bound.subject != r
        || bound.budget != 1
        || f.inputs != [data, Sort::Word]
        || xs != &[Slot(0)]
        || p.functions[*adapter].inputs != [data]
        || p.functions[*adapter].result != f.result
        || p.functions[*observer].inputs != [f.result, Sort::Word]
        || p.functions[*observer].result != f.result
    {
        return None;
    }
    let m = machine(p, *adapter)?;
    (m.forwarded == 0).then_some(ObservedReader {
        adapter: *adapter,
        observer: *observer,
        machine: m,
    })
}

/// A return of outer(inner(x), words...). No source or caller can replace either
/// retained stage. Both must be maps on the very same intermediate type.
pub struct Composition {
    pub inner: usize,
    pub outer: usize,
    pub middle: usize,
    pub first: Producer,
    pub second: Reader,
}

pub enum Producer {
    Map(Vec<Row>),
    Writer(Writer),
    Framed(Framed),
    Forwarded(Forward),
    Registers(RegisterPass),
}

pub enum Reader {
    Map(Vec<Row>),
    Initialized(Machine),
    Guarded(Forward),
    Registers(RegisterPass),
}

impl Composition {
    pub fn worker(&self) -> usize {
        match &self.second {
            Reader::Map(_) | Reader::Guarded(_) | Reader::Registers(_) => self.outer,
            Reader::Initialized(m) => m.worker,
        }
    }
}

pub fn composition(
    p: &Program,
    member: usize,
    retained: impl Fn(&str) -> bool,
) -> Option<Composition> {
    let f = &p.functions[member];
    let Ok(Equations::Return(Apply(outer, xs))) = &f.equations else {
        return None;
    };
    let [Apply(inner, ys), words @ ..] = xs.as_slice() else {
        return None;
    };
    let Sort::Data(middle) = p.functions[*inner].result else {
        return None;
    };
    if let Some((first, second)) = register_pair(p, member) {
        return Some(Composition {
            inner: *inner,
            outer: *outer,
            middle,
            first: Producer::Registers(first),
            second: Reader::Registers(second),
        });
    }
    if p.functions[*outer].inputs.first() != Some(&Sort::Data(middle))
        || p.functions[*outer].inputs.get(1..)? != f.inputs.get(1..)?
        || words.len() + 1 != f.inputs.len()
        || words
            .iter()
            .enumerate()
            .any(|(j, w)| *w != Slot(j + 1) || f.inputs[j + 1] != Sort::Word)
        || p.functions[*outer].result != f.result
    {
        return None;
    }
    if !words.is_empty()
        && p.functions[*inner].inputs == f.inputs
        && ys.first() == Some(&Slot(0))
        && ys[1..] == *words
    {
        let first = machine::forward(p, *inner, None)?;
        let prior = (first.slot, first.value, first.empty);
        let second = machine::forward(p, *outer, Some(prior))?;
        return Some(Composition {
            inner: *inner,
            outer: *outer,
            middle,
            first: Producer::Forwarded(first),
            second: Reader::Guarded(second),
        });
    }
    if ys != &[Slot(0)] || p.functions[*inner].inputs != f.inputs.get(..1)? {
        // The caller may construct a prefix directly on the recursive
        // result and pass it to a closed initializer. Do not invent
        // a named producer for the intermediate value.
        let [Sort::Data(input)] = f.inputs.as_slice() else {
            return None;
        };
        let reader = machine(p, *outer)?;
        if reader.forwarded != 0 || !retained(&f.name) {
            return None;
        }
        let w = framed::project(p, *input, middle, &xs[0], true)?;
        if !retained(&p.functions[w.worker].name) || !retained(&p.functions[w.terminal].name) {
            return None;
        }
        return Some(Composition {
            inner: member,
            outer: *outer,
            middle,
            first: Producer::Framed(w),
            second: Reader::Initialized(reader),
        });
    }
    let second = if let Some(rs) = rows(p, *outer) {
        Reader::Map(rs)
    } else {
        Reader::Initialized(machine(p, *outer).filter(|m| m.forwarded == words.len())?)
    };
    let first = if let Some(rs) = rows(p, *inner) {
        Producer::Map(rs)
    } else if matches!(second, Reader::Initialized(_)) {
        if let Some(writer) = builder::writer(p, *inner, &retained) {
            Producer::Writer(writer)
        } else {
            let w = framed::writer(p, *inner)?;
            if !retained(&p.functions[w.worker].name) || !retained(&p.functions[w.terminal].name) {
                return None;
            }
            Producer::Framed(w)
        }
    } else {
        return None;
    };
    Some(Composition {
        inner: *inner,
        outer: *outer,
        middle,
        first,
        second,
    })
}

mod remainder;
pub(crate) use remainder::discover as remainder;
pub use remainder::Remainder;
mod history;
pub use history::{state_guard, Prepend, StateGuard};

mod stream;
pub use stream::{Stream, StreamArm};

mod delivery;
pub(crate) use delivery::{delivered, dispatched};
pub use delivery::{payload_prefix, PrefixArm, PrefixStep, QuotaCase};
mod caller;
pub use caller::{reader_uses, strict_call, Reach, ReaderUse, StrictCall};
mod framed;
pub use framed::{writer as framed_writer, Frame, Framed, Terminal};
mod literals;
pub use literals::{literal_codes, LiteralCodes};

mod tokens;
pub use tokens::{token_codes, FieldCode, TokenCodes};
