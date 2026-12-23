//! Certificate checking is deliberately independent of matching and discovery.
use hale_model::proof::closure::*;
use std::collections::{BTreeMap, BTreeSet};

const LIMIT: usize = 4096;
const DEPTH: usize = 64;
type Check<T = ()> = Result<T, String>;
type Signatures<'a> = BTreeMap<&'a str, (&'a str, Vec<&'a str>)>;

#[derive(Default)]
pub(super) struct Domain {
    signatures: BTreeMap<String, (String, Vec<String>)>,
    sorts: BTreeSet<String>,
}

fn charge(depth: usize, left: &mut usize) -> Check {
    if depth > DEPTH || *left == 0 {
        return Err("term depth or size limit exceeded".into());
    }
    *left -= 1;
    Ok(())
}

fn sort<'a>(
    t: &'a Term,
    binders: &'a [String],
    signatures: &mut Signatures<'a>,
    depth: usize,
    left: &mut usize,
) -> Check<&'a str> {
    charge(depth, left)?;
    match t {
        Term::Var(i) => binders
            .get(*i)
            .map(String::as_str)
            .ok_or("unbound variable".into()),
        Term::App {
            sort: ty,
            symbol,
            args,
        } => {
            if ty.trim().is_empty() || symbol.trim().is_empty() || args.len() > *left {
                return Err("invalid application".into());
            }
            let inputs = args
                .iter()
                .map(|x| sort(x, binders, signatures, depth + 1, left))
                .collect::<Check<Vec<_>>>()?;
            if symbol == "=" {
                if ty != "Prop" || inputs.len() != 2 || inputs[0] != inputs[1] {
                    return Err("malformed homogeneous equality".into());
                }
            } else {
                let signature = (ty.as_str(), inputs);
                if signatures
                    .get(symbol.as_str())
                    .is_some_and(|old| old != &signature)
                {
                    return Err(format!("inconsistent signature for {symbol}"));
                }
                signatures.insert(symbol, signature);
            }
            Ok(ty)
        }
    }
}

fn statement<'a>(s: &'a Statement, signatures: &mut Signatures<'a>) -> Check {
    let mut left = LIMIT
        .checked_sub(s.binders.len())
        .and_then(|n| n.checked_sub(s.assumptions.len()))
        .ok_or("statement size limit exceeded")?;
    if s.binders.iter().any(|ty| ty.trim().is_empty()) {
        return Err("empty binder sort".into());
    }
    for p in s.assumptions.iter().chain([&s.conclusion]) {
        if sort(p, &s.binders, signatures, 1, &mut left)? != "Prop" {
            return Err("expected a proposition".into());
        }
    }
    Ok(())
}

pub(super) fn table_domain(t: &Table) -> Check<Domain> {
    let mut signatures = BTreeMap::new();
    let mut sorts = BTreeSet::new();
    for (id, s) in t {
        if id.trim().is_empty() {
            return Err("empty statement id".into());
        }
        statement(s, &mut signatures).map_err(|e| format!("{id}: {e}"))?;
        for ty in &s.binders {
            sorts.insert(ty.clone());
        }
    }
    let mut owned = BTreeMap::new();
    for (sym, (ret, args)) in signatures {
        sorts.insert(ret.to_string());
        for a in &args {
            sorts.insert((*a).to_string());
        }
        owned.insert(
            sym.to_string(),
            (
                ret.to_string(),
                args.into_iter().map(str::to_string).collect(),
            ),
        );
    }
    Ok(Domain {
        signatures: owned,
        sorts,
    })
}

pub(super) fn table(t: &Table) -> Check {
    table_domain(t).map(|_| ())
}

pub(super) fn lemma_statement(domain: &Domain, s: &Statement) -> Check {
    let mut signatures = BTreeMap::new();
    statement(s, &mut signatures)?;
    for ty in &s.binders {
        if !domain.sorts.contains(ty) {
            return Err(format!("unknown binder sort {ty}"));
        }
    }
    for (sym, (ret, args)) in signatures {
        let Some((base_ret, base_args)) = domain.signatures.get(sym) else {
            return Err(format!("unknown lemma symbol {sym}"));
        };
        if base_ret != ret
            || base_args.len() != args.len()
            || base_args.iter().zip(&args).any(|(a, b)| a != b)
        {
            return Err(format!("incompatible lemma symbol signature {sym}"));
        }
    }
    Ok(())
}

pub(super) fn lemma(t: &Table, domain: &Domain, id: &str, s: &Statement) -> Check {
    if id.trim().is_empty() {
        return Err("empty lemma id".into());
    }
    if t.contains_key(id) {
        return Err(format!("lemma id collides with source table: {id}"));
    }
    lemma_statement(domain, s).map_err(|e| format!("{id}: {e}"))
}

// Simultaneous substitution. Caller variables inside a supplied argument
// must not be substituted again. Charge the expansion before allocating it.
fn subst(t: &Term, args: &[Term], depth: usize, left: &mut usize) -> Check<Term> {
    if let Term::Var(i) = t {
        if let Some(x) = args.get(*i) {
            return subst(x, &[], depth, left);
        }
    }
    charge(depth, left)?;
    match t {
        Term::Var(i) => Ok(Term::Var(*i)),
        Term::App {
            sort,
            symbol,
            args: children,
        } => Ok(Term::App {
            sort: sort.clone(),
            symbol: symbol.clone(),
            args: children
                .iter()
                .map(|x| subst(x, args, depth + 1, left))
                .collect::<Check<_>>()?,
        }),
    }
}

struct Checker<'a> {
    table: &'a Table,
    lemmas: &'a Table,
    id: &'a str,
    goal: &'a Statement,
    earlier: &'a BTreeMap<String, Fact>,
    round: usize,
    signatures: Signatures<'a>,
    argument_signatures: Signatures<'a>,
    supplied: usize,
}

impl<'a> Checker<'a> {
    fn instance(&mut self, id: &str, args: &'a [Term]) -> Check<(Vec<Term>, Term)> {
        let fact = self.earlier.get(id).ok_or("missing earlier fact")?;
        if id == self.id || fact.round >= self.round || (fact.round == 0) != fact.rule.is_none() {
            return Err("invalid premise round".into());
        }
        let s = match (self.table.get(id), self.lemmas.get(id)) {
            (Some(_), Some(_)) => return Err("duplicate fact id".into()),
            (Some(s), None) => s,
            (None, Some(_)) if fact.round == 0 => {
                return Err("synthesized lemma cannot be a seed".into());
            }
            (None, Some(s)) => s,
            (None, None) => return Err("unknown fact".into()),
        };
        if s.binders.len() != args.len() {
            return Err("wrong argument count".into());
        }
        statement(s, &mut self.signatures)?;
        for (arg, ty) in args.iter().zip(&s.binders) {
            if sort(
                arg,
                &self.goal.binders,
                &mut self.argument_signatures,
                1,
                &mut self.supplied,
            )? != ty
            {
                return Err("wrong argument sort".into());
            }
        }
        let mut left = LIMIT - s.assumptions.len();
        let mut apply = |p: &Term| subst(p, args, 1, &mut left);
        let premises = s.assumptions.iter().map(&mut apply).collect::<Check<_>>()?;
        Ok((premises, apply(&s.conclusion)?))
    }

    fn local(&self, i: usize) -> Check<&Term> {
        self.goal
            .assumptions
            .get(i)
            .ok_or("unknown local hypothesis".into())
    }

    fn source(&mut self, source: &'a Source) -> Check<Term> {
        match source {
            Source::Local(i) => Ok(self.local(*i)?.clone()),
            Source::Fact {
                id,
                arguments,
                hypotheses,
            } => {
                let (premises, conclusion) = self.instance(id, arguments)?;
                if hypotheses.len() != premises.len() {
                    return Err("wrong hypothesis count".into());
                }
                for (i, p) in hypotheses.iter().zip(premises) {
                    if self.local(*i)? != &p {
                        return Err("wrong local hypothesis".into());
                    }
                }
                Ok(conclusion)
            }
        }
    }
}

fn endpoints(t: &Term, argument: Option<usize>) -> Check<(&Term, &Term)> {
    let (a, b) = t.equality().ok_or("expected equality")?;
    let Some(i) = argument else { return Ok((a, b)) };
    if let (
        Term::App {
            sort: s,
            symbol: f,
            args: x,
        },
        Term::App {
            sort: t,
            symbol: g,
            args: y,
        },
    ) = (a, b)
    {
        if s == t
            && f == g
            && x.len() == y.len()
            && i < x.len()
            && x[..i] == y[..i]
            && x[i + 1..] == y[i + 1..]
        {
            return Ok((&x[i], &y[i]));
        }
    }
    Err("invalid congruence".into())
}

/// The caller first validates the whole table and replays the earlier facts.
pub(super) fn rule(
    t: &Table,
    id: &str,
    earlier: &BTreeMap<String, Fact>,
    round: usize,
    rule: &Rule,
) -> Check {
    let goal = t.get(id).ok_or("unknown goal")?;
    let empty = Table::new();
    rule_over(t, &empty, id, goal, earlier, round, rule)
}

/// Validate one derived rule for `goal` using only earlier facts from `table`
/// and already-published `lemmas`.
pub(super) fn rule_over(
    table: &Table,
    lemmas: &Table,
    id: &str,
    goal: &Statement,
    earlier: &BTreeMap<String, Fact>,
    round: usize,
    rule: &Rule,
) -> Check {
    if round == 0 {
        return Err("invalid premise round".into());
    }
    let mut c = Checker {
        table,
        lemmas,
        id,
        goal,
        earlier,
        round,
        signatures: BTreeMap::new(),
        argument_signatures: BTreeMap::new(),
        supplied: LIMIT,
    };
    statement(goal, &mut c.signatures)?;
    match rule {
        Rule::Apply {
            fact,
            arguments,
            premises,
        } => {
            let (expected, conclusion) = c.instance(fact, arguments)?;
            if conclusion != goal.conclusion || premises.len() != expected.len() {
                return Err("application mismatch".into());
            }
            for (source, p) in premises.iter().zip(expected) {
                if c.source(source)? != p {
                    return Err("wrong premise".into());
                }
            }
        }
        Rule::Equality { path, argument } => {
            if round == 0
                || path.is_empty()
                || path.len() > 2
                || (argument.is_some() && path.len() != 1)
            {
                return Err("invalid equality path length".into());
            }
            let (start, end) = endpoints(&goal.conclusion, *argument)?;
            let mut current = start.clone();
            for link in path {
                let edge = c.source(&link.source)?;
                let (a, b) = endpoints(&edge, None)?;
                let (from, to) = if link.reverse { (b, a) } else { (a, b) };
                if &current != from {
                    return Err("disconnected equality path".into());
                }
                current = to.clone();
            }
            if &current != end {
                return Err("wrong equality endpoint".into());
            }
        }
    }
    // Even unused binders need genuine inhabitants. Supplied terms may
    // recombine the participants' symbols but may not introduce new ones.
    for (symbol, signature) in c.argument_signatures {
        if c.signatures.get(symbol) != Some(&signature) {
            return Err("unknown or incompatible argument symbol".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Term::Var;

    fn app(ty: &str, f: &str, args: Vec<Term>) -> Term {
        Term::App {
            sort: ty.into(),
            symbol: f.into(),
            args,
        }
    }
    fn pred(f: &str, i: usize) -> Term {
        app("Prop", f, vec![Var(i)])
    }
    fn row(n: usize, assumptions: Vec<Term>, conclusion: Term) -> Statement {
        Statement {
            binders: vec!["A".into(); n],
            assumptions,
            conclusion,
        }
    }
    fn valid(s: Statement) -> bool {
        table(&Table::from([("goal".into(), s)])).is_ok()
    }

    #[test]
    fn reject_scope_signature_and_size_errors() {
        assert!(!valid(row(1, vec![], pred("p", 1))));
        assert!(!valid(row(1, vec![Var(0)], pred("p", 0))));
        assert!(!valid(row(1, vec![], Var(0))));
        assert!(!valid(row(1, vec![], pred("=", 0))));
        assert!(!valid(row(1, vec![], Term::eq(Var(0), pred("p", 0)))));
        assert!(!valid(row(
            1,
            vec![pred("p", 0)],
            app("Prop", "p", vec![pred("q", 0)])
        )));
        assert!(!valid(row(4095, vec![], pred("p", 0))));
        let mut deep = app("Prop", "p", vec![]);
        for _ in 1..64 {
            deep = app("Prop", "op", vec![deep]);
        }
        assert!(valid(row(0, vec![], deep.clone())));
        assert!(!valid(row(0, vec![], app("Prop", "op", vec![deep]))));
    }

    #[test]
    fn application_requires_earlier_evidence_and_every_premise() {
        let mut g = row(2, vec![pred("p", 0), pred("p", 1)], pred("r", 1));
        g.binders.push("B".into());
        let t = Table::from([
            ("goal".into(), g),
            ("step".into(), row(1, vec![pred("q", 0)], pred("r", 0))),
            ("base".into(), row(1, vec![pred("p", 0)], pred("q", 0))),
        ]);
        table(&t).unwrap();
        let seed = Fact {
            round: 0,
            rule: None,
        };
        let earlier = BTreeMap::from([("base".into(), seed.clone()), ("step".into(), seed)]);
        let use_fact = |args: Vec<Term>, hyps: Vec<usize>| Source::Fact {
            id: "base".into(),
            arguments: args,
            hypotheses: hyps,
        };
        let proof = |premises| Rule::Apply {
            fact: "step".into(),
            arguments: vec![Var(1)],
            premises,
        };
        let good = proof(vec![use_fact(vec![Var(1)], vec![1])]);
        rule(&t, "goal", &earlier, 1, &good).unwrap();
        assert!(rule(&t, "goal", &earlier, 0, &good).is_err());
        assert!(rule(&t, "goal", &BTreeMap::new(), 1, &good).is_err());
        let big = app("A", "huge", vec![Var(0); 4096]);
        for premises in [
            vec![],
            vec![Source::Local(0)],
            vec![Source::Local(99)],
            vec![use_fact(vec![Var(1)], vec![])],
            vec![use_fact(vec![Var(1)], vec![0])],
            vec![use_fact(vec![Var(1)], vec![1, 1])],
            vec![use_fact(vec![Var(0)], vec![0])],
            vec![use_fact(vec![Var(2)], vec![1])],
            vec![use_fact(vec![Var(3)], vec![1])],
            vec![use_fact(vec![], vec![1])],
            vec![use_fact(vec![big], vec![1])],
        ] {
            assert!(rule(&t, "goal", &earlier, 1, &proof(premises)).is_err());
        }
    }

    #[test]
    fn unused_arguments_still_require_known_symbols_and_matching_sorts() {
        let p = app("Prop", "p", vec![]);
        let t = Table::from([
            ("goal".into(), row(1, vec![], p.clone())),
            ("source".into(), row(1, vec![], p)),
        ]);
        let earlier = BTreeMap::from([(
            "source".into(),
            Fact {
                round: 0,
                rule: None,
            },
        )]);
        let check = |arg| {
            rule(
                &t,
                "goal",
                &earlier,
                1,
                &Rule::Apply {
                    fact: "source".into(),
                    arguments: vec![arg],
                    premises: vec![],
                },
            )
        };
        assert!(check(Var(0)).is_ok());
        assert!(check(app("A", "invented", vec![])).is_err());
        assert!(check(app("A", "p", vec![])).is_err());
        assert!(check(app("A", "p", vec![Var(0); 4096])).is_err());
    }

    #[test]
    fn paths_are_oriented_connected_and_bounded() {
        let eq = Term::eq;
        let f = |i, j| app("A", "f", vec![Var(i), Var(j)]);
        let valid = |goal, path: Vec<(usize, bool)>, argument| {
            let t = Table::from([(
                "g".into(),
                row(3, vec![eq(Var(0), Var(1)), eq(Var(2), Var(1))], goal),
            )]);
            table(&t).unwrap();
            let path = path
                .into_iter()
                .map(|(i, reverse)| Link {
                    source: Source::Local(i),
                    reverse,
                })
                .collect();
            rule(
                &t,
                "g",
                &BTreeMap::new(),
                1,
                &Rule::Equality { path, argument },
            )
            .is_ok()
        };
        let a = (0, false);
        let b = (1, true);
        assert!(valid(eq(Var(0), Var(2)), vec![a, b], None));
        assert!(valid(eq(f(0, 2), f(1, 2)), vec![a], Some(0)));
        assert!(!valid(eq(Var(0), Var(0)), vec![], None));
        assert!(!valid(eq(Var(0), Var(2)), vec![a, (1, false)], None));
        assert!(!valid(eq(Var(0), Var(2)), vec![a], None));
        assert!(!valid(eq(Var(0), Var(1)), vec![a, b, (1, false)], None));
        assert!(!valid(eq(f(0, 2), f(2, 2)), vec![a, b], Some(0)));
        assert!(!valid(eq(f(0, 2), f(1, 1)), vec![a], Some(0)));
        assert!(!valid(eq(f(0, 2), f(1, 2)), vec![a], Some(2)));
    }
}
