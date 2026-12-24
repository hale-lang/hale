//! A bounded case split with exact wrapping affine normalization. A sample
//! can only refute a universal statement. Exhaustion is always unknown.
use super::{
    affine,
    diagnostic::{limit, oversized, Search, INPUTS, NODES},
    value, Evidence, Refusal,
};
use hale_model::proof::{Body, Compare, Condition, Formula, Reference, Term};
use hale_syntax::error::ProofBudget;
use Refusal::{Invalid, Violated};
type Goal = Condition<usize>;

pub(super) fn contract<'a>(
    name: &str,
    b: &'a Body,
    spec: &Formula,
) -> Result<Evidence<'a>, Refusal> {
    projected(name, b, value(name, b)?, spec)
}

pub(super) fn projected<'a>(
    name: &str,
    b: &Body,
    term: &Term,
    spec: &Formula,
) -> Result<Evidence<'a>, Refusal> {
    if b.inputs
        .iter()
        .any(|x| x == "result" || spec.binders.contains(x))
    {
        return Err(Invalid(format!(
            "`{name}` has a parameter shadowed by a contract binder"
        )));
    }
    let inputs = b.inputs.len() + spec.binders.len();
    let mut fuel = NODES;
    let goal = spec.body.bind(&mut |v| match v {
        Reference::Count(..) | Reference::Element(..) => {
            Err(Invalid("list observations require receiver state".into()))
        }
        Reference::Reply(_) => Err(Invalid("requires a method returning a record".into())),
        Reference::Result => {
            fuel = fuel.checked_sub(term.nodes()).ok_or_else(|| {
                let mut b = limit("substitution_nodes", NODES, NODES - fuel + term.nodes());
                b.consumed = NODES - fuel;
                oversized(name, spec.to_string(), b)
            })?;
            Ok(term.clone())
        }
        Reference::Current(x) => b
            .inputs
            .iter()
            .chain(&spec.binders)
            .position(|n| n == x)
            .map(Term::Arg)
            .ok_or_else(|| Invalid(format!("`{name}` has no parameter `{x}`"))),
        Reference::Old(x) => super::argument(name, b, x).map(Term::Arg),
    })?;
    let names: Vec<_> = b
        .inputs
        .iter()
        .chain(&spec.binders)
        .map(String::as_str)
        .collect();
    checked(name, inputs, goal, &names)
}

pub(super) fn buffer<'a>(
    search: bool,
    meanings: &hale_model::proof::meaning::Meanings,
    function: hale_model::FunctionId,
    name: &str,
    b: &Body,
    buf: &'a hale_model::proof::Buffer,
    spec: &Formula,
) -> Result<Evidence<'a>, Refusal> {
    if b.inputs.iter().any(|p| p == "result") {
        return Err(Invalid(format!("`{name}` shadows the result binder")));
    }
    if !spec.binders.is_empty() {
        return Err(Refusal::Missing("expected a result-only array contract".into()));
    }
    let post = spec.body.bind(&mut |v| match v {
        Reference::Result => Ok(Term::Arg(0)),
        _ => Err(Refusal::Missing("expected a result-only array contract".into())),
    })?;
    let mut fuel = NODES;
    let goal = post.bind(&mut |_| {
        let size = buf.value.nodes();
        fuel = fuel.checked_sub(size).ok_or_else(|| {
            let mut b = limit("substitution_nodes", NODES, NODES - fuel + size);
            b.consumed = NODES - fuel;
            oversized(name, spec.to_string(), b)
        })?;
        Ok::<_, Refusal>(buf.value.clone())
    })?;
    let slots: Vec<_> = buf.reads.iter().map(|(p, index)| match index {
        None => b.inputs[*p].clone(),
        Some(j) => format!("{}[{j}]", b.inputs[*p]),
    }).collect();
    let names: Vec<_> = slots.iter().map(String::as_str).collect();
    let scalar = match checked(name, names.len(), goal.clone(), &names) {
        Ok(ev) => ev,
        Err(open_err @ Refusal::Open(_)) if search && b.projection_issue.is_none() => {
            use hale_model::proof::algebra::{InputDomain, Limits};
            let int_dom = InputDomain::int_word();
            let params_compat = meanings.functions.get(&function).is_none_or(|sig| {
                use hale_model::proof::meaning::{Carrier, Meaning};
                sig.params.iter().all(|slot| match &slot.ty {
                    Meaning::Integer(c) => *c == Carrier::INT,
                    Meaning::Array(elem, Some(_)) => **elem == Meaning::Integer(Carrier::INT),
                    _ => false,
                }) && sig.result.ty == Meaning::Integer(Carrier::INT)
                    && sig.error.is_none()
            });
            if !params_compat {
                return Err(open_err);
            }
            let domains = vec![int_dom.clone(); names.len()];
            match super::algebra::prove_typed_with_result(
                &domains,
                Some(int_dom),
                &goal,
                Limits::default(),
            ) {
                Ok(proof) if super::algebra::replay(&proof).is_ok() => {
                    Evidence::Algebra(Box::new(proof))
                }
                _ => return Err(open_err),
            }
        }
        Err(e) => return Err(e),
    };
    Ok(Evidence::Buffer {
        source: buf,
        function,
        post,
        scalar: scalar.into(),
    })
}

pub(super) fn pipeline<'a>(
    search: bool,
    meanings: &hale_model::proof::meaning::Meanings,
    function: hale_model::FunctionId,
    name: &str,
    b: &Body,
    pipe: &'a hale_model::proof::BufferPipeline,
    spec: &Formula,
) -> Result<Evidence<'a>, Refusal> {
    if b.inputs.iter().any(|p| p == "result") {
        return Err(Invalid(format!("`{name}` shadows the result binder")));
    }
    if !spec.binders.is_empty() {
        return Err(Refusal::Missing(
            "expected a result-only array contract".into(),
        ));
    }
    let post = spec.body.bind(&mut |v| match v {
        Reference::Result => Ok(Term::Arg(0)),
        _ => Err(Refusal::Missing(
            "expected a result-only array contract".into(),
        )),
    })?;
    let mut fuel = NODES;
    let goal = post.bind(&mut |_| {
        let size = pipe.expanded.nodes();
        fuel = fuel.checked_sub(size).ok_or_else(|| {
            let mut b = limit("substitution_nodes", NODES, NODES - fuel + size);
            b.consumed = NODES - fuel;
            oversized(name, spec.to_string(), b)
        })?;
        Ok::<_, Refusal>(pipe.expanded.clone())
    })?;
    let slots: Vec<_> = pipe
        .reads
        .iter()
        .map(|(p, index)| match index {
            None => b.inputs[*p].clone(),
            Some(j) => format!("{}[{j}]", b.inputs[*p]),
        })
        .collect();
    let names: Vec<_> = slots.iter().map(String::as_str).collect();
    let scalar = match checked(name, names.len(), goal.clone(), &names) {
        Ok(ev) => ev,
        Err(open_err @ Refusal::Open(_)) if search => {
            use hale_model::proof::algebra::{InputDomain, Limits};
            let int_dom = InputDomain::int_word();
            let params_compat = meanings.functions.get(&function).is_none_or(|sig| {
                use hale_model::proof::meaning::{Carrier, Meaning};
                sig.params.iter().all(|slot| match &slot.ty {
                    Meaning::Integer(c) => *c == Carrier::INT,
                    Meaning::Array(elem, Some(_)) => **elem == Meaning::Integer(Carrier::INT),
                    _ => false,
                }) && sig.result.ty == Meaning::Integer(Carrier::INT)
                    && sig.error.is_none()
            });
            if !params_compat {
                return Err(open_err);
            }
            let domains = vec![int_dom.clone(); names.len()];
            match super::algebra::prove_typed_with_result(
                &domains,
                Some(int_dom),
                &goal,
                Limits::default(),
            ) {
                Ok(proof) if super::algebra::replay(&proof).is_ok() => {
                    Evidence::Algebra(Box::new(proof))
                }
                _ => return Err(open_err),
            }
        }
        Err(e) => return Err(e),
    };
    Ok(Evidence::Pipeline {
        pipeline: pipe,
        function,
        post,
        scalar: scalar.into(),
    })
}

pub(super) fn check<'a>(name: &str, inputs: usize, goal: Goal) -> Result<Evidence<'a>, Refusal> {
    checked(name, inputs, goal, &[])
}

fn checked<'a>(
    name: &str,
    inputs: usize,
    goal: Goal,
    names: &[&str],
) -> Result<Evidence<'a>, Refusal> {
    if inputs > INPUTS || goal.nodes() > NODES {
        let b = if inputs > INPUTS {
            limit("inputs", INPUTS, inputs)
        } else {
            limit("condition_nodes", NODES, goal.nodes())
        };
        return Err(oversized(
            name,
            super::diagnostic::render(&goal, true, names),
            b,
        ));
    }
    let mut search = Search::new(true);
    let mut window_limit = None;
    if let Goal::Compare(Compare::Eq, x, y) = &goal {
        use super::bits::{self, Outcome};
        if bits::agrees(x, y) {
            return Ok(Evidence::Universal { inputs, goal, interval: None });
        }
        match bits::search(x, y) {
            Outcome::Certified(_) => return Ok(Evidence::Universal { inputs, goal, interval: None }),
            Outcome::Witness(i, value) => {
                let mut xs = vec![0; inputs];
                xs[i] = value;
                if !goal.eval(&|i| xs[*i]) {
                    return Err(Violated(format!(
                        "`{name}` on {xs:?} falsifies the contract"
                    )));
                }
            }
            Outcome::Exhausted(limit) => window_limit = Some(limit),
            Outcome::Unknown => {}
        }
    }
    if let Some(xs) = counterexample(&goal, inputs) {
        return Err(Violated(format!(
            "`{name}` on {xs:?} falsifies the contract"
        )));
    }
    // Try direct interval certification ahead of propositional branching on
    // large nested-conditional arithmetic goals (e.g. multi-stage saturation).
    const FAST_INTERVAL_THRESHOLD: usize = 512;
    let mut tried_interval = false;
    if goal.nodes() > FAST_INTERVAL_THRESHOLD && super::interval::candidate(&goal) {
        tried_interval = true;
        if let Some(certificate) = super::interval::certify(&goal) {
            return Ok(Evidence::Universal {
                inputs,
                goal,
                interval: Some(Box::new(certificate)),
            });
        }
    }
    if proves(&goal, true, &mut vec![], inputs, &mut search) {
        return Ok(Evidence::Universal { inputs, goal, interval: None });
    }
    if let Some(proof) = super::index::word::prove(inputs, &goal, &mut search) {
        return Ok(Evidence::Position(Box::new(proof)));
    }
    if !tried_interval && super::interval::candidate(&goal) {
        const INTERVAL_NODES: usize = NODES;
        if goal.nodes() > INTERVAL_NODES {
            search.record_limit(limit("interval_nodes", INTERVAL_NODES, goal.nodes()));
        } else if let Some(certificate) = super::interval::certify(&goal) {
            return Ok(Evidence::Universal { inputs, goal, interval: Some(Box::new(certificate)) });
        }
    }
    if let Some(limit) = window_limit {
        search.record_limit(limit);
    }
    Err(search.refusal(name, names))
}

/// Sampling can supply a concrete refutation, never a proof.
pub(super) fn counterexample(goal: &Goal, inputs: usize) -> Option<Vec<i64>> {
    let mut xs = vec![0; inputs];
    for k in [0, 1, -1, i64::MAX, i64::MIN, 2, -2] {
        for i in 0..=inputs {
            if i == inputs {
                xs.fill(k)
            } else {
                xs[i] = k
            }
            if !goal.eval(&|i| xs[*i]) {
                return Some(xs);
            }
            if i == inputs {
                xs.fill(0)
            } else {
                xs[i] = 0
            }
        }
    }
    None
}

fn same(a: &Term, b: &Term, n: usize) -> bool {
    if a == b {
        return true;
    }
    matches!((affine(a,n),affine(b,n)),(Ok(a),Ok(b)) if a==b)
}

// Only transfer a signed order through addition when both endpoints
// are representable. With no such bounds, keep wrapping arithmetic.
fn offset_order(
    op: Compare,
    a: &Term,
    b: &Term,
    facts: &[(Goal, bool)],
    limits: &mut Vec<ProofBudget>,
) -> bool {
    fn shift(t: &Term) -> (&Term, i64) {
        if let Term::Add(x, y) = t {
            if let Term::Lit(k) = y.as_ref() {
                return (x, *k);
            }
            if let Term::Lit(k) = x.as_ref() {
                return (y, *k);
            }
        }
        (t, 0)
    }
    let (x, i) = shift(a);
    let (y, j) = shift(b);
    if i == 0 && j == 0 {
        return false;
    }
    let interval = |z: &Term, delta: i64| {
        let (mut lo, mut hi) = (i64::MIN, i64::MAX);
        if let Term::Lit(n) = z {
            lo = *n;
            hi = *n;
        }
        for (p, positive) in facts {
            let Goal::Compare(c, l, r) = p else { continue };
            let c = if *positive { *c } else { c.negate() };
            let (c, k) = match (l, r) {
                (t, Term::Lit(k)) if t == z => (c, *k),
                (Term::Lit(k), t) if t == z => (c.reverse(), *k),
                _ => continue,
            };
            match c {
                Compare::Eq => {
                    lo = lo.max(k);
                    hi = hi.min(k);
                }
                Compare::Lt => hi = hi.min(k.saturating_sub(1)),
                Compare::Le => hi = hi.min(k),
                Compare::Gt => lo = lo.max(k.saturating_add(1)),
                Compare::Ge => lo = lo.max(k),
                Compare::Ne => (),
            }
        }
        Some((lo.checked_add(delta)?, hi.checked_add(delta)?))
    };
    let (Some((xl, xh)), Some((yl, yh))) = (interval(x, i), interval(y, j)) else {
        return false;
    };
    if x == y {
        return op.holds(i, j);
    }
    // The representability checks above justify monotonicity even
    // when one side has no offset and the terms are distinct.
    let relation = match op {
        Compare::Le if i <= j => Some(Compare::Le),
        Compare::Lt if i < j => Some(Compare::Le),
        Compare::Ge if i >= j => Some(Compare::Ge),
        Compare::Gt if i > j => Some(Compare::Ge),
        _ => None,
    };
    if relation.is_some_and(|r| super::algebra::entails(r, x, y, facts, limits)) {
        return true;
    }
    match op {
        Compare::Ne => xh < yl || yh < xl,
        Compare::Eq => xl == xh && yl == yh && xl == yl,
        Compare::Le | Compare::Lt => op.holds(xh, yl),
        Compare::Ge | Compare::Gt => op.holds(xl, yh),
    }
}

// Each bit denotes one possible ordering (less, equal, greater).
pub(super) fn mask(op: Compare) -> u8 {
    match op {
        Compare::Lt => 1,
        Compare::Eq => 2,
        Compare::Gt => 4,
        Compare::Le => 3,
        Compare::Ne => 5,
        Compare::Ge => 6,
    }
}

fn simple(
    op: Compare,
    a: &Term,
    b: &Term,
    facts: &[(Goal, bool)],
    n: usize,
    limits: &mut Vec<ProofBudget>,
) -> bool {
    if same(a, b, n) {
        return op.holds(0, 0);
    }
    // Source expressions preserve unary minus in the projected term.
    // Interpret its sign for discovery and keep the original in evidence.
    fn literal(t: &Term) -> Option<i64> {
        match t {
            Term::Lit(x) => Some(*x),
            Term::Neg(x) => literal(x).map(i64::wrapping_neg),
            _ => None,
        }
    }
    if let (Some(x), Some(y)) = (literal(a), literal(b)) {
        return op.holds(x, y);
    }
    let mut allowed = 7;
    for (fact, positive) in facts {
        let Goal::Compare(c, x, y) = fact else {
            continue;
        };
        let c = if *positive { *c } else { c.negate() };
        if c == Compare::Eq && op == Compare::Eq {
            // Equality is preserved by adding the same offset in Z/2^64.
            let diff = |l: &Term, r: &Term| Term::Sub(Box::new(l.clone()), Box::new(r.clone()));
            if same(&diff(a, b), &diff(x, y), n) || same(&diff(a, b), &diff(y, x), n) {
                return true;
            }
        }
        if same(a, x, n) && same(b, y, n) {
            allowed &= mask(c)
        }
        if same(a, y, n) && same(b, x, n) {
            allowed &= mask(c.reverse())
        }
    }
    if allowed & !mask(op) == 0 || offset_order(op, a, b, facts, limits) {
        return true;
    }
    if super::algebra::entails(op, a, b, facts, limits) {
        return true;
    }
    // Continue to support sparse chains exceeding the saturation matrix.
    // Transitive signed order on whole words. Never transfer an
    // inequality across wrapping arithmetic. Track whether a path
    // contains a strict edge, e.g. score > high >= 0.
    if facts.len() > 64 || !matches!(op, Compare::Le | Compare::Lt | Compare::Ge | Compare::Gt) {
        return false;
    }
    let (start, end) = if matches!(op, Compare::Ge | Compare::Gt) {
        (b, a)
    } else {
        (a, b)
    };
    let mut seen = vec![(start, false)];
    let mut pos = 0;
    while pos < seen.len() {
        let (at, strict) = seen[pos];
        pos += 1;
        for (p, yes) in facts {
            let Goal::Compare(c, x, y) = p else { continue };
            let c = if *yes { *c } else { c.negate() };
            for (from, to, cmp) in [(x, y, c), (y, x, c.reverse())] {
                if from != at || !matches!(cmp, Compare::Lt | Compare::Le | Compare::Eq) {
                    continue;
                }
                let lt = strict || cmp == Compare::Lt;
                if to == end && (lt || matches!(op, Compare::Le | Compare::Ge)) {
                    return true;
                }
                if !seen.contains(&(to, lt)) {
                    seen.push((to, lt));
                }
            }
        }
    }
    false
}

fn split(t: &Term) -> Option<Goal> {
    match t {
        Term::If(p, x, y) => {
            // A comparison and its result can read different words
            // selected by the same earlier decision. Split that test
            // first so that the premise and value use the same path.
            if let Goal::Compare(_, a, b) = p.as_ref() {
                for t in [a, b] {
                    let Term::If(test, ..) = t else { continue };
                    if [x.as_ref(), y.as_ref()]
                        .iter()
                        .any(|arm| matches!(arm, Term::If(other, ..) if other == test))
                    {
                        return Some(*test.clone());
                    }
                }
            }
            Some(*p.clone())
        }
        Term::Repeat(n, ..) => Some(Goal::Compare(Compare::Gt, *n.clone(), Term::Lit(0))),
        Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => split(x),
        Term::BitAnd(x, y) | Term::BitOr(x, y) | Term::BitXor(x, y) => {
            split(x).or_else(|| split(y))
        }
        Term::Add(x, y) | Term::Sub(x, y) | Term::Mul(x, y) => split(x).or_else(|| split(y)),
        _ => None,
    }
}

fn select(t: &Term, guard: &Goal, yes: bool) -> Term {
    let sub = |x| Box::new(select(x, guard, yes));
    match t {
        Term::If(p, x, y) if p.as_ref() == guard => select(if yes { x } else { y }, guard, yes),
        Term::If(p, x, y) => {
            let p = match p.as_ref() {
                Goal::Compare(op, a, b) => {
                    Goal::Compare(*op, select(a, guard, yes), select(b, guard, yes)).into()
                }
                _ => p.clone(),
            };
            Term::If(p, sub(x), sub(y))
        }
        Term::Repeat(n, x, start) if matches!(guard,Goal::Compare(Compare::Gt,a,Term::Lit(0)) if a==n.as_ref()) => {
            if yes {
                Term::Add(start.clone(), Term::Mul(n.clone(), x.clone()).into())
            } else {
                *start.clone()
            }
        }
        Term::Repeat(n, x, start) => Term::Repeat(sub(n), sub(x), sub(start)),
        Term::Neg(x) => Term::Neg(sub(x)),
        Term::BitNot(x) => Term::BitNot(sub(x)),
        Term::Shl(x, k) => Term::Shl(sub(x), *k),
        Term::Shr(x, k) => Term::Shr(sub(x), *k),
        Term::BitAnd(x, y) => Term::BitAnd(sub(x), sub(y)),
        Term::BitOr(x, y) => Term::BitOr(sub(x), sub(y)),
        Term::BitXor(x, y) => Term::BitXor(sub(x), sub(y)),
        Term::Add(x, y) => Term::Add(sub(x), sub(y)),
        Term::Sub(x, y) => Term::Sub(sub(x), sub(y)),
        Term::Mul(x, y) => Term::Mul(sub(x), sub(y)),
        _ => t.clone(),
    }
}

fn assume(facts: &mut Vec<(Goal, bool)>, p: &Goal, yes: bool) {
    facts.push((p.clone(), yes));
    match p {
        Goal::And(a, b) if yes => {
            assume(facts, a, true);
            assume(facts, b, true);
        }
        Goal::Or(a, b) if !yes => {
            assume(facts, a, false);
            assume(facts, b, false);
        }
        Goal::Not(a) => assume(facts, a, !yes),
        _ => {}
    }
}

pub(super) fn follows(goal: &Goal, facts: &[Goal], inputs: usize) -> bool {
    if inputs > INPUTS || goal.nodes() > NODES {
        return false;
    }
    let mut known = facts.iter().cloned().map(|p| (p, true)).collect();
    proves(goal, true, &mut known, inputs, &mut Search::new(false))
}

fn proves(
    goal: &Goal,
    positive: bool,
    facts: &mut Vec<(Goal, bool)>,
    n: usize,
    fuel: &mut Search,
) -> bool {
    let had_leaf = fuel.has_leaf();
    let ok = attempt(goal, positive, facts, n, fuel);
    // A successful alternative discharges the whole goal. The failed
    // attempt at its sibling no longer blocks any obligation.
    if ok && !had_leaf {
        fuel.clear();
    }
    ok
}

// Ruling out the premise or a guard is optional. Its cost counts,
// but a failed probe is not itself the outstanding obligation.
fn probe(
    goal: &Goal,
    positive: bool,
    facts: &mut Vec<(Goal, bool)>,
    n: usize,
    fuel: &mut Search,
) -> bool {
    let prior = fuel.record;
    fuel.record = false;
    let ok = proves(goal, positive, facts, n, fuel);
    fuel.record = prior;
    ok
}

fn attempt(
    goal: &Goal,
    positive: bool,
    facts: &mut Vec<(Goal, bool)>,
    n: usize,
    fuel: &mut Search,
) -> bool {
    if fuel.remaining == 0 {
        fuel.exhausted = true;
        return fuel.fail(goal, positive, facts, vec![]);
    }
    fuel.remaining -= 1;
    if facts.iter().any(|(p, b)| p == goal && *b == positive) {
        return true;
    }
    match goal {
        Goal::Bool(b) => *b == positive || fuel.fail(goal, positive, facts, vec![]),
        Goal::Not(p) => proves(p, !positive, facts, n, fuel),
        Goal::And(a, b) | Goal::Or(a, b) => {
            if positive == matches!(goal, Goal::And(..)) {
                proves(a, positive, facts, n, fuel) && proves(b, positive, facts, n, fuel)
            } else {
                proves(a, positive, facts, n, fuel) || proves(b, positive, facts, n, fuel)
            }
        }
        Goal::Implies(a, b) if !positive => {
            proves(a, true, facts, n, fuel) && proves(b, false, facts, n, fuel)
        }
        Goal::Implies(a, b) => {
            if probe(a, false, facts, n, fuel) {
                return true;
            }
            let size = facts.len();
            assume(facts, a, true);
            let ok = proves(b, true, facts, n, fuel);
            facts.truncate(size);
            ok
        }
        Goal::Compare(op, a, b) => {
            let op = if positive { *op } else { op.negate() };
            let mut limits = vec![];
            if simple(op, a, b, facts, n, &mut limits) {
                return true;
            }
            const MAX_SPLIT_NODES: usize = 2048;
            let Some(guard) = (a.nodes() + b.nodes() <= MAX_SPLIT_NODES)
                .then(|| split(a).or_else(|| split(b)))
                .flatten()
            else {
                return fuel.fail(goal, positive, facts, limits);
            };
            let guard = &guard;
            [true, false].into_iter().all(|yes| {
                if probe(guard, !yes, facts, n, fuel) {
                    return true;
                }
                let sub = Goal::Compare(op, select(a, guard, yes), select(b, guard, yes));
                let size = facts.len();
                assume(facts, guard, yes);
                let ok = proves(&sub, true, facts, n, fuel);
                facts.truncate(size);
                ok
            })
        }
    }
}
