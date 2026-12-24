//! Decide that every subscript of an ordered array routine is in bounds
//! on every path. A comparison of `x + c` with a literal holds for the
//! words of one arc of the circle of 2^64 words, and fails for those of
//! another. Some word lies in every arc of a list only if the start of
//! one of them does. `LinkedBuffer.lean` proves this and decides the
//! same conditions, so a routine accepted here also has its theorem.
//!
//! For that the words here are the terms that `ofExpr` makes in Lean, as
//! they are written. Two terms are one word only where they are equal,
//! and a term is taken apart only where `Term.peel` does it. To know more
//! than Lean here, that `x & (1 + 2)` is `x & 3` for one, would certify a
//! routine whose theorem then fails.
use hale_model::proof::{BufferSource, BufferStep, Compare, Condition, Sequence, Term};
use std::collections::BTreeMap;

/// The words `x` with `x + shift` below `size`, which is at most 2^64.
#[derive(Clone, Copy)]
struct Arc {
    shift: u64,
    size: u128,
}

const ALL: u128 = 1 << 64;
const TOP: u64 = 1 << 63;

impl Arc {
    fn other(self) -> Self {
        Arc {
            shift: self.shift.wrapping_sub(self.size as u64),
            size: ALL - self.size,
        }
    }

    /// The arc of `-x` where this is the arc of `x`.
    fn mirror(self) -> Self {
        Arc {
            shift: (self.size as u64).wrapping_sub(1).wrapping_sub(self.shift),
            size: self.size,
        }
    }

    fn turn(self, yes: bool) -> Self {
        if yes {
            self
        } else {
            self.other()
        }
    }
}

/// No word is in every arc.
fn vacant(arcs: &[Arc]) -> bool {
    !arcs.is_empty()
        && arcs.iter().all(|a| {
            arcs.iter()
                .any(|b| u128::from(b.shift.wrapping_sub(a.shift)) >= b.size)
        })
}

/// A term, by its place in `Words`. What a load gives is a term of its own.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Fresh(usize),
    Lit(u64),
    Of(String, Vec<usize>),
}

/// A term that is not a sum with a literal, if one is left, and the
/// literal added to it.
#[derive(Clone, Copy)]
struct Value(Option<usize>, u64);

#[derive(Clone, Default)]
struct Path {
    env: Vec<usize>,
    facts: Vec<(usize, Arc)>,
}

#[derive(Default)]
struct Words {
    nodes: Vec<Node>,
    places: BTreeMap<Node, usize>,
}

impl Words {
    fn node(&mut self, n: Node) -> usize {
        if let Some(at) = self.places.get(&n) {
            return *at;
        }
        self.nodes.push(n.clone());
        self.places.insert(n, self.nodes.len() - 1);
        self.nodes.len() - 1
    }

    fn fresh(&mut self) -> usize {
        self.node(Node::Fresh(self.nodes.len()))
    }

    fn lit(&mut self, k: u64) -> usize {
        self.node(Node::Lit(k))
    }

    fn of(&mut self, op: impl Into<String>, parts: Vec<usize>) -> usize {
        self.node(Node::Of(op.into(), parts))
    }

    /// The term that `ofExpr` makes.
    fn term(&mut self, t: &Term, env: &[usize]) -> usize {
        let (op, x, y) = match t {
            Term::Arg(i) => return env[*i],
            Term::Lit(k) => return self.lit(*k as u64),
            Term::Neg(x) => {
                let parts = vec![self.lit(0), self.term(x, env)];
                return self.of("sub", parts);
            }
            Term::BitNot(x) => {
                let parts = vec![self.term(x, env), self.lit(u64::MAX)];
                return self.of("xor", parts);
            }
            Term::Shl(x, k) => {
                let parts = vec![self.term(x, env)];
                return self.of(format!("shl {k}"), parts);
            }
            Term::Shr(x, k) => {
                let parts = vec![self.term(x, env)];
                return self.of(format!("shr {k}"), parts);
            }
            // No two of these are taken for one word.
            Term::If(..) | Term::Repeat(..) => return self.fresh(),
            Term::Add(x, y) => ("add", x, y),
            Term::Sub(x, y) => ("sub", x, y),
            Term::Mul(x, y) => ("mul", x, y),
            Term::BitAnd(x, y) => ("and", x, y),
            Term::BitOr(x, y) => ("or", x, y),
            Term::BitXor(x, y) => ("xor", x, y),
        };
        let parts = vec![self.term(x, env), self.term(y, env)];
        self.of(op, parts)
    }

    /// The literal that sums and products of literals come to.
    fn literal(&self, at: usize) -> Option<u64> {
        match &self.nodes[at] {
            Node::Fresh(_) => None,
            Node::Lit(k) => Some(*k),
            Node::Of(op, parts) => {
                let x = self.literal(parts[0])?;
                if let Some(k) = op.strip_prefix("shl ") {
                    return Some(x << k.parse::<u32>().ok()?);
                }
                match op.as_str() {
                    "add" => Some(x.wrapping_add(self.literal(parts[1])?)),
                    "sub" => Some(x.wrapping_sub(self.literal(parts[1])?)),
                    "mul" => Some(x.wrapping_mul(self.literal(parts[1])?)),
                    _ => None,
                }
            }
        }
    }

    /// `Term.peel`.
    fn peel(&mut self, at: usize) -> Value {
        let whole = Value(Some(at), 0);
        let (op, parts) = match &self.nodes[at] {
            Node::Fresh(_) => return whole,
            Node::Lit(k) => return Value(None, *k),
            Node::Of(op, parts) => (op.clone(), parts.clone()),
        };
        match op.as_str() {
            "add" => match (self.peel(parts[0]), self.peel(parts[1])) {
                (Value(x, a), Value(None, b)) | (Value(None, a), Value(x, b)) => {
                    Value(x, a.wrapping_add(b))
                }
                _ => whole,
            },
            "sub" => match (self.peel(parts[0]), self.peel(parts[1])) {
                (Value(x, a), Value(None, b)) => Value(x, a.wrapping_sub(b)),
                (Value(None, a), Value(Some(y), b)) => {
                    let zero = self.lit(0);
                    Value(Some(self.of("sub", vec![zero, y])), a.wrapping_sub(b))
                }
                _ => whole,
            },
            _ => self.literal(at).map_or(whole, |k| Value(None, k)),
        }
    }

    /// What a mask says of its word, and the tests of the path of it.
    fn tested(&self, x: usize, path: &Path) -> Vec<Arc> {
        let mask = match &self.nodes[x] {
            Node::Of(op, parts) if op == "and" => match self.nodes[parts[1]] {
                Node::Lit(m) => Some(Arc { shift: 0, size: u128::from(m) + 1 }),
                _ => None,
            },
            _ => None,
        };
        let facts = path.facts.iter().filter(|(y, _)| *y == x).map(|(_, a)| *a);
        mask.into_iter().chain(facts).collect()
    }

    fn arcs(&self, x: usize, path: &Path) -> Vec<Arc> {
        let mut arcs = self.tested(x, path);
        if let Node::Of(op, parts) = &self.nodes[x] {
            if op == "sub" && self.nodes[parts[0]] == Node::Lit(0) {
                arcs.extend(self.tested(parts[1], path).into_iter().map(Arc::mirror));
            }
        }
        arcs
    }

    fn eval(&mut self, t: &Term, env: &[usize]) -> Value {
        let at = self.term(t, env);
        self.peel(at)
    }

    /// The path with the outcome of a test, unless no word passes.
    fn on(&mut self, path: &Path, test: &Condition<usize>, holds: bool) -> Option<Path> {
        let mut path = path.clone();
        let Condition::Compare(op, a, b) = test else {
            return Some(path);
        };
        let (mut a, mut b) = (self.eval(a, &path.env), self.eval(b, &path.env));
        if matches!(op, Compare::Gt | Compare::Ge) {
            (a, b) = (b, a);
        }
        let holds = holds != matches!(op, Compare::Ne);
        let equal = matches!(op, Compare::Eq | Compare::Ne);
        let or_equal = u128::from(matches!(op, Compare::Le | Compare::Ge));
        let top = |c: u64| c.wrapping_add(TOP);
        let (x, arc) = match (a, b) {
            (Value(Some(x), c), Value(None, k)) | (Value(None, k), Value(Some(x), c)) if equal => {
                let arc = Arc { shift: c.wrapping_sub(k), size: 1 };
                (x, arc.turn(holds))
            }
            (Value(Some(x), c), Value(None, k)) => {
                let arc = Arc { shift: top(c), size: u128::from(top(k)) + or_equal };
                (x, arc.turn(holds))
            }
            (Value(None, k), Value(Some(x), c)) => {
                let arc = Arc { shift: top(c), size: u128::from(top(k)) + 1 - or_equal };
                (x, arc.turn(!holds))
            }
            (Value(None, a), Value(None, b)) => {
                let (a, b) = (a as i64, b as i64);
                let is = if equal { a == b } else { a < b || (or_equal == 1 && a == b) };
                return (is == holds).then_some(path);
            }
            _ => return Some(path),
        };
        path.facts.push((x, arc));
        (!vacant(&self.arcs(x, &path))).then_some(path)
    }

    fn inside(&self, i: Value, width: usize, path: &Path) -> bool {
        match i {
            Value(None, k) => usize::try_from(k).is_ok_and(|k| k < width),
            Value(Some(x), shift) => {
                let mut arcs = self.arcs(x, path);
                arcs.push(Arc { shift, size: width as u128 }.other());
                vacant(&arcs)
            }
        }
    }

    fn walk(&mut self, code: &BufferSource, widths: &[Option<usize>], mut path: Path) -> Option<usize> {
        let mut left = Vec::new().into_iter();
        let mut single = true;
        for step in &code.steps {
            match step {
                BufferStep::Range(lo, hi, inclusive) => {
                    left = (*lo..hi.checked_add(i64::from(*inclusive))?).collect::<Vec<_>>().into_iter();
                }
                BufferStep::Iteration => {
                    let i = self.lit(left.next()? as u64);
                    path.env.push(i);
                }
                BufferStep::Done => {}
                BufferStep::Save(x) => {
                    let v = self.term(x, &path.env);
                    path.env.push(v);
                }
                BufferStep::Load(p, i) | BufferStep::Store(p, i, _) => {
                    let i = self.eval(i, &path.env);
                    if !self.inside(i, widths[*p]?, &path) {
                        return None;
                    }
                    if matches!(step, BufferStep::Load(..)) {
                        let v = self.fresh();
                        path.env.push(v);
                    }
                }
                BufferStep::Call(_, args, body) => {
                    let env = args.iter().map(|a| self.term(a, &path.env)).collect();
                    let v = self.walk(body, widths, Path { env, facts: path.facts.clone() })?;
                    path.env.push(v);
                }
                BufferStep::Exit(test, body) => {
                    single = false;
                    if let Some(taken) = self.on(&path, test, true) {
                        self.walk(body, widths, taken)?;
                    }
                    match self.on(&path, test, false) {
                        Some(other) => path = other,
                        None => return Some(self.fresh()),
                    }
                }
            }
        }
        // With several exits the caller learns nothing about the word.
        Some(if single { self.term(&code.result, &path.env) } else { self.fresh() })
    }
}

/// Whether every access is in bounds for every input.
pub fn hold(s: &Sequence) -> bool {
    covered(&s.widths, &s.source)
}

/// Whether Lean reads every step on terms. It has no term for a repeated
/// sum, and the test of a branch is one comparison.
pub fn read(source: &BufferSource) -> bool {
    source.steps.iter().all(|step| match step {
        BufferStep::Save(x) | BufferStep::Load(_, x) => term(x),
        BufferStep::Store(_, i, x) => term(i) && term(x),
        BufferStep::Call(_, args, body) => args.iter().all(term) && read(body),
        BufferStep::Exit(test, body) => {
            matches!(test, Condition::Compare(op, ..) if *op != Compare::Ne)
                && flag(test)
                && read(body)
        }
        BufferStep::Range(..) | BufferStep::Iteration | BufferStep::Done => true,
    }) && term(&source.result)
}

fn term(t: &Term) -> bool {
    match t {
        Term::Arg(_) | Term::Lit(_) => true,
        Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => term(x),
        Term::Add(x, y)
        | Term::Sub(x, y)
        | Term::Mul(x, y)
        | Term::BitAnd(x, y)
        | Term::BitOr(x, y)
        | Term::BitXor(x, y) => term(x) && term(y),
        Term::If(p, x, y) => flag(p) && term(x) && term(y),
        Term::Repeat(..) => false,
    }
}

fn flag(p: &Condition<usize>) -> bool {
    match p {
        Condition::Bool(_) => true,
        Condition::Compare(_, x, y) => term(x) && term(y),
        Condition::Not(x) => flag(x),
        Condition::And(x, y) | Condition::Or(x, y) | Condition::Implies(x, y) => flag(x) && flag(y),
    }
}

pub(super) fn covered(widths: &[Option<usize>], source: &BufferSource) -> bool {
    if !read(source) {
        return false;
    }
    let mut words = Words::default();
    let env = source.params.iter().map(|_| words.fresh()).collect();
    words.walk(source, widths, Path { env, facts: Vec::new() }).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(k: i64) -> Term {
        Term::Lit(k)
    }

    fn i() -> Term {
        Term::Arg(0)
    }

    /// `if test { return 0; }` in front of one store at `at` in an array
    /// of four words, for each test.
    fn guarded(tests: &[(Compare, i64)], at: Term) -> bool {
        let exit = |(op, k): &(Compare, i64)| {
            let body = BufferSource { params: vec![0], steps: vec![], result: lit(0) };
            BufferStep::Exit(Condition::Compare(*op, i(), lit(*k)), Box::new(body))
        };
        let mut steps: Vec<_> = tests.iter().map(exit).collect();
        steps.push(BufferStep::Store(0, at, lit(1)));
        let source = BufferSource { params: vec![0], steps, result: lit(1) };
        hold(&Sequence { widths: vec![Some(4), None], source })
    }

    #[test]
    fn a_test_of_two_literals_leaves_one_path() {
        use Compare::{Eq, Ge, Gt, Le, Lt};
        // The first store is outside its array where the test holds.
        let after = |op, a, b| {
            let store = |at| BufferStep::Store(0, lit(at), lit(1));
            let body = BufferSource { params: vec![0], steps: vec![store(4)], result: lit(0) };
            let test = Condition::Compare(op, lit(a), lit(b));
            let steps = vec![BufferStep::Exit(test, Box::new(body)), store(3)];
            let source = BufferSource { params: vec![0], steps, result: lit(1) };
            hold(&Sequence { widths: vec![Some(4), None], source })
        };
        for (op, a, b) in [(Eq, 4, 1), (Lt, 1, -1), (Lt, 1, 1), (Le, 2, 1), (Gt, 1, 1), (Ge, -1, 0)] {
            assert!(after(op, a, b), "{op:?} {a} {b}");
            assert!(!after(op, b, a) || a == b || op == Eq, "{op:?} {b} {a}");
        }
        assert!(!after(Le, 1, 1) && !after(Ge, 1, 1) && !after(Eq, 1, 1));
    }

    #[test]
    fn an_equality_puts_the_word_in_one_place() {
        let at = |k| {
            let store = BufferStep::Store(0, i(), lit(1));
            let body = BufferSource { params: vec![0], steps: vec![store], result: lit(1) };
            let test = Condition::Compare(Compare::Eq, i(), lit(k));
            let steps = vec![BufferStep::Exit(test, Box::new(body))];
            let source = BufferSource { params: vec![0], steps, result: lit(0) };
            hold(&Sequence { widths: vec![Some(4), None], source })
        };
        assert!(at(0) && at(3) && !at(4) && !at(-1));
    }

    /// What the comparison or the mask of one term says holds for that
    /// term as it is written, as in Lean.
    #[test]
    fn a_term_written_in_another_way_is_another_word() {
        let bin = |f: fn(Box<Term>, Box<Term>) -> Term, x: Term, y: Term| f(Box::new(x), Box::new(y));
        let and = |m| bin(Term::BitAnd, i(), m);
        let sum = || bin(Term::Add, lit(1), lit(2));
        let after = |saved: Term, at: Term| {
            let steps = vec![BufferStep::Save(saved), BufferStep::Store(0, at, lit(1))];
            let source = BufferSource { params: vec![0], steps, result: lit(0) };
            hold(&Sequence { widths: vec![Some(4), None], source })
        };
        assert!(after(lit(0), and(lit(3))) && after(and(sum()), and(lit(3))));
        assert!(!after(lit(0), and(sum())) && !after(and(lit(3)), and(sum())));

        let twice = |x: Term| bin(Term::Mul, x, lit(2));
        let under = |tested: Term, at: Term| {
            let end = || BufferSource { params: vec![0], steps: vec![], result: lit(0) };
            let exit = |op, k| {
                BufferStep::Exit(Condition::Compare(op, tested.clone(), lit(k)), Box::new(end()))
            };
            let steps = vec![exit(Compare::Lt, 0), exit(Compare::Ge, 4), BufferStep::Store(0, at, lit(1))];
            let source = BufferSource { params: vec![0], steps, result: lit(0) };
            hold(&Sequence { widths: vec![Some(4), None], source })
        };
        let (left, right) = (|| bin(Term::Add, i(), lit(1)), || bin(Term::Add, lit(1), i()));
        assert!(under(left(), right()));
        assert!(under(twice(left()), twice(left())) && !under(twice(left()), twice(right())));
    }

    #[test]
    fn a_step_that_lean_does_not_read_has_no_certificate() {
        let sum = Term::Repeat(Box::new(i()), Box::new(lit(2)), Box::new(lit(0)));
        let store = |x| BufferSource {
            params: vec![0],
            steps: vec![BufferStep::Store(0, lit(0), x)],
            result: lit(1),
        };
        let widths = || vec![Some(4), None];
        let some = Condition::Not(Box::new(Condition::Compare(Compare::Eq, i(), lit(0))));
        let choice = Term::If(Box::new(some), Box::new(i()), Box::new(lit(1)));
        assert!(hold(&Sequence { widths: widths(), source: store(choice) }));
        assert!(!hold(&Sequence { widths: widths(), source: store(sum) }));
    }

    fn minus(a: Term, b: Term) -> Term {
        Term::Sub(Box::new(a), Box::new(b))
    }

    #[test]
    fn a_subscript_is_in_bounds_where_the_tests_of_its_path_say_so() {
        use Compare::{Eq, Ge, Gt, Le, Lt, Ne};
        for (tests, holds) in [
            (&[(Lt, 0), (Ge, 4)][..], true),
            (&[(Le, -1), (Gt, 3)], true),
            (&[(Ge, 4), (Lt, 0)], true),
            // The recorder swaps the arms of an inequality.
            (&[(Ne, 2)], false),
            // One word too many at either end, one test alone, none.
            (&[(Lt, 0), (Ge, 5)], false),
            (&[(Lt, 0), (Gt, 4)], false),
            (&[(Lt, -1), (Ge, 4)], false),
            (&[(Ge, 4)], false),
            (&[(Lt, 0)], false),
            (&[(Eq, 7)], false),
            (&[], false),
            // The least and the greatest word.
            (&[(Lt, 0), (Ge, i64::MAX)], false),
            (&[(Le, i64::MIN), (Ge, 4)], false),
            // No word passes both tests, so the store is not reached.
            (&[(Lt, 9), (Ge, 9)], true),
        ] {
            assert_eq!(guarded(tests, i()), holds, "{tests:?}");
        }
    }

    #[test]
    fn a_moved_or_mirrored_subscript_is_bounded_by_the_same_tests() {
        use Compare::{Ge, Lt};
        let inside = [(Lt, 0), (Ge, 4)];
        assert!(guarded(&inside, minus(lit(3), i())));
        assert!(!guarded(&inside, minus(lit(4), i())));
        assert!(!guarded(&inside, minus(lit(2), i())));
        assert!(!guarded(&inside, minus(i(), lit(1))));
        let after = [(Lt, 1), (Ge, 5)];
        assert!(guarded(&after, minus(i(), lit(1))));
        assert!(guarded(&after, minus(lit(4), i())));
        assert!(!guarded(&after, i()));
        // A mask bounds a word that no test does.
        let masked = |m| Term::BitAnd(Box::new(i()), Box::new(lit(m)));
        assert!(guarded(&[], masked(3)));
        assert!(!guarded(&[], masked(4)));
        assert!(!guarded(&[], masked(-1)));
    }
}
