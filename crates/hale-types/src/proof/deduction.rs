//! Local proof plans on a scoped term DAG. Application producers assign
//! identities to terms. No name, domain, declaration body or tactic enters
//! the search. A returned plan requires independent typed replay.
use std::collections::{BTreeMap, VecDeque};

pub type Id = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Atom,
    Apply(Id, Id),
    /// Scoped equality operator (including its carrier), then the operands.
    Equal(Id, Id, Id),
    And(Id, Id),
    Iff(Id, Id),
    Or(Id, Id),
    Implies(Id, Id),
    True,
    False,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Local(usize),
    Projection(usize, bool),
    Absurd(usize),
    Truth,
    Refl,
    Chain(Vec<(usize, bool)>),
    Congruence(Vec<(usize, bool)>),
    Both(Box<Step>, Box<Step>),
    Equivalence(Box<Step>, Box<Step>),
    Injection(bool, Box<Step>),
    Introduce(Box<Step>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Exhausted;

type Search = Result<Option<Step>, Exhausted>;
type Path = Vec<(usize, bool)>;

// A producer cannot request unlimited expansion of a shared subterm.
// Never convert an interrupted search into a negative proof verdict.
const WORK: usize = 8192;
const DEPTH: usize = 32;
struct Planner<'a> {
    forms: &'a [Form],
    slots: Vec<Option<Id>>,
    work: usize,
    convert: bool,
}

impl Planner<'_> {
    fn charge(&mut self, n: usize) -> Result<(), Exhausted> {
        self.work = self.work.checked_sub(n).ok_or(Exhausted)?;
        Ok(())
    }
    fn form(&self, id: Id) -> Form {
        self.forms.get(id).copied().unwrap_or(Form::Atom)
    }
    // Shortest hypothesis path in binder order. Reverse steps carry
    // direction explicitly and are justified by equality elimination.
    fn path(&mut self, start: Id, end: Id, carrier: Option<Id>) -> Result<Option<Path>, Exhausted> {
        if start == end {
            return Ok(Some(vec![]));
        }
        let start = (start, carrier);
        let mut queue = VecDeque::from([start]);
        let mut parent = BTreeMap::from([(start, (start, 0, false))]);
        while let Some(from @ (x, ty)) = queue.pop_front() {
            self.charge(1 + self.slots.len())?;
            for (slot, h) in self.slots.iter().enumerate() {
                let Some(h) = *h else { continue };
                let Form::Equal(c, a, b) = self.form(h) else {
                    continue;
                };
                if ty.is_some_and(|t| t != c) {
                    continue;
                }
                let (y, reverse) = if a == x {
                    (b, false)
                } else if b == x {
                    (a, true)
                } else {
                    continue;
                };
                let to = (y, Some(c));
                if parent.contains_key(&to) {
                    continue;
                }
                parent.insert(to, (from, slot, reverse));
                if y == end {
                    let mut path = vec![];
                    let mut at = to;
                    while at != start {
                        let (previous, i, flip) = parent[&at];
                        path.push((i, flip));
                        at = previous;
                    }
                    path.reverse();
                    return Ok(Some(path));
                }
                queue.push_back(to);
            }
        }
        Ok(None)
    }

    fn under(&mut self, domain: Id, body: Id, depth: usize) -> Search {
        self.slots.push(Some(domain));
        let r = self.derive(body, depth);
        self.slots.pop();
        r
    }

    fn derive(&mut self, goal: Id, depth: usize) -> Search {
        if depth >= DEPTH {
            return Err(Exhausted);
        }
        self.charge(1 + self.slots.len())?;
        let next = depth + 1;
        for (slot, h) in self.slots.iter().enumerate().rev() {
            let Some(h) = *h else { continue };
            if h == goal {
                return Ok(Some(Step::Local(slot)));
            }
            match self.form(h) {
                Form::False => return Ok(Some(Step::Absurd(slot))),
                Form::And(a, b) if a == goal || b == goal => {
                    return Ok(Some(Step::Projection(slot, a != goal)))
                }
                _ => (),
            }
        }
        let proof = match self.form(goal) {
            Form::True => Step::Truth,
            Form::Equal(c, x, y) => {
                if x == y {
                    Step::Refl
                } else if let Some(p) = self.path(x, y, Some(c))? {
                    Step::Chain(p)
                } else if let (Form::Apply(f, a), Form::Apply(g, b)) = (self.form(x), self.form(y))
                {
                    if f == g {
                        if let Some(p) = self.path(a, b, None)? {
                            return Ok(Some(Step::Congruence(p)));
                        }
                    }
                    return Ok(self.convert.then_some(Step::Refl));
                } else {
                    return Ok(self.convert.then_some(Step::Refl));
                }
            }
            Form::And(a, b) => {
                let Some(left) = self.derive(a, next)? else {
                    return Ok(None);
                };
                let Some(right) = self.derive(b, next)? else {
                    return Ok(None);
                };
                Step::Both(Box::new(left), Box::new(right))
            }
            // Both directions get a fresh slot. An identity witness may
            // work even when the two propositions have different syntax.
            Form::Iff(_, _) if self.convert => {
                if next >= DEPTH {
                    return Err(Exhausted);
                }
                self.charge(2 * (2 + self.slots.len()))?;
                let identity = || Box::new(Step::Local(self.slots.len()));
                Step::Equivalence(identity(), identity())
            }
            Form::Iff(a, b) => {
                let Some(fwd) = self.under(a, b, next)? else {
                    return Ok(None);
                };
                let Some(rev) = self.under(b, a, next)? else {
                    return Ok(None);
                };
                Step::Equivalence(Box::new(fwd), Box::new(rev))
            }
            Form::Or(a, b) => {
                if let Some(p) = self.derive(a, next)? {
                    Step::Injection(false, Box::new(p))
                } else if let Some(p) = self.derive(b, next)? {
                    Step::Injection(true, Box::new(p))
                } else {
                    return Ok(None);
                }
            }
            Form::Implies(a, b) => {
                let Some(p) = self.under(a, b, next)? else {
                    return Ok(None);
                };
                Step::Introduce(Box::new(p))
            }
            _ => return Ok(None),
        };
        Ok(Some(proof))
    }
}

/// Slots are in telescope order. Data arguments and definitions occupy
/// slots but cannot be selected as hypotheses.
pub fn discover(forms: &[Form], slots: &[Option<Id>], goal: Id) -> Search {
    let mut planner = Planner {
        forms,
        slots: slots.to_vec(),
        work: WORK,
        convert: false,
    };
    // Prefer fully connected paths. A second traversal can propose
    // conversion at leaves, sharing the first traversal's work budget.
    match planner.derive(goal, 0)? {
        None if matches!(
            planner.form(goal),
            Form::And(..) | Form::Iff(..) | Form::Or(..) | Form::Implies(..)
        ) =>
        {
            planner.convert = true;
            planner.derive(goal, 0)
        }
        proposal => Ok(proposal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_are_directed_and_keep_data_slots() {
        use Form::*;
        let mut terms = [
            Atom,
            Atom,
            Atom,
            Equal(8, 0, 1),
            Equal(8, 2, 1),
            Equal(8, 0, 2),
            Apply(8, 0),
            Apply(8, 2),
            Atom,
            Equal(8, 6, 7),
        ];
        let h = [Some(3), None, Some(4)];
        assert_eq!(
            discover(&terms, &h, 5),
            Ok(Some(Step::Chain(vec![(0, false), (2, true)])))
        );
        assert_eq!(
            discover(&terms, &h, 9),
            Ok(Some(Step::Congruence(vec![(0, false), (2, true)])))
        );
        assert_eq!(discover(&terms, &h[..2], 9), Ok(None));
        terms[4] = Equal(1, 2, 1);
        assert_eq!(discover(&terms, &h, 5), Ok(None));
        assert_eq!(discover(&terms, &h, 9), Ok(None));
    }

    #[test]
    fn introductions_are_scoped_and_share_a_budget() {
        use Form::*;
        let terms = [
            Atom,
            Atom,
            And(0, 1),
            And(1, 0),
            Iff(2, 3),
            Iff(0, 1),
            And(6, 6),
        ];
        assert!(matches!(
            discover(&terms, &[], 4),
            Ok(Some(Step::Equivalence(..)))
        ));
        assert_eq!(
            discover(&terms, &[], 5),
            Ok(Some(Step::Equivalence(
                Box::new(Step::Local(0)),
                Box::new(Step::Local(0)),
            )))
        );
        assert_eq!(discover(&terms, &[], 6), Err(Exhausted));
    }

    #[test]
    fn conversion_is_a_fallback_below_connectives() {
        use Form::*;
        let forms = [
            Atom,
            Atom,
            Equal(0, 0, 1),
            True,
            Or(2, 3),
            And(2, 3),
            Iff(0, 1),
        ];
        assert_eq!(
            discover(&forms, &[], 4),
            Ok(Some(Step::Injection(true, Box::new(Step::Truth))))
        );
        assert_eq!(
            discover(&forms, &[], 5),
            Ok(Some(Step::Both(
                Box::new(Step::Refl),
                Box::new(Step::Truth)
            )))
        );
        let id = || Box::new(Step::Local(2));
        assert_eq!(
            discover(&forms, &[None, None], 6),
            Ok(Some(Step::Equivalence(id(), id())))
        );

        let mut deep = vec![Atom, Atom, Iff(0, 1)];
        for i in 0..DEPTH - 1 {
            deep.push(Implies(0, i + 2));
        }
        // Make sure no nested hypothesis can solve the equivalence.
        assert_eq!(discover(&deep, &[], deep.len() - 1), Err(Exhausted));
    }
}
