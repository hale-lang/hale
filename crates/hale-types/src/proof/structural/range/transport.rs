//! Infer what a consumer actually needs from its input families, then
//! propagate those requirements back through producers and wrappers.
//! Facts grow monotonically. Only the final stable pass can be replayed.
mod index;
use super::{
    indexed, indexed::Requirement as Need, phase, primitive, Bound, Guard, Op, Proof, Proved, Value,
};
use hale_model::proof::structural::{Equations, Program, Sort};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct Transport {
    /// Besides every recursive child, require the indicated fields only.
    pub fields: BTreeMap<usize, BTreeSet<(usize, usize)>>,
    pub contracts: indexed::Contracts,
    pub bits: BTreeSet<(usize, usize, usize)>,
    pub states: BTreeMap<usize, phase::State>,
    pub offsets: bool,
    pub functions: Vec<Transfer>,
    /// Positions of premises still needed at the public reference.
    pub inputs: Vec<usize>,
}

#[derive(Debug)]
pub struct Transfer {
    pub function: usize,
    pub inputs: Vec<usize>,
    pub arms: Vec<Fact>,
}

#[derive(Debug)]
pub enum Fact {
    Word(Bound),
    /// A signed test supplies the upper bound. The proof supplies the lower.
    Narrow(usize, Box<Fact>),
    /// A matching lower guard rules out wrapping below the base.
    Offset {
        gate: usize,
        negated: bool,
        mask_left: bool,
        top: u64,
        shift: Option<u32>,
    },
    Natural,
    Widen(Bound),
    NonnegativeMarker,
    Current(usize),
    Advance(usize),
    Start(Box<Fact>),
    Take(Box<Fact>),
    Bit(Bound),
    HighBit,
    ShiftedBit {
        mask_left: bool,
    },
    Computed(Option<phase::Evidence>),
    Input(usize),
    Field(usize),
    Constructor(Vec<(usize, Fact)>),
    Either(Box<Fact>, Box<Fact>, Need),
    Call {
        entry: Option<phase::Evidence>,
        child: Option<usize>,
        premises: Vec<(usize, Fact)>,
    },
}

#[derive(Default)]
struct Needs {
    contracts: indexed::Contracts,
    fields: BTreeMap<usize, BTreeSet<(usize, usize)>>,
    functions: BTreeMap<usize, BTreeSet<usize>>,
    bits: BTreeSet<(usize, usize, usize)>,
    changed: bool,
    offsets: bool,
}

impl Needs {
    fn demand(&mut self, f: usize, input: usize, kind: Need) -> Option<()> {
        self.changed |= self.functions.entry(f).or_default().insert(input);
        indexed::record(&mut self.contracts.inputs, (f, input), kind)
    }

    fn inputs(&self, f: usize) -> Vec<usize> {
        self.functions[&f].iter().copied().collect()
    }
}

struct Search<'a> {
    ir: &'a Program,
    output: usize,
    proved: &'a Proved,
    needs: Needs,
    scalars: BTreeSet<usize>,
    fuel: usize,
}

struct Arm<'a> {
    owner: usize,
    tag: Option<usize>,
    guards: Vec<Option<Guard<'a>>>,
    uppers: Vec<Option<&'a Value>>,
    floors: Vec<Option<indexed::Floor<'a>>>,
}

impl<'a> Search<'a> {
    // A recursive field must always satisfy the same predicate. A
    // different data family gets its own predicate when consumed.
    fn field(&mut self, family: usize, tag: usize, pos: usize) -> Option<()> {
        if family == self.output {
            // The caller's lossless byte view is fixed. Never silently
            // extend it to include a field of the terminal.
            return self.needs.fields[&family]
                .contains(&(tag, pos))
                .then_some(());
        }
        let fields = self.needs.fields.entry(family).or_insert_with(|| {
            let mut fields = BTreeSet::new();
            for (k, (_, types)) in self.ir.families[family].variants.iter().enumerate() {
                for (j, sort) in types.iter().enumerate() {
                    if *sort == Sort::Data(family) {
                        fields.insert((k, j));
                    }
                }
            }
            fields
        });
        self.needs.changed |= fields.insert((tag, pos));
        Some(())
    }

    fn fact(&mut self, frame: &mut Arm<'a>, v: &'a Value, sort: Sort, want: Need) -> Option<Fact> {
        self.fuel = self.fuel.checked_sub(1)?;
        let f = &self.ir.functions[frame.owner];
        let n = f.inputs.len();
        match v {
            Value::Branch(op, test, yes, no) => {
                let mut arm = |flag, body| {
                    frame.guards.push(Guard::new(*op, test, flag));
                    frame.uppers.push(indexed::upper(*op, test, flag));
                    frame.floors.push(indexed::floor(*op, test, flag));
                    let result = self.fact(frame, body, sort, want);
                    frame.floors.pop();
                    frame.uppers.pop();
                    frame.guards.pop();
                    result.map(Box::new)
                };
                Some(Fact::Either(arm(true, yes)?, arm(false, no)?, want))
            }
            Value::Slot(i) if *i < n => self.input(frame, *i, want),
            Value::Slot(i) => {
                let tag = frame.tag?;
                let Sort::Data(family) = f.inputs[0] else {
                    return None;
                };
                let pos = i.checked_sub(n)?;
                self.field(family, tag, pos)?;
                if family == self.output && want != Need::Selected {
                    return None;
                }
                indexed::record(&mut self.needs.contracts.fields, (family, tag, pos), want)?;
                self.needs.demand(frame.owner, 0, Need::Selected)?;
                Some(Fact::Field(pos))
            }
            Value::Apply(i, _) if want == Need::Nonnegative && self.proved.contains_key(i) => {
                if let Some(bound) = primitive(v, self.proved, &mut self.scalars, &frame.guards) {
                    return Some(Fact::Widen(bound));
                }
                let super::Domain::Word {
                    exception: Some(0..),
                } = self.proved[i].0.domain
                else {
                    return None;
                };
                self.scalars.insert(*i);
                Some(Fact::NonnegativeMarker)
            }
            _ if want == Need::Nonnegative && !matches!(v, Value::Apply(..)) => {
                (indexed::upper_bound(v)? < (1_u64 << 63)).then_some(Fact::Natural)
            }
            _ if sort == Sort::Word && want == Need::Selected => {
                if let Some(rule) = primitive(v, self.proved, &mut self.scalars, &frame.guards) {
                    return Some(Fact::Word(rule));
                }
                if let Some(depth) = frame.uppers.iter().rposition(|x| *x == Some(v)) {
                    self.needs.contracts.signed = true;
                    let lower = self.fact(frame, v, sort, Need::Nonnegative)?;
                    return Some(Fact::Narrow(depth, lower.into()));
                }
                if let Some(offset) = indexed::offset(v, &frame.floors) {
                    self.needs.offsets = true;
                    return Some(offset);
                }
                // Arithmetic can use one-bit payloads only if their
                // producers (or public predicates) establish that width.
                let tag = frame.tag?;
                let Sort::Data(k) = f.inputs[0] else {
                    return None;
                };
                for slot in phase::operands(v)?.into_iter().filter(|j| *j >= n) {
                    if k == self.output {
                        return None;
                    }
                    let pos = slot - n;
                    self.field(k, tag, pos)?;
                    self.needs.changed |= self.needs.bits.insert((k, tag, pos));
                    self.needs.demand(frame.owner, 0, Need::Selected)?;
                }
                Some(Fact::Computed(None))
            }
            Value::Construct(family, tag, fields) => {
                let selected = self
                    .needs
                    .fields
                    .get(family)?
                    .range((*tag, 0)..=(*tag, usize::MAX))
                    .map(|(_, j)| *j)
                    .collect::<Vec<_>>();
                let mut proof = vec![];
                for j in selected {
                    let ty = self.ir.families[*family].variants[*tag].1[j];
                    let field = &fields[j];
                    let kind = self
                        .needs
                        .contracts
                        .fields
                        .get(&(*family, *tag, j))
                        .copied()
                        .unwrap_or(Need::Selected);
                    let fact = if self.needs.bits.contains(&(*family, *tag, j)) {
                        // A bit suffices for either a byte or a signed
                        // lower bound on this same selected word.
                        match field {
                            Value::Lit(0..=1) => Fact::Bit(Bound::Literal),
                            Value::Binary(Op::BitAnd, _, b) if matches!(**b, Value::Lit(0..=1)) => {
                                Fact::Bit(Bound::MaskRight)
                            }
                            Value::Binary(Op::BitAnd, a, _) if matches!(**a, Value::Lit(0..=1)) => {
                                Fact::Bit(Bound::MaskLeft)
                            }
                            // Logical right shift of a word is bounded by the
                            // shifted mask, or by the word width at the top bit.
                            Value::Binary(Op::Shr, _, n) if matches!(**n, Value::Lit(63)) => {
                                Fact::HighBit
                            }
                            Value::Binary(Op::Shr, x, n) => {
                                let Value::Lit(shift @ 0..=62) = **n else {
                                    return None;
                                };
                                let Value::Binary(Op::BitAnd, a, b) = &**x else {
                                    return None;
                                };
                                let fits = |v: &Value| matches!(v, Value::Lit(mask) if (*mask as u64) >> shift <= 1);
                                if !fits(a) && !fits(b) {
                                    return None;
                                }
                                Fact::ShiftedBit { mask_left: fits(a) }
                            }
                            _ => return None,
                        }
                    } else {
                        self.fact(frame, field, ty, kind)?
                    };
                    proof.push((j, fact));
                }
                Some(Fact::Constructor(proof))
            }
            Value::Apply(i, args) => {
                let child = if *i == frame.owner {
                    let Value::Slot(slot) = args.first()? else {
                        return None;
                    };
                    // Projection checked this call's structural descent.
                    if *slot < n || frame.tag.is_none() {
                        return None;
                    }
                    Some(*slot)
                } else {
                    None
                };
                if let std::collections::btree_map::Entry::Vacant(e) =
                    self.needs.functions.entry(*i)
                {
                    e.insert(BTreeSet::new());
                    self.needs.changed = true;
                }
                let mut premises = vec![];
                for j in self.needs.inputs(*i) {
                    premises.push((j, self.premise(frame, *i, args, j)?));
                }
                Some(Fact::Call {
                    child,
                    premises,
                    entry: None,
                })
            }
            _ => None,
        }
    }

    fn transfer(&mut self, owner: usize) -> Option<Transfer> {
        let mut frame = Arm {
            owner,
            tag: None,
            guards: vec![],
            uppers: vec![],
            floors: vec![],
        };
        let f = &self.ir.functions[owner];
        let want = if f.result == Sort::Word {
            Need::Nonnegative
        } else {
            Need::Selected
        };
        let arms = match f.equations.as_ref().ok()? {
            Equations::Return(body) => vec![self.fact(&mut frame, body, f.result, want)?],
            Equations::Cases(rows) => rows
                .iter()
                .enumerate()
                .map(|(tag, v)| {
                    frame.tag = Some(tag);
                    self.fact(&mut frame, v, f.result, want)
                })
                .collect::<Option<_>>()?,
        };
        Some(Transfer {
            function: owner,
            inputs: self.needs.inputs(owner),
            arms,
        })
    }
}

pub(super) fn discover(
    p: &Proof<'_>,
    proved: &Proved,
    order: &[usize],
    spec: usize,
    seed: Option<&Transport>,
    output: usize,
    cell: &super::ByteOutput,
) -> Option<(Transport, BTreeSet<usize>)> {
    let mut search = Search {
        ir: p.program,
        output,
        proved,
        needs: Needs::default(),
        scalars: BTreeSet::new(),
        fuel: 131072,
    };
    search.needs.functions.insert(spec, BTreeSet::new());
    search
        .needs
        .fields
        .insert(output, BTreeSet::from([(cell.tag, 0), (cell.tag, 1)]));
    if let Some(seed) = seed.filter(|_| output != p.family) {
        let k = p.family;
        search.needs.fields.insert(k, seed.fields.get(&k)?.clone());
        search
            .needs
            .bits
            .extend(seed.bits.iter().copied().filter(|key| key.0 == k));
        search.needs.contracts.fields.extend(
            seed.contracts
                .fields
                .iter()
                .filter(|(key, _)| key.0 == k)
                .map(|(key, val)| (*key, *val)),
        );
    }
    for _ in 0..64 {
        search.needs.changed = false;
        let mut functions = vec![];
        // Discover a producer's demand at its consumer, and a consumer's
        // premises at the actual call. Repeat to account for changed
        // arguments and for recursion at the tails of different tags.
        for &owner in order.iter().rev() {
            if search.needs.functions.contains_key(&owner) {
                functions.push(search.transfer(owner)?);
            }
        }
        if !search.needs.changed {
            functions.reverse();
            let inputs = search.needs.inputs(spec);
            let states = phase::settle(p.program, spec, &mut functions)?;
            let evidence = Transport {
                offsets: search.needs.offsets,
                states,
                contracts: search.needs.contracts,
                bits: search.needs.bits,
                fields: search.needs.fields,
                functions,
                inputs,
            };
            return Some((evidence, search.scalars));
        }
    }
    None
}
