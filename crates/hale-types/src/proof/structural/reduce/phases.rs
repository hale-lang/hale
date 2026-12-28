//! Generalize the data registers of a traversal and enumerate reachable
//! literals of one control register. Simultaneous induction over those
//! cases covers arbitrary finite input lengths.
use super::*;

const STATES: usize = 16;

// The two residual calls agree on every state operand. On the right
// the child can first pass through a producer, e.g. a bit sequence.
struct Machine<'a> {
    worker: usize,
    reference: usize,
    input: &'a Value,
    control: usize,
    states: Vec<i64>,
}

impl Machine<'_> {
    fn advance(&mut self, term: &mut Value, children: &[usize], fuel: &mut usize) -> Option<()> {
        spend(fuel, 1).ok()?;
        match term {
            Apply(i, args) if *i == self.worker => {
                let Slot(child) = args[0] else { return None };
                let Lit(phase) = args[self.control] else {
                    return None;
                };
                if !children.contains(&child) {
                    return None;
                }
                if !self.states.contains(&phase) {
                    self.states.push(phase);
                    if self.states.len() > STATES {
                        return None;
                    }
                }
                args[0] = bind(self.input, &[Slot(child)], fuel).ok()?;
                *i = self.reference;
            }
            Apply(_, xs) | Construct(_, _, xs) => {
                for x in xs {
                    self.advance(x, children, fuel)?;
                }
            }
            Branch(_, tests, a, b) => {
                for x in tests.iter_mut() {
                    self.advance(x, children, fuel)?;
                }
                self.advance(a, children, fuel)?;
                self.advance(b, children, fuel)?;
            }
            Binary(_, a, b) => {
                self.advance(a, children, fuel)?;
                self.advance(b, children, fuel)?;
            }
            Slot(_) | Lit(_) => {}
        }
        Some(())
    }
}

// Prove bit-routing identities for every value of each arithmetic
// subterm. A route can be instantiated at that expression in replay.
// Never identify two different operations or different operands.
fn routes(left: &mut Value, right: &mut Value, first: usize, fuel: &mut usize) -> Option<()> {
    let mut words = Vec::new();
    let mut todo = vec![left, right];
    while let Some(t) = todo.pop() {
        spend(fuel, 1).ok()?;
        match t {
            Binary(Op::Add | Op::Sub | Op::Mul | Op::Rem, _, _) => {
                let k = if let Some(k) = words.iter().position(|x| x == t) {
                    k
                } else {
                    if words.len() == CONTEXT {
                        return None;
                    }
                    words.push(std::mem::replace(t, Slot(0)));
                    words.len() - 1
                };
                *t = Slot(first + k);
            }
            Branch(_, test, yes, no) => {
                todo.extend(test.iter_mut());
                todo.extend([yes.as_mut(), no.as_mut()]);
            }
            Binary(_, x, y) => todo.extend([x.as_mut(), y.as_mut()]),
            Apply(_, args) | Construct(_, _, args) => todo.extend(args.iter_mut()),
            Slot(_) | Lit(_) => {}
        }
    }
    Some(())
}

impl Machine<'_> {
    fn prove(
        &mut self,
        ir: &Program,
        family: usize,
        seeds: &[Value],
        fuel: &mut usize,
    ) -> Option<Derivation> {
        let mut lemmas = vec![];
        while let Some(&phase) = self.states.get(lemmas.len()) {
            let mut args = vec![Slot(0)];
            let mut params = vec![];
            for (k, value) in seeds.iter().enumerate() {
                if k + 1 == self.control {
                    args.push(Lit(phase));
                } else {
                    params.push((Sort::Word, value.clone()));
                    args.push(Slot(params.len()));
                }
            }
            let left = Apply(self.worker, args.clone());
            args[0] = self.input.clone();
            let right = Apply(self.reference, args);
            let mut bits = Vec::new();
            for (tag, (_, fields)) in ir.families[family].variants.iter().enumerate() {
                let n = 1 + params.len();
                let children: Vec<_> = fields
                    .iter()
                    .enumerate()
                    .filter_map(|(k, ty)| (*ty == Sort::Data(family)).then_some(n + k))
                    .collect();
                let mut slots = vec![Construct(
                    family,
                    tag,
                    (n..n + fields.len()).map(Slot).collect(),
                )];
                slots.extend((1..n).map(Slot));
                let mut eval = |v| {
                    let x = bind(v, &slots, fuel).ok()?;
                    reduce_with(Reduction::Phase(None, &[]), ir, x, None, DEPTH, fuel).ok()
                };
                let mut a = eval(&left)?;
                let mut b = eval(&right)?;
                self.advance(&mut a, &children, fuel)?;
                routes(&mut a, &mut b, n + fields.len(), fuel)?;
                if !equal(&a, &b, &mut bits) {
                    return None;
                }
            }
            lemmas.push(Lemma {
                left,
                right,
                params,
                bits,
                guarded: vec![],
            });
        }
        (lemmas.len() > 1).then_some(Derivation::Phases(lemmas))
    }
}

pub(super) fn discover(
    ir: &Program,
    target: usize,
    spec: usize,
    why: &mut Failure,
) -> Option<Derivation> {
    let [Sort::Data(family)] = ir.functions[target].inputs[..] else {
        return None;
    };
    if !matches!(ir.functions[target].result, Sort::Data(_)) {
        return None;
    }
    let mut fuel = NORMALIZATION;
    let lemma = normal(ir, target, spec, &mut fuel).ok()?;
    let (Apply(f, xs), Apply(g, ys)) = (&lemma.left, &lemma.right) else {
        return None;
    };
    let ([Slot(0), seeds @ ..], [input, rest @ ..]) = (&xs[..], &ys[..]) else {
        return None;
    };
    if f == g
        || seeds != rest
        || !(1..=CONTEXT).contains(&seeds.len())
        || !seeds.iter().all(|v| matches!(v, Lit(_)))
        || !ir.functions[*f].inputs[1..]
            .iter()
            .all(|t| *t == Sort::Word)
        || !matches!(input, Slot(0) | Apply(..))
    {
        return None;
    }
    for (j, v) in seeds.iter().enumerate() {
        let Lit(initial) = v else { return None };
        let mut machine = Machine {
            worker: *f,
            reference: *g,
            input,
            control: j + 1,
            states: vec![*initial],
        };
        if let Some(proof) = machine.prove(ir, family, seeds, &mut fuel) {
            return Some(proof);
        }
        if machine.states.len() > STATES {
            why.note_limit("structural_phases", STATES, machine.states.len());
        }
    }
    None
}
