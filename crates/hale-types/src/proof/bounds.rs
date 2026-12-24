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

/// How many nodes the terms of all steps may have, as trees. A step can
/// use an earlier word twice, and here that word is shared, but Lean walks
/// both copies. 36 doublings of one word would be 2^37 nodes. Lean takes
/// about half a millisecond for each.
const NODES: u64 = 1 << 14;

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
#[derive(Clone, Copy, PartialEq, Eq)]
struct Value(Option<usize>, u64);

/// A store: the array, the subscript, the size of the word, and whether
/// every run that comes here has made it.
#[derive(Clone)]
struct Stored(usize, Value, u64, bool);

#[derive(Clone)]
struct Path {
    env: Vec<usize>,
    facts: Vec<(usize, Arc)>,
    stored: Vec<Stored>,
    /// How many paths this is in Lean, where what follows a call is
    /// checked for each exit of the call.
    ways: u64,
}

impl Path {
    fn new(env: Vec<usize>) -> Self {
        Path { env, facts: Vec::new(), stored: Vec::new(), ways: 1 }
    }

    /// The largest term that a load may give. Lean puts a stored word in
    /// the place of a load of the same subscript.
    fn loaded(&self, array: usize, at: Value) -> u64 {
        let mut size = 1;
        for Stored(_, i, n, sure) in self.stored.iter().rev().filter(|s| s.0 == array) {
            if *i == at || i.0 != at.0 {
                size = size.max(*n);
            }
            if *i == at && *sure {
                break;
            }
        }
        size
    }
}

/// What the exits of a routine leave to its caller.
struct End {
    value: usize,
    stored: Vec<Stored>,
    ways: u64,
}

#[derive(Default)]
struct Words {
    nodes: Vec<Node>,
    /// The nodes of each term as a tree.
    sizes: Vec<u64>,
    places: BTreeMap<Node, usize>,
    /// What the steps so far have used of `NODES`.
    used: u64,
}

impl Words {
    fn node(&mut self, n: Node) -> usize {
        if let Some(at) = self.places.get(&n) {
            return *at;
        }
        let size = match &n {
            Node::Of(_, parts) => parts.iter().fold(1, |n: u64, p| n.saturating_add(self.sizes[*p])),
            _ => 1,
        };
        self.place(n, size)
    }

    fn place(&mut self, n: Node, size: u64) -> usize {
        self.sizes.push(size);
        self.nodes.push(n.clone());
        self.places.insert(n, self.nodes.len() - 1);
        self.nodes.len() - 1
    }

    fn fresh(&mut self, size: u64) -> usize {
        self.place(Node::Fresh(self.nodes.len()), size)
    }

    /// The nodes of a choice between terms of sizes `t` and `f`, which
    /// `Flag.pick` makes of one comparison at a time.
    fn pick(&mut self, p: &Condition<usize>, env: &[usize], t: u64, f: u64) -> u64 {
        match p {
            Condition::Bool(b) => if *b { t } else { f },
            Condition::Compare(_, a, b) => {
                let (a, b) = (self.term(a, env), self.term(b, env));
                [self.sizes[a], self.sizes[b], t, f].into_iter().fold(1, u64::saturating_add)
            }
            Condition::Not(p) => self.pick(p, env, f, t),
            Condition::And(p, q) => {
                let t = self.pick(q, env, t, f);
                self.pick(p, env, t, f)
            }
            Condition::Or(p, q) => {
                let f = self.pick(q, env, t, f);
                self.pick(p, env, t, f)
            }
            Condition::Implies(p, q) => {
                let f = self.pick(q, env, t, f);
                self.pick(p, env, f, t)
            }
        }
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
            Term::If(p, x, y) => {
                let (x, y) = (self.term(x, env), self.term(y, env));
                let size = self.pick(p, env, self.sizes[x], self.sizes[y]);
                return self.fresh(size);
            }
            Term::Repeat(..) => return self.fresh(u64::MAX),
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

    /// The term of a step, unless the terms have become too large. No
    /// term is taken apart before it is counted here.
    fn step(&mut self, t: &Term, path: &Path) -> Option<usize> {
        let at = self.term(t, &path.env);
        self.used = self.used.saturating_add(self.sizes[at].saturating_mul(path.ways));
        (self.used <= NODES).then_some(at)
    }

    fn eval(&mut self, t: &Term, path: &Path) -> Option<Value> {
        let at = self.step(t, path)?;
        Some(self.peel(at))
    }

    /// The path with the outcome of a test, unless no word passes.
    fn on(&self, path: &Path, op: &Compare, sides: (Value, Value), holds: bool) -> Option<Path> {
        let mut path = path.clone();
        let (mut a, mut b) = sides;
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

    fn walk(&mut self, code: &BufferSource, widths: &[Option<usize>], mut path: Path) -> Option<End> {
        let mut left = Vec::new().into_iter();
        let before = path.stored.len();
        let mut exits: Vec<End> = Vec::new();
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
                    let v = self.step(x, &path)?;
                    path.env.push(v);
                }
                BufferStep::Load(p, i) | BufferStep::Store(p, i, _) => {
                    let array = *p;
                    let i = self.eval(i, &path)?;
                    if !self.inside(i, widths[*p]?, &path) {
                        return None;
                    }
                    if let BufferStep::Store(_, _, x) = step {
                        let x = self.step(x, &path)?;
                        path.stored.push(Stored(array, i, self.sizes[x], true));
                    } else {
                        let v = self.fresh(path.loaded(array, i));
                        path.env.push(v);
                    }
                }
                BufferStep::Call(_, args, body) => {
                    let env = args.iter().map(|a| self.step(a, &path)).collect::<Option<_>>()?;
                    let end = self.walk(body, widths, Path { env, ..path.clone() })?;
                    path.env.push(end.value);
                    (path.stored, path.ways) = (end.stored, end.ways);
                }
                BufferStep::Exit(test, body) => {
                    let Condition::Compare(op, a, b) = test else {
                        return None;
                    };
                    let sides = (self.eval(a, &path)?, self.eval(b, &path)?);
                    if let Some(taken) = self.on(&path, op, sides, true) {
                        exits.push(self.walk(body, widths, taken)?);
                    }
                    match self.on(&path, op, sides, false) {
                        Some(other) => path = other,
                        None => return Some(self.joined(before, exits)),
                    }
                }
            }
        }
        let value = self.step(&code.result, &path)?;
        let last = End { value, stored: path.stored, ways: path.ways };
        if exits.is_empty() {
            return Some(last);
        }
        exits.push(last);
        Some(self.joined(before, exits))
    }

    /// With a test on the way the caller learns nothing about the word,
    /// and a store after the first `before` may not have been made.
    fn joined(&mut self, before: usize, exits: Vec<End>) -> End {
        let size = exits.iter().map(|e| self.sizes[e.value]).max().unwrap_or(1);
        let ways = exits.iter().fold(0, |n: u64, e| n.saturating_add(e.ways));
        let mut stored = Vec::new();
        for (n, e) in exits.into_iter().enumerate() {
            let own = if n == 0 { 0 } else { before };
            stored.extend(e.stored.into_iter().skip(own));
        }
        for s in stored.iter_mut().skip(before) {
            s.3 = false;
        }
        End { value: self.fresh(size), stored, ways }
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
    let env = source.params.iter().map(|_| words.fresh(1)).collect();
    words.walk(source, widths, Path::new(env)).is_some()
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

    /// Each sum has the one before it twice. The words are shared here, so
    /// only their size as trees says what Lean would have to walk.
    #[test]
    fn sums_of_shared_words_are_counted_as_trees_before_they_are_walked() {
        let doubled = |times: usize| {
            let twice = |at| Term::Add(Box::new(Term::Arg(at)), Box::new(Term::Arg(at)));
            let mut steps: Vec<_> = (0..times).map(|n| BufferStep::Save(twice(n))).collect();
            let end = BufferSource { params: vec![0], steps: vec![], result: lit(0) };
            steps.push(BufferStep::Exit(
                Condition::Compare(Compare::Eq, Term::Arg(times), lit(0)),
                Box::new(end),
            ));
            BufferSource { params: vec![0], steps, result: lit(1) }
        };
        let walk = |times| {
            let mut words = Words::default();
            let env = vec![words.fresh(1)];
            let done = words.walk(&doubled(times), &[None], Path::new(env)).is_some();
            (done, words.nodes.len())
        };
        assert!(walk(8).0);
        // It stops at the sum that is too large, not at the last.
        let (done, nodes) = walk(100);
        assert!(!done && nodes < 20, "{nodes}");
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
