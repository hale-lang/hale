//! Synthesize a simultaneous induction for a bounded left fold and a
//! reference expressed in terms of independent right-fold summaries.
//! All state, including the summaries of the unprocessed tail, is
//! generalized. No bound on the number of constructors is needed.
use super::*;
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct Modular {
    pub modulus: i64,
    pub fold: usize,
    pub formula: usize,
    pub seeds: Vec<i64>,
    pub summaries: Vec<usize>,
    pub observe: Option<usize>,
    /// Equality of two observations on arbitrary word components.
    /// A recursive step uses the formula's own observation on both sides.
    pub terminal: Option<(usize, BitLaw)>,
    pub cases: Vec<ModularCase>,
}

#[derive(Debug)]
pub struct ModularCase {
    pub fields: usize,
    pub tail: Option<usize>,
    /// One range proof for each summary on the current constructor.
    pub bounds: Vec<Value>,
    /// Actual recursive arguments, excluding the strict tail.
    pub updates: Vec<Value>,
    /// Component equalities after one use of the induction hypothesis.
    pub components: Vec<(Value, Value)>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Atom {
    State(usize),
    Summary(usize),
    Mask(usize, i64),
}

// Compare *integer* polynomials after dropping reductions modulo m.
// This sufficient test avoids assuming an identity from sampled residues.
// The independent replay proves it again over Nat.
type Terms = BTreeMap<Vec<Atom>, u64>;

struct Polynomial {
    terms: Terms,
    upper: i64,
}

impl Polynomial {
    fn atom(v: Atom, upper: i64) -> Self {
        Self {
            terms: Terms::from([(vec![v], 1)]),
            upper,
        }
    }

    fn combine(mut self, op: Op, rhs: Self, fuel: &mut usize) -> Option<Self> {
        if op == Op::Add {
            self.upper = self.upper.checked_add(rhs.upper)?;
            spend(fuel, rhs.terms.len()).ok()?;
            for (term, n) in rhs.terms {
                let value = self.terms.entry(term).or_default();
                *value = value.checked_add(n)?;
            }
            return Some(self);
        }
        let upper = self.upper.checked_mul(rhs.upper)?;
        let mut terms = Terms::new();
        for (x, a) in &self.terms {
            for (y, b) in &rhs.terms {
                spend(fuel, x.len() + y.len() + 1).ok()?;
                let mut term = x.clone();
                term.extend_from_slice(y);
                term.sort_unstable();
                let value = terms.entry(term).or_default();
                *value = value.checked_add(a.checked_mul(*b)?)?;
            }
        }
        Some(Self { terms, upper })
    }
}

struct Scope<'a> {
    summaries: &'a [usize],
    modulus: i64,
    first_field: usize,
    tail: Option<usize>,
    reduce_literals: bool,
}

impl Scope<'_> {
    fn polynomial(&self, v: &Value, fuel: &mut usize) -> Option<Polynomial> {
        spend(fuel, 1).ok()?;
        let m = self.modulus;
        match v {
            Lit(n) if *n >= 0 => {
                // Only the symbolic coefficient may be reduced. The
                // actual machine instruction must fit before reduction.
                let c = if self.reduce_literals { *n % m } else { *n };
                Some(Polynomial {
                    terms: if c == 0 {
                        Terms::new()
                    } else {
                        Terms::from([(vec![], c as u64)])
                    },
                    upper: *n,
                })
            }
            Slot(i) if (1..self.first_field).contains(i) => {
                Some(Polynomial::atom(Atom::State(*i), m - 1))
            }
            Apply(g, xs) if self.summaries.contains(g) && xs.as_slice() == [Slot(self.tail?)] => {
                Some(Polynomial::atom(Atom::Summary(*g), m - 1))
            }
            Binary(Op::BitAnd, x, k) => {
                let (Slot(i), Lit(mask)) = (&**x, &**k) else {
                    return None;
                };
                (*mask >= 0 && *i >= self.first_field && Some(*i) != self.tail)
                    .then(|| Polynomial::atom(Atom::Mask(*i, *mask), *mask))
            }
            Binary(Op::Rem, x, y) if **y == Lit(m) => {
                let mut poly = self.polynomial(x, fuel)?;
                poly.upper = m - 1;
                Some(poly)
            }
            Binary(op @ (Op::Add | Op::Mul), x, y) => {
                let a = self.polynomial(x, fuel)?;
                let b = self.polynomial(y, fuel)?;
                a.combine(*op, b, fuel)
            }
            _ => None,
        }
    }

    fn residue(&self, v: &Value, fuel: &mut usize) -> Option<Terms> {
        let p = self.polynomial(v, fuel)?;
        (p.upper < self.modulus).then_some(p.terms)
    }
}

/// A reset invariant supplies a range independent of the eventual
/// divisor. Check every intermediate using that bound as the input range.
pub(super) fn fits(v: &Value, first_field: usize, upper: i64, fuel: &mut usize) -> bool {
    let Some(modulus) = upper.checked_add(1) else {
        return false;
    };
    Scope {
        summaries: &[],
        modulus,
        first_field,
        tail: None,
        reduce_literals: false,
    }
    .polynomial(v, fuel)
    .is_some()
}

/// A guard has no fold invariant to assume. Only literals and
/// explicitly masked inputs can provide bounds. Recover the original
/// words at replay, including every intervening signed operation.
pub(super) fn guard(left: &Value, right: &Value, fuel: &mut usize) -> Option<ResidueLaw> {
    let (Binary(Op::Rem, _, a), Binary(Op::Rem, _, b)) = (left, right) else {
        return None;
    };
    let Lit(m) = **a else { return None };
    if a != b || m <= 0 {
        return None;
    }
    let scope = Scope {
        summaries: &[],
        modulus: m,
        first_field: 0,
        tail: None,
        reduce_literals: true,
    };
    if scope.residue(left, fuel)? != scope.residue(right, fuel)? {
        return None;
    }
    Some(ResidueLaw {
        left: left.clone(),
        right: right.clone(),
        modulus: m,
    })
}

fn returned(ir: &Program, i: usize) -> Option<&Value> {
    match ir.functions[i].equations.as_ref().ok()? {
        Equations::Return(v) => Some(v),
        _ => None,
    }
}

fn modulus(v: &Value) -> Option<i64> {
    match v {
        Binary(Op::Rem, _, y) => match **y {
            Lit(n) if n > 0 => Some(n),
            _ => None,
        },
        Binary(_, x, y) => modulus(x).or_else(|| modulus(y)),
        _ => None,
    }
}

// Component identities do not justify an arbitrary final conversion.
// Check both functions on the same, ordered vector of fresh words.
fn observation(ir: &Program, actual: usize, expected: usize, fuel: &mut usize) -> Option<BitLaw> {
    let f = &ir.functions[actual];
    let g = &ir.functions[expected];
    if f.inputs != g.inputs || f.result != Sort::Word || g.result != Sort::Word {
        return None;
    }
    let inputs = f.inputs.len();
    let mut expand = |i| {
        let call = Apply(i, (0..inputs).map(Slot).collect());
        let value = reduce_with(Reduction::Conversion, ir, call, None, 64, fuel).ok()?;
        word(&value, &mut (0..inputs).collect())
    };
    let left = expand(actual)?;
    let right = expand(expected)?;
    crate::proof::bits::certifies(&left, &right).then_some(BitLaw {
        inputs,
        left,
        right,
        different_at: None,
    })
}

pub(super) fn discover(ir: &Program, target: usize, spec: usize, search: bool) -> Option<Modular> {
    let [Sort::Data(family)] = *ir.functions[target].inputs.as_slice() else {
        return None;
    };
    let (Apply(fold, a), Apply(formula, b)) = (returned(ir, target)?, returned(ir, spec)?) else {
        return None;
    };
    let [Slot(0), init @ ..] = a.as_slice() else {
        return None;
    };
    if a != b || init.is_empty() || !init.iter().all(|x| matches!(x, Lit(_))) {
        return None;
    }
    let Equations::Cases(rows) = ir.functions[*fold].equations.as_ref().ok()? else {
        return None;
    };
    // An optional final observation may combine more than one
    // component. Its body is opaque to the polynomial argument.
    let form = returned(ir, *formula)?;
    let (observe, parts) = match form {
        Apply(g, xs)
            if !xs.is_empty() && ir.functions[*g].inputs.iter().all(|s| *s == Sort::Word) =>
        {
            (Some(*g), xs.as_slice())
        }
        x => (None, std::slice::from_ref(x)),
    };
    let mut fuel = 65536;
    let mut expand = |x: Value| reduce_with(Reduction::Conversion, ir, x, None, 64, &mut fuel).ok();
    let parts = parts
        .iter()
        .cloned()
        .map(&mut expand)
        .collect::<Option<Vec<_>>>()?;
    let m = parts.iter().find_map(modulus)?;
    let seeds = init
        .iter()
        .map(|v| match v {
            Lit(n) if (0..m).contains(n) => Some(*n),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let mut calls = BTreeSet::new();
    for part in &parts {
        callees(part, &mut calls);
    }
    let summaries: Vec<_> = calls.into_iter().collect();
    for &g in &summaries {
        let f = &ir.functions[g];
        if f.inputs != [Sort::Data(family)] || f.result != Sort::Word {
            return None;
        }
    }
    let first_field = a.len();
    let mut cases = Vec::new();
    let mut terminal = None;
    for (tag, (_, fields)) in ir.families[family].variants.iter().enumerate() {
        let mut tail = None;
        for (i, ty) in fields.iter().enumerate() {
            match ty {
                Sort::Word => {}
                Sort::Data(k) if *k == family && tail.is_none() => tail = Some(first_field + i),
                _ => return None,
            }
        }
        let scope = Scope {
            summaries: &summaries,
            modulus: m,
            first_field,
            tail,
            reduce_literals: false,
        };
        let node = Construct(
            family,
            tag,
            (first_field..first_field + fields.len())
                .map(Slot)
                .collect(),
        );
        let expand =
            |v, fuel: &mut usize| reduce_with(Reduction::Conversion, ir, v, None, 64, fuel).ok();
        let mut bounds = vec![];
        for &g in &summaries {
            let v = expand(Apply(g, vec![node.clone()]), &mut fuel)?;
            scope.residue(&v, &mut fuel)?;
            bounds.push(v);
        }
        let mut updates = vec![];
        let body = rows.get(tag)?;
        let mut state: Vec<_> = (0..first_field).map(Slot).collect();
        state[0] = node;
        let left = if let Some(t) = tail {
            let Apply(f, args) = body else { return None };
            if f != fold || args.first() != Some(&Slot(t)) || args.len() != first_field {
                return None;
            }
            let mut next = vec![Slot(t)];
            for arg in &args[1..] {
                let v = expand(arg.clone(), &mut fuel)?;
                scope.residue(&v, &mut fuel)?;
                next.push(v.clone());
                updates.push(v);
            }
            parts
                .iter()
                .map(|v| bind_with(Reduction::Conversion, v, &next, &mut fuel).ok())
                .collect::<Option<Vec<_>>>()?
        } else {
            match (observe, body) {
                (Some(g), Apply(h, xs)) => {
                    if (!search && g != *h) || terminal.is_some_and(|prev| prev != *h) {
                        return None;
                    }
                    terminal = Some(*h);
                    xs.clone()
                }
                (None, x) => vec![x.clone()],
                _ => return None,
            }
        };
        if parts.len() != left.len() {
            return None;
        }
        let mut components = vec![];
        for (x, y) in left.into_iter().zip(&parts) {
            let y = bind_with(Reduction::Conversion, y, &state, &mut fuel).ok()?;
            let lhs = expand(x, &mut fuel)?;
            let rhs = expand(y, &mut fuel)?;
            if scope.residue(&lhs, &mut fuel)? != scope.residue(&rhs, &mut fuel)? {
                return None;
            }
            components.push((lhs, rhs));
        }
        cases.push(ModularCase {
            fields: fields.len(),
            tail,
            bounds,
            updates,
            components,
        });
    }
    let terminal = match (terminal, observe) {
        (Some(h), Some(g)) if h != g => Some((h, observation(ir, h, g, &mut fuel)?)),
        _ => None,
    };
    Some(Modular {
        modulus: m,
        fold: *fold,
        formula: *formula,
        seeds,
        summaries,
        observe,
        terminal,
        cases,
    })
}
