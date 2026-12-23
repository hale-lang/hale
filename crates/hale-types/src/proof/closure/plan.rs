use super::*;
type Search<T> = Result<T, Limit>;
type Head<'a> = Option<&'a str>;
pub(super) fn head(t: &Term) -> Head<'_> {
    match t {
        Term::Var(_) => None,
        Term::App { symbol, .. } => Some(symbol),
    }
}
fn sort<'a>(s: &'a Statement, t: &'a Term) -> &'a str {
    match t {
        Term::Var(i) => &s.binders[*i],
        Term::App { sort, .. } => sort,
    }
}
// A pattern variable is scoped to the donor. Its instantiation lives
// entirely in the recipient scope, including repeated occurrences.
fn bind(
    d: &Statement,
    g: &Statement,
    p: &Term,
    x: &Term,
    args: &mut [Option<Term>],
    m: &mut Meter,
) -> Search<bool> {
    m.visit()?;
    match p {
        Term::Var(i) => {
            if d.binders[*i] != sort(g, x) {
                return Ok(false);
            }
            if let Some(y) = &args[*i] {
                return Ok(y == x);
            }
            args[*i] = Some(x.clone());
            Ok(true)
        }
        Term::App {
            sort: a,
            symbol: f,
            args: ps,
        } => {
            let Term::App {
                sort: b,
                symbol: h,
                args: xs,
            } = x
            else {
                return Ok(false);
            };
            if (a, f, ps.len()) != (b, h, xs.len()) {
                return Ok(false);
            }
            for (p, x) in ps.iter().zip(xs) {
                if !bind(d, g, p, x, args, m)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }
}

fn instantiate(p: &Term, args: &[Term], m: &mut Meter) -> Search<Option<Term>> {
    fn go(
        p: &Term,
        args: Option<&[Term]>,
        n: &mut usize,
        depth: usize,
        m: &mut Meter,
    ) -> Search<Option<Term>> {
        m.visit()?;
        if let (Term::Var(i), Some(a)) = (p, args) {
            return go(&a[*i], None, n, depth, m);
        }
        if *n == 0 || depth == 0 {
            return Ok(None);
        }
        *n -= 1;
        match p {
            Term::Var(i) => Ok(Some(Term::Var(*i))),
            Term::App {
                sort,
                symbol,
                args: xs,
            } => {
                let mut terms = vec![];
                for x in xs {
                    let Some(t) = go(x, args, n, depth - 1, m)? else {
                        return Ok(None);
                    };
                    terms.push(t);
                }
                Ok(Some(Term::App {
                    sort: sort.clone(),
                    symbol: symbol.clone(),
                    args: terms,
                }))
            }
        }
    }
    go(p, Some(args), &mut 4096, 64, m)
}

fn local(g: &Statement, p: &Term, m: &mut Meter) -> Search<Option<usize>> {
    for (i, h) in g.assumptions.iter().enumerate() {
        m.visit()?;
        if h == p {
            return Ok(Some(i));
        }
    }
    Ok(None)
}
fn leaf(
    id: &str,
    d: &Statement,
    g: &Statement,
    arguments: Vec<Term>,
    m: &mut Meter,
) -> Search<Option<Source>> {
    let mut hypotheses = vec![];
    for h in &d.assumptions {
        let Some(p) = instantiate(h, &arguments, m)? else {
            return Ok(None);
        };
        let Some(i) = local(g, &p, m)? else {
            return Ok(None);
        };
        hypotheses.push(i);
    }
    Ok(Some(Source::Fact {
        id: id.into(),
        arguments,
        hypotheses,
    }))
}

#[derive(Default)]
pub(super) struct Index<'a> {
    // Head keys are filters only. Exact typed matching always follows.
    conclusions: BTreeMap<Head<'a>, Vec<&'a str>>,
    ends: BTreeMap<Head<'a>, Vec<(&'a str, bool)>>,
    waiting: BTreeMap<Head<'a>, BTreeSet<Head<'a>>>,
}
fn lookup<'a, 'b, T>(
    map: &'a BTreeMap<Head<'b>, Vec<T>>,
    t: &'a Term,
) -> impl Iterator<Item = &'a T> {
    map.get(&head(t))
        .into_iter()
        .chain(head(t).and_then(|_| map.get(&None)))
        .flatten()
}
impl<'a> Index<'a> {
    pub(super) fn publish(&mut self, id: &'a str, s: &'a Statement) {
        let key = head(&s.conclusion);
        self.conclusions.entry(key).or_default().push(id);
        for h in &s.assumptions {
            self.waiting.entry(key).or_default().insert(head(h));
        }
        if let Some((a, b)) = s.conclusion.equality() {
            if a != b {
                self.ends.entry(head(a)).or_default().push((id, false));
                self.ends.entry(head(b)).or_default().push((id, true));
            }
        }
    }
    pub(super) fn affected(&self, g: &Statement, changed: &BTreeSet<Head<'_>>) -> bool {
        let key = head(&g.conclusion);
        changed.contains(&None)
            || changed.contains(&key)
            || [key, None].iter().any(|k| {
                self.waiting
                    .get(k)
                    .is_some_and(|ps| ps.contains(&None) || !ps.is_disjoint(changed))
            })
    }

    fn premise(&self, t: &Table, g: &Statement, p: &Term, m: &mut Meter) -> Search<Option<Source>> {
        if let Some(i) = local(g, p, m)? {
            return Ok(Some(Source::Local(i)));
        }
        for &id in lookup(&self.conclusions, p) {
            let d = &t[id];
            let mut args = vec![None; d.binders.len()];
            if !bind(d, g, &d.conclusion, p, &mut args, m)? {
                continue;
            }
            let Some(args) = args.into_iter().collect::<Option<Vec<_>>>() else {
                continue;
            };
            if let Some(proof) = leaf(id, d, g, args, m)? {
                return Ok(Some(proof));
            }
        }
        Ok(None)
    }
    fn apply(&self, t: &Table, g: &Statement, id: &str, m: &mut Meter) -> Search<Option<Rule>> {
        let d = &t[id];
        let mut args = vec![None; d.binders.len()];
        if !bind(d, g, &d.conclusion, &g.conclusion, &mut args, m)? {
            return Ok(None);
        }
        // Do not guess a missing binder or drop an unused premise.
        let Some(arguments) = args.into_iter().collect::<Option<Vec<_>>>() else {
            return Ok(None);
        };
        let mut premises = vec![];
        for h in &d.assumptions {
            let Some(p) = instantiate(h, &arguments, m)? else {
                return Ok(None);
            };
            let Some(proof) = self.premise(t, g, &p, m)? else {
                return Ok(None);
            };
            premises.push(proof);
        }
        Ok(Some(Rule::Apply {
            fact: id.into(),
            arguments,
            premises,
        }))
    }

    // Search only edges at a demanded endpoint. The match must
    // determine all arguments of an earlier fact.
    fn edges(
        &self,
        t: &Table,
        g: &Statement,
        start: &Term,
        end: Option<&Term>,
        m: &mut Meter,
        mut take: impl FnMut(Link, &Term, &mut Meter) -> Search<Option<Rule>>,
    ) -> Search<Option<Rule>> {
        for (i, h) in g.assumptions.iter().enumerate() {
            m.visit()?;
            let Some((a, b)) = h.equality() else { continue };
            for (x, y, reverse) in [(a, b, false), (b, a, true)] {
                if start == x && end.is_none_or(|e| y == e) {
                    if let Some(r) = take(
                        Link {
                            source: Source::Local(i),
                            reverse,
                        },
                        y,
                        m,
                    )? {
                        return Ok(Some(r));
                    }
                }
            }
        }
        for &(id, reverse) in lookup(&self.ends, start) {
            let d = &t[id];
            let (a, b) = d.conclusion.equality().unwrap();
            let (x, y) = if reverse { (b, a) } else { (a, b) };
            let mut args = vec![None; d.binders.len()];
            if !bind(d, g, x, start, &mut args, m)? {
                continue;
            }
            if let Some(last) = end {
                if !bind(d, g, y, last, &mut args, m)? {
                    continue;
                }
            }
            // A dependent application can omit type parameters and unused
            // data slots from both endpoints. Under the same telescope a
            // weakening by the identity is well-scoped. Every premise is
            // still instantiated and checked in leaf.
            if d.binders == g.binders {
                for (i, slot) in args.iter_mut().enumerate() {
                    slot.get_or_insert(Term::Var(i));
                }
            }
            let Some(args) = args.into_iter().collect::<Option<Vec<_>>>() else {
                continue;
            };
            let Some(dest) = instantiate(y, &args, m)? else {
                continue;
            };
            let Some(source) = leaf(id, d, g, args, m)? else {
                continue;
            };
            if let Some(r) = take(Link { source, reverse }, &dest, m)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    pub(super) fn derive(
        &self,
        t: &Table,
        g: &Statement,
        m: &mut Meter,
        accept: &mut impl FnMut(&Rule) -> bool,
    ) -> Search<Option<Rule>> {
        m.visit()?;
        let equality = g.conclusion.equality();
        if let Some((x, y)) = equality {
            if let Some(r) = self.edges(t, g, x, Some(y), m, |edge, _, _| {
                let r = Rule::Equality {
                    path: vec![edge],
                    argument: None,
                };
                Ok(accept(&r).then_some(r))
            })? {
                return Ok(Some(r));
            }
            if let Some((a, b, i)) = difference(x, y) {
                if let Some(r) = self.edges(t, g, a, Some(b), m, |edge, _, _| {
                    let r = Rule::Equality {
                        path: vec![edge],
                        argument: Some(i),
                    };
                    Ok(accept(&r).then_some(r))
                })? {
                    return Ok(Some(r));
                }
            }
            if let Some(r) = self.edges(t, g, x, None, m, |first, mid, m| {
                if x == mid || y == mid {
                    return Ok(None);
                }
                self.edges(t, g, mid, Some(y), m, |second, _, _| {
                    let r = Rule::Equality {
                        path: vec![first.clone(), second],
                        argument: None,
                    };
                    Ok(accept(&r).then_some(r))
                })
            })? {
                return Ok(Some(r));
            }
        }
        for &id in lookup(&self.conclusions, &g.conclusion) {
            m.visit()?;
            if equality.is_some() && t[id].assumptions.is_empty() {
                continue;
            }
            if let Some(r) = self.apply(t, g, id, m)? {
                if accept(&r) {
                    return Ok(Some(r));
                }
            }
        }
        Ok(None)
    }
}

fn difference<'a>(x: &'a Term, y: &'a Term) -> Option<(&'a Term, &'a Term, usize)> {
    let (
        Term::App {
            sort: a,
            symbol: f,
            args: xs,
        },
        Term::App {
            sort: b,
            symbol: g,
            args: ys,
        },
    ) = (x, y)
    else {
        return None;
    };
    if (a, f, xs.len()) != (b, g, ys.len()) {
        return None;
    }
    let mut diff = xs.iter().zip(ys).enumerate().filter(|(_, (l, r))| l != r);
    let (i, (l, r)) = diff.next()?;
    diff.next().is_none().then_some((l, r, i))
}
