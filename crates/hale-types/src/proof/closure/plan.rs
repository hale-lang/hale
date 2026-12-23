use super::*;
type Search<T> = Result<T, Limit>;
pub(super) type Head = Option<String>;

#[derive(Clone, Copy)]
pub(super) struct Statements<'a> {
    pub(super) table: &'a Table,
    pub(super) lemmas: &'a Table,
}

impl<'a> Statements<'a> {
    pub(super) fn get(self, id: &str) -> &'a Statement {
        self.table
            .get(id)
            .or_else(|| self.lemmas.get(id))
            .expect("indexed statement")
    }
}

pub(super) fn head(t: &Term) -> Head {
    match t {
        Term::Var(_) => None,
        Term::App { symbol, .. } => Some(symbol.clone()),
    }
}

fn head_str(t: &Term) -> Option<&str> {
    match t {
        Term::Var(_) => None,
        Term::App { symbol, .. } => Some(symbol.as_str()),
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

fn instantiate_partial(p: &Term, args: &[Option<Term>], m: &mut Meter) -> Search<Option<Term>> {
    fn go(
        p: &Term,
        args: Option<&[Option<Term>]>,
        n: &mut usize,
        depth: usize,
        m: &mut Meter,
    ) -> Search<Option<Term>> {
        m.visit()?;
        if let (Term::Var(i), Some(a)) = (p, args) {
            let Some(val) = a[*i].as_ref() else {
                return Ok(None);
            };
            return go(val, None, n, depth, m);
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

fn all_bound(t: &Term, args: &[Option<Term>]) -> bool {
    match t {
        Term::Var(i) => args[*i].is_some(),
        Term::App { args: xs, .. } => xs.iter().all(|x| all_bound(x, args)),
    }
}

fn collect_unbound(t: &Term, args: &[Option<Term>], out: &mut BTreeSet<usize>) {
    match t {
        Term::Var(i) => {
            if args[*i].is_none() {
                out.insert(*i);
            }
        }
        Term::App { args: xs, .. } => {
            for x in xs {
                collect_unbound(x, args, out);
            }
        }
    }
}

// Match a donor premise `h` (with partially bound `args_d`) against a fact
// conclusion `fc` (binding `args_f`) in `g`'s scope without guessing inhabitants.
// Sets `*had_deferred` when matching stops only because unbound variables remain.
#[allow(clippy::too_many_arguments)]
fn bind_pair(
    d: &Statement,
    f: &Statement,
    g: &Statement,
    h: &Term,
    fc: &Term,
    args_d: &mut [Option<Term>],
    args_f: &mut [Option<Term>],
    had_deferred: &mut bool,
    m: &mut Meter,
) -> Search<bool> {
    let mut queue = vec![(h, fc)];
    while !queue.is_empty() {
        let mut deferred = vec![];
        let mut progressed = false;
        for (pd, pf) in queue {
            m.visit()?;
            match (pd, pf) {
                (Term::Var(i), _) if args_d[*i].is_some() => {
                    let val = args_d[*i].as_ref().unwrap().clone();
                    if !bind(f, g, pf, &val, args_f, m)? {
                        return Ok(false);
                    }
                    progressed = true;
                }
                (Term::Var(i), _) => {
                    if all_bound(pf, args_f) {
                        let Some(val) = instantiate_partial(pf, args_f, m)? else {
                            return Ok(false);
                        };
                        if d.binders[*i] != sort(g, &val) {
                            return Ok(false);
                        }
                        args_d[*i] = Some(val);
                        progressed = true;
                    } else {
                        deferred.push((pd, pf));
                    }
                }
                (_, Term::Var(j)) if args_f[*j].is_some() => {
                    let val = args_f[*j].as_ref().unwrap().clone();
                    if !bind(d, g, pd, &val, args_d, m)? {
                        return Ok(false);
                    }
                    progressed = true;
                }
                (_, Term::Var(j)) => {
                    if all_bound(pd, args_d) {
                        let Some(val) = instantiate_partial(pd, args_d, m)? else {
                            return Ok(false);
                        };
                        if f.binders[*j] != sort(g, &val) {
                            return Ok(false);
                        }
                        args_f[*j] = Some(val);
                        progressed = true;
                    } else {
                        deferred.push((pd, pf));
                    }
                }
                (
                    Term::App {
                        sort: sa,
                        symbol: fa,
                        args: ps,
                    },
                    Term::App {
                        sort: sb,
                        symbol: fb,
                        args: xs,
                    },
                ) => {
                    if (sa, fa, ps.len()) != (sb, fb, xs.len()) {
                        return Ok(false);
                    }
                    for (p, x) in ps.iter().zip(xs) {
                        deferred.push((p, x));
                    }
                    progressed = true;
                }
            }
        }
        if !progressed {
            *had_deferred = true;
            return Ok(false);
        }
        queue = deferred;
    }
    Ok(true)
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

fn collect_vars(t: &Term, used: &mut BTreeSet<usize>) {
    match t {
        Term::Var(i) => {
            used.insert(*i);
        }
        Term::App { args, .. } => {
            for a in args {
                collect_vars(a, used);
            }
        }
    }
}

fn remap_term(t: &Term, map: &BTreeMap<usize, usize>) -> Term {
    match t {
        Term::Var(i) => Term::Var(map[i]),
        Term::App { sort, symbol, args } => Term::App {
            sort: sort.clone(),
            symbol: symbol.clone(),
            args: args.iter().map(|a| remap_term(a, map)).collect(),
        },
    }
}

/// Project a synthesized subgoal to the data binders actually referenced by
/// its assumptions or conclusion, keeping relative binder order intact.
pub(super) fn tighten(g: &Statement, conclusion: Term) -> Statement {
    let mut used = BTreeSet::new();
    for a in &g.assumptions {
        collect_vars(a, &mut used);
    }
    collect_vars(&conclusion, &mut used);
    let mut map = BTreeMap::new();
    let mut binders = Vec::with_capacity(used.len());
    for (new_idx, old_idx) in used.into_iter().enumerate() {
        map.insert(old_idx, new_idx);
        binders.push(g.binders[old_idx].clone());
    }
    let assumptions = g
        .assumptions
        .iter()
        .map(|a| remap_term(a, &map))
        .collect();
    let conclusion = remap_term(&conclusion, &map);
    Statement {
        binders,
        assumptions,
        conclusion,
    }
}

#[derive(Default)]
pub(super) struct Index {
    // Head keys are filters only. Exact typed matching always follows.
    conclusions: BTreeMap<String, Vec<String>>,
    var_conclusions: Vec<String>,
    ends: BTreeMap<String, Vec<(String, bool)>>,
    var_ends: Vec<(String, bool)>,
    waiting: BTreeMap<Head, BTreeSet<Head>>,
}

fn lookup<'a, T>(
    map: &'a BTreeMap<String, Vec<T>>,
    wildcards: &'a [T],
    t: &Term,
) -> impl Iterator<Item = &'a T> {
    let specific = head_str(t).and_then(|sym| map.get(sym));
    specific.into_iter().flatten().chain(wildcards.iter())
}

impl Index {
    pub(super) fn publish(&mut self, id: &str, s: &Statement) {
        let key = head(&s.conclusion);
        match &key {
            Some(sym) => self
                .conclusions
                .entry(sym.clone())
                .or_default()
                .push(id.to_string()),
            None => self.var_conclusions.push(id.to_string()),
        }
        for h in &s.assumptions {
            self.waiting.entry(key.clone()).or_default().insert(head(h));
        }
        if let Some((a, b)) = s.conclusion.equality() {
            if a != b {
                match head_str(a) {
                    Some(sym) => self
                        .ends
                        .entry(sym.to_string())
                        .or_default()
                        .push((id.to_string(), false)),
                    None => self.var_ends.push((id.to_string(), false)),
                }
                match head_str(b) {
                    Some(sym) => self
                        .ends
                        .entry(sym.to_string())
                        .or_default()
                        .push((id.to_string(), true)),
                    None => self.var_ends.push((id.to_string(), true)),
                }
            }
        }
    }

    pub(super) fn affected(&self, g: &Statement, changed: &BTreeSet<Head>) -> bool {
        let key = head(&g.conclusion);
        changed.contains(&None)
            || changed.contains(&key)
            || [key, None].iter().any(|k| {
                self.waiting
                    .get(k)
                    .is_some_and(|ps| ps.contains(&None) || !ps.is_disjoint(changed))
            })
    }

    fn premise(
        &self,
        stmts: Statements<'_>,
        g: &Statement,
        p: &Term,
        m: &mut Meter,
    ) -> Search<Option<Source>> {
        if let Some(i) = local(g, p, m)? {
            return Ok(Some(Source::Local(i)));
        }
        for id in lookup(&self.conclusions, &self.var_conclusions, p) {
            let d = stmts.get(id);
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

    #[allow(clippy::too_many_arguments)]
    fn match_premise_step<R>(
        &self,
        stmts: Statements<'_>,
        d: &Statement,
        g: &Statement,
        h: &Term,
        args: &[Option<Term>],
        missing: usize,
        require_all: bool,
        had_deferred: &mut bool,
        seen_partial: &mut BTreeSet<Vec<Option<Term>>>,
        seen_complete: &mut BTreeSet<Vec<Term>>,
        m: &mut Meter,
        take: &mut impl FnMut(Vec<Term>, &mut Meter) -> Search<Option<R>>,
    ) -> Search<Option<R>> {
        for local_h in &g.assumptions {
            m.visit()?;
            let mut next = args.to_vec();
            if bind(d, g, h, local_h, &mut next, m)?
                && next.iter().filter(|slot| slot.is_none()).count() < missing
                && seen_partial.insert(next.clone())
            {
                if let Some(found) = self.complete_args(
                    stmts,
                    d,
                    g,
                    next,
                    require_all,
                    seen_partial,
                    seen_complete,
                    m,
                    take,
                )? {
                    return Ok(Some(found));
                }
            }
        }
        for f_id in lookup(&self.conclusions, &self.var_conclusions, h) {
            let f = stmts.get(f_id);
            let mut next_d = args.to_vec();
            let mut args_f = vec![None; f.binders.len()];
            if !bind_pair(
                d,
                f,
                g,
                h,
                &f.conclusion,
                &mut next_d,
                &mut args_f,
                had_deferred,
                m,
            )? {
                continue;
            }
            if next_d.iter().filter(|slot| slot.is_none()).count() >= missing {
                continue;
            }
            if f.binders == g.binders {
                for (i, slot) in args_f.iter_mut().enumerate() {
                    slot.get_or_insert(Term::Var(i));
                }
            }
            let Some(complete_f) = args_f.into_iter().collect::<Option<Vec<_>>>() else {
                *had_deferred = true;
                continue;
            };
            if leaf(f_id, f, g, complete_f, m)?.is_none() {
                continue;
            }
            if seen_partial.insert(next_d.clone()) {
                if let Some(found) = self.complete_args(
                    stmts,
                    d,
                    g,
                    next_d,
                    require_all,
                    seen_partial,
                    seen_complete,
                    m,
                    take,
                )? {
                    return Ok(Some(found));
                }
            }
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn complete_args<R>(
        &self,
        stmts: Statements<'_>,
        d: &Statement,
        g: &Statement,
        args: Vec<Option<Term>>,
        require_all: bool,
        seen_partial: &mut BTreeSet<Vec<Option<Term>>>,
        seen_complete: &mut BTreeSet<Vec<Term>>,
        m: &mut Meter,
        take: &mut impl FnMut(Vec<Term>, &mut Meter) -> Search<Option<R>>,
    ) -> Search<Option<R>> {
        let missing = args.iter().filter(|slot| slot.is_none()).count();
        if missing == 0 {
            let complete: Vec<Term> = args.into_iter().map(Option::unwrap).collect();
            if seen_complete.insert(complete.clone()) {
                return take(complete, m);
            }
            return Ok(None);
        }
        let mut unary: Vec<(usize, &Term)> = vec![];
        let mut multi: Vec<&Term> = vec![];
        let mut multi_vars = BTreeSet::new();
        for h in &d.assumptions {
            let mut vars = BTreeSet::new();
            collect_unbound(h, &args, &mut vars);
            match vars.len() {
                0 => (),
                1 => unary.push((*vars.iter().next().unwrap(), h)),
                _ => {
                    multi_vars.extend(vars);
                    multi.push(h);
                }
            }
        }
        if unary.is_empty() && multi.is_empty() {
            if d.binders == g.binders {
                let mut weakened = args;
                for (i, slot) in weakened.iter_mut().enumerate() {
                    slot.get_or_insert(Term::Var(i));
                }
                if let Some(complete) = weakened.into_iter().collect::<Option<Vec<_>>>() {
                    if seen_complete.insert(complete.clone()) {
                        return take(complete, m);
                    }
                }
            }
            return Ok(None);
        }
        // When every premise must discharge (forward apply), any unary-unbound
        // premise that matched without deferring a universal donor exhaustively
        // constrains its variable, avoiding permutations of independent slots.
        if require_all {
            for &(_, h) in &unary {
                let mut had_deferred = false;
                if let Some(found) = self.match_premise_step(
                    stmts,
                    d,
                    g,
                    h,
                    &args,
                    missing,
                    require_all,
                    &mut had_deferred,
                    seen_partial,
                    seen_complete,
                    m,
                    take,
                )? {
                    return Ok(Some(found));
                }
                if !had_deferred {
                    return Ok(None);
                }
            }
            for h in multi {
                let mut had_deferred = false;
                if let Some(found) = self.match_premise_step(
                    stmts,
                    d,
                    g,
                    h,
                    &args,
                    missing,
                    require_all,
                    &mut had_deferred,
                    seen_partial,
                    seen_complete,
                    m,
                    take,
                )? {
                    return Ok(Some(found));
                }
            }
            return Ok(None);
        }
        // In backward expansion, a variable that appears only in unary
        // premises cannot be bound by any multi-variable premise, so trying
        // all its unary premises is complete and avoids permuting unrelated
        // slots.
        if let Some(isolated) = unary
            .iter()
            .map(|(v, _)| *v)
            .find(|v| !multi_vars.contains(v))
        {
            for &(v, h) in &unary {
                if v != isolated {
                    continue;
                }
                let mut had_deferred = false;
                if let Some(found) = self.match_premise_step(
                    stmts,
                    d,
                    g,
                    h,
                    &args,
                    missing,
                    require_all,
                    &mut had_deferred,
                    seen_partial,
                    seen_complete,
                    m,
                    take,
                )? {
                    return Ok(Some(found));
                }
            }
            return Ok(None);
        }
        // Try unary premises first so single-variable seeds can unlock
        // delayed universal matches on multi-variable premises.
        for &(_, h) in &unary {
            let mut had_deferred = false;
            if let Some(found) = self.match_premise_step(
                stmts,
                d,
                g,
                h,
                &args,
                missing,
                require_all,
                &mut had_deferred,
                seen_partial,
                seen_complete,
                m,
                take,
            )? {
                return Ok(Some(found));
            }
        }
        for h in multi {
            let mut had_deferred = false;
            if let Some(found) = self.match_premise_step(
                stmts,
                d,
                g,
                h,
                &args,
                missing,
                require_all,
                &mut had_deferred,
                seen_partial,
                seen_complete,
                m,
                take,
            )? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    fn apply(
        &self,
        stmts: Statements<'_>,
        g: &Statement,
        id: &str,
        premise_guided: bool,
        m: &mut Meter,
        accept: &mut impl FnMut(&Rule) -> bool,
    ) -> Search<Option<Rule>> {
        let d = stmts.get(id);
        let mut args = vec![None; d.binders.len()];
        if !bind(d, g, &d.conclusion, &g.conclusion, &mut args, m)? {
            return Ok(None);
        }
        if !premise_guided || args.iter().all(Option::is_some) {
            let Some(arguments) = args.into_iter().collect::<Option<Vec<_>>>() else {
                return Ok(None);
            };
            let mut premises = vec![];
            for h in &d.assumptions {
                let Some(p) = instantiate(h, &arguments, m)? else {
                    return Ok(None);
                };
                let Some(proof) = self.premise(stmts, g, &p, m)? else {
                    return Ok(None);
                };
                premises.push(proof);
            }
            let r = Rule::Apply {
                fact: id.into(),
                arguments,
                premises,
            };
            return Ok(accept(&r).then_some(r));
        }
        // Reject immediately if any already-bound premise cannot discharge.
        for h in &d.assumptions {
            if !all_bound(h, &args) {
                continue;
            }
            let Some(p) = instantiate_partial(h, &args, m)? else {
                return Ok(None);
            };
            if self.premise(stmts, g, &p, m)?.is_none() {
                return Ok(None);
            }
        }
        let mut seen_partial = BTreeSet::new();
        let mut seen_complete = BTreeSet::new();
        self.complete_args(
            stmts,
            d,
            g,
            args,
            true,
            &mut seen_partial,
            &mut seen_complete,
            m,
            &mut |arguments, m| {
                let mut premises = vec![];
                for h in &d.assumptions {
                    let Some(p) = instantiate(h, &arguments, m)? else {
                        return Ok(None);
                    };
                    let Some(proof) = self.premise(stmts, g, &p, m)? else {
                        return Ok(None);
                    };
                    premises.push(proof);
                }
                let r = Rule::Apply {
                    fact: id.into(),
                    arguments,
                    premises,
                };
                Ok(accept(&r).then_some(r))
            },
        )
    }

    // Search only edges at a demanded endpoint. The match must
    // determine all arguments of an earlier fact.
    fn edges<R>(
        &self,
        stmts: Statements<'_>,
        g: &Statement,
        start: &Term,
        end: Option<&Term>,
        m: &mut Meter,
        mut take: impl FnMut(Link, &Term, &mut Meter) -> Search<Option<R>>,
    ) -> Search<Option<R>> {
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
        for (id, reverse) in lookup(&self.ends, &self.var_ends, start) {
            let reverse = *reverse;
            let d = stmts.get(id);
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
        stmts: Statements<'_>,
        g: &Statement,
        premise_guided: bool,
        m: &mut Meter,
        accept: &mut impl FnMut(&Rule) -> bool,
    ) -> Search<Option<Rule>> {
        m.visit()?;
        let equality = g.conclusion.equality();
        if let Some((x, y)) = equality {
            if let Some(r) = self.edges(stmts, g, x, Some(y), m, |edge, _, _| {
                let r = Rule::Equality {
                    path: vec![edge],
                    argument: None,
                };
                Ok(accept(&r).then_some(r))
            })? {
                return Ok(Some(r));
            }
            if let Some((a, b, i)) = difference(x, y) {
                if let Some(r) = self.edges(stmts, g, a, Some(b), m, |edge, _, _| {
                    let r = Rule::Equality {
                        path: vec![edge],
                        argument: Some(i),
                    };
                    Ok(accept(&r).then_some(r))
                })? {
                    return Ok(Some(r));
                }
            }
            if let Some(r) = self.edges(stmts, g, x, None, m, |first, mid, m| {
                if x == mid || y == mid {
                    return Ok(None);
                }
                self.edges(stmts, g, mid, Some(y), m, |second, _, _| {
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
        for id in lookup(&self.conclusions, &self.var_conclusions, &g.conclusion) {
            m.visit()?;
            if equality.is_some() && stmts.get(id).assumptions.is_empty() {
                continue;
            }
            if let Some(r) = self.apply(stmts, g, id, premise_guided, m, accept)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    /// Generate candidate intermediate subgoals for one open goal `g`.
    /// Returns whether any candidate expansion was skipped due to term
    /// instantiation limits.
    pub(super) fn expand(
        &self,
        stmts: Statements<'_>,
        g: &Statement,
        m: &mut Meter,
        emit: &mut impl FnMut(Statement) -> Search<bool>,
    ) -> Search<bool> {
        m.visit()?;
        let mut hit_limit = false;
        let mut propose = |conclusion: Term, m: &mut Meter| -> Search<bool> {
            m.visit()?;
            let sub = tighten(g, conclusion);
            emit(sub)
        };
        if let Some((lhs, rhs)) = g.conclusion.equality() {
            if lhs != rhs {
                // 1. Congruence decomposition (single- and multi-argument).
                if let (
                    Term::App {
                        sort: sa,
                        symbol: fa,
                        args: xs,
                    },
                    Term::App {
                        sort: sb,
                        symbol: fb,
                        args: ys,
                    },
                ) = (lhs, rhs)
                {
                    if sa == sb && fa == fb && xs.len() == ys.len() {
                        let diffs: Vec<usize> = xs
                            .iter()
                            .zip(ys)
                            .enumerate()
                            .filter_map(|(i, (a, b))| (a != b).then_some(i))
                            .collect();
                        if diffs.len() == 1 {
                            let i = diffs[0];
                            if !propose(Term::eq(xs[i].clone(), ys[i].clone()), m)? {
                                return Ok(hit_limit);
                            }
                        } else if diffs.len() >= 2 {
                            let i = diffs[0];
                            let mut mid_args = xs.clone();
                            mid_args[i] = ys[i].clone();
                            let mid = Term::App {
                                sort: sa.clone(),
                                symbol: fa.clone(),
                                args: mid_args,
                            };
                            if !propose(Term::eq(lhs.clone(), mid.clone()), m)? {
                                return Ok(hit_limit);
                            }
                            if !propose(Term::eq(mid, rhs.clone()), m)? {
                                return Ok(hit_limit);
                            }
                        }
                    }
                }
                // 2. Bidirectional 1-step equality peeling.
                if self
                    .edges(stmts, g, lhs, None, m, |_, mid, m| {
                        if mid != lhs
                            && mid != rhs
                            && !propose(Term::eq(mid.clone(), rhs.clone()), m)?
                        {
                            return Ok(Some(()));
                        }
                        Ok(None)
                    })?
                    .is_some()
                {
                    return Ok(hit_limit);
                }
                if self
                    .edges(stmts, g, rhs, None, m, |_, mid, m| {
                        if mid != rhs
                            && mid != lhs
                            && !propose(Term::eq(lhs.clone(), mid.clone()), m)?
                        {
                            return Ok(Some(()));
                        }
                        Ok(None)
                    })?
                    .is_some()
                {
                    return Ok(hit_limit);
                }
                // 3. Reversed conditional equality orientation.
                let flipped = Term::eq(rhs.clone(), lhs.clone());
                for id in lookup(&self.conclusions, &self.var_conclusions, &flipped) {
                    m.visit()?;
                    let d = stmts.get(id);
                    if d.assumptions.is_empty() {
                        continue;
                    }
                    let mut args = vec![None; d.binders.len()];
                    if bind(d, g, &d.conclusion, &flipped, &mut args, m)? {
                        if !propose(flipped, m)? {
                            return Ok(hit_limit);
                        }
                        break;
                    }
                }
            }
        }
        // 4. Backward rule application / premise decomposition.
        for id in lookup(&self.conclusions, &self.var_conclusions, &g.conclusion) {
            m.visit()?;
            let d = stmts.get(id);
            if d.assumptions.is_empty() {
                continue;
            }
            let mut args = vec![None; d.binders.len()];
            if !bind(d, g, &d.conclusion, &g.conclusion, &mut args, m)? {
                continue;
            }
            let mut seen_partial = BTreeSet::new();
            let mut seen_complete = BTreeSet::new();
            if self
                .complete_args(
                    stmts,
                    d,
                    g,
                    args,
                    false,
                    &mut seen_partial,
                    &mut seen_complete,
                    m,
                    &mut |complete, m| {
                    let mut needed = vec![];
                    for h in &d.assumptions {
                        let Some(p) = instantiate(h, &complete, m)? else {
                            hit_limit = true;
                            return Ok(None);
                        };
                        if self.premise(stmts, g, &p, m)?.is_none() {
                            needed.push(p);
                        }
                    }
                    for p in needed {
                        if !propose(p, m)? {
                            return Ok(Some(()));
                        }
                    }
                    Ok(None)
                })?
                .is_some()
            {
                return Ok(hit_limit);
            }
        }
        Ok(hit_limit)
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
