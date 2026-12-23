//! Infer what a consumer actually needs from its input families, then
//! propagate those requirements back through producers and wrappers.
//! Facts grow monotonically. Only the final stable pass can be replayed.
use super::{phase, primitive, Bound, Guard, Op, Proof, Proved, Value};
use hale_model::proof::structural::{Equations, Program, Sort};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct Transport {
    /// Besides every recursive child, require the indicated fields only.
    pub fields: BTreeMap<usize, BTreeSet<(usize, usize)>>,
    pub bits: BTreeSet<(usize, usize, usize)>,
    pub states: BTreeMap<usize, phase::State>,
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
    Bit(Bound),
    Computed(Option<phase::Evidence>),
    Input(usize),
    Field(usize),
    Constructor(Vec<(usize, Fact)>),
    Either(Box<Fact>, Box<Fact>),
    Call {
        entry: Option<phase::Evidence>,
        child: Option<usize>,
        premises: Vec<(usize, Fact)>,
    },
}

#[derive(Default)]
struct Needs {
    fields: BTreeMap<usize, BTreeSet<(usize, usize)>>,
    functions: BTreeMap<usize, BTreeSet<usize>>,
    bits: BTreeSet<(usize, usize, usize)>,
    changed: bool,
}

impl Needs {
    fn demand(&mut self, f: usize, input: usize) {
        self.changed |= self.functions.entry(f).or_default().insert(input);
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

    fn fact(&mut self, frame: &mut Arm<'a>, v: &'a Value, sort: Sort) -> Option<Fact> {
        self.fuel = self.fuel.checked_sub(1)?;
        let f = &self.ir.functions[frame.owner];
        let n = f.inputs.len();
        match v {
            Value::Branch(op, test, yes, no) => {
                let mut arm = |flag, body| {
                    frame.guards.push(Guard::new(*op, test, flag));
                    let result = self.fact(frame, body, sort);
                    frame.guards.pop();
                    result.map(Box::new)
                };
                Some(Fact::Either(arm(true, yes)?, arm(false, no)?))
            }
            Value::Slot(i) if *i < n => {
                self.needs.demand(frame.owner, *i);
                Some(Fact::Input(*i))
            }
            Value::Slot(i) => {
                let tag = frame.tag?;
                let Sort::Data(family) = f.inputs[0] else {
                    return None;
                };
                let pos = i.checked_sub(n)?;
                self.field(family, tag, pos)?;
                self.needs.demand(frame.owner, 0);
                Some(Fact::Field(pos))
            }
            _ if sort == Sort::Word => {
                if let Some(rule) = primitive(v, self.proved, &mut self.scalars, &frame.guards) {
                    return Some(Fact::Word(rule));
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
                    self.needs.demand(frame.owner, 0);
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
                    let fact = if self.needs.bits.contains(&(*family, *tag, j)) {
                        match field {
                            Value::Lit(0..=1) => Fact::Bit(Bound::Literal),
                            Value::Binary(Op::BitAnd, _, b) if matches!(**b, Value::Lit(0..=1)) => {
                                Fact::Bit(Bound::MaskRight)
                            }
                            Value::Binary(Op::BitAnd, a, _) if matches!(**a, Value::Lit(0..=1)) => {
                                Fact::Bit(Bound::MaskLeft)
                            }
                            _ => return None,
                        }
                    } else {
                        self.fact(frame, field, ty)?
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
                    let ty = self.ir.functions[*i].inputs[j];
                    premises.push((j, self.fact(frame, &args[j], ty)?));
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
        };
        let f = &self.ir.functions[owner];
        let arms = match f.equations.as_ref().ok()? {
            Equations::Return(body) => vec![self.fact(&mut frame, body, f.result)?],
            Equations::Cases(rows) => rows
                .iter()
                .enumerate()
                .map(|(tag, v)| {
                    frame.tag = Some(tag);
                    self.fact(&mut frame, v, f.result)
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

pub(super) fn discover(p: &Proof<'_>, proved: &Proved) -> Option<(Transport, BTreeSet<usize>)> {
    let c = p.capacity.as_ref()?;
    let cell = c.byte_output(p.program)?;
    let spec = p.spec.1;
    let mut search = Search {
        ir: p.program,
        output: c.result,
        proved,
        needs: Needs::default(),
        scalars: BTreeSet::new(),
        fuel: 131072,
    };
    search.needs.functions.insert(spec, BTreeSet::new());
    search
        .needs
        .fields
        .insert(c.result, BTreeSet::from([(cell.tag, 0), (cell.tag, 1)]));
    for _ in 0..64 {
        search.needs.changed = false;
        let mut functions = vec![];
        // Discover a producer's demand at its consumer, and a consumer's
        // premises at the actual call. Repeat to account for changed
        // arguments and for recursion at the tails of different tags.
        for &owner in p.order.iter().rev() {
            if search.needs.functions.contains_key(&owner) {
                functions.push(search.transfer(owner)?);
            }
        }
        if !search.needs.changed {
            functions.reverse();
            let inputs = search.needs.inputs(spec);
            let states = phase::settle(p.program, spec, &mut functions)?;
            let evidence = Transport {
                states,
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
