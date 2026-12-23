//! Lower standalone claims onto the same typed index statements as
//! imported declarations. Binder names do not escape their scope.
use hale_model::proof::{
    index::{Binder, Expr, Proposition as Prop, Statement},
    Predicate,
};
use hale_syntax::ast::{
    BinOp, ClaimBinder, ClaimProposition as Clause, Expr as Ast, Ident, Literal,
};

type Checked<T> = Result<T, String>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sort {
    Nat,
    Fin(usize),
}

#[derive(Default)]
struct Scope {
    names: Vec<(String, Sort)>,
}

impl Scope {
    fn lookup(&self, name: &Ident) -> Checked<(usize, Sort)> {
        self.names
            .iter()
            .enumerate()
            .find(|(_, (x, _))| *x == name.name)
            .map(|(i, (_, t))| (i, *t))
            .ok_or_else(|| format!("unbound theorem variable `{}`", name.name))
    }
    fn bind(&mut self, b: &ClaimBinder) -> Checked<Binder> {
        let name = &b.name.name;
        if self.lookup(&b.name).is_ok() {
            return Err(format!("duplicate theorem variable `{name}`"));
        }
        let (sort, binder) = match (b.sort.name.as_str(), &b.parameter) {
            ("Nat", None) => (Sort::Nat, Binder::Nat),
            ("Fin", Some(x)) => {
                let (n, Sort::Nat) = self.lookup(x)? else {
                    return Err("Fin requires a preceding Nat bound".into());
                };
                (Sort::Fin(n), Binder::Fin(n))
            }
            _ => return Err("expected Nat or Fin<size> in this theorem".into()),
        };
        self.names.push((name.clone(), sort));
        Ok(binder)
    }

    fn term(&self, e: &Ast, depth: u8) -> Checked<(Expr, Sort)> {
        let d = depth
            .checked_sub(1)
            .ok_or("theorem expression nesting exceeds 96")?;
        let finite = |receiver: &Ast| {
            let (x, sort) = self.term(receiver, d)?;
            if sort == Sort::Nat {
                return Err(String::from("expected a Fin receiver"));
            }
            Ok((Box::new(x), sort))
        };
        Ok(match e {
            Ast::Ident(id) => {
                let (i, t) = self.lookup(id)?;
                (Expr::Arg(i), t)
            }
            Ast::Field { receiver, name, .. } if name.name == "val" => {
                (Expr::Val(finite(receiver)?.0), Sort::Nat)
            }
            Ast::Call { callee, args, .. } if args.is_empty() => {
                let Ast::Field { receiver, name, .. } = callee.as_ref() else {
                    return Err("expected a finite index operation".into());
                };
                if name.name != "rev" {
                    return Err("expected rev() on a finite index".into());
                }
                let (x, sort) = finite(receiver)?;
                (Expr::Rev(x), sort)
            }
            Ast::Literal(Literal::Int(n), _) if *n >= 0 => (Expr::Lit(*n as u64), Sort::Nat),
            Ast::Literal(Literal::U64(n), _) => (Expr::Lit(*n), Sort::Nat),
            Ast::Binary {
                op, left, right, ..
            } => {
                let (x, Sort::Nat) = self.term(left, d)? else {
                    return Err("arithmetic expects Nat".into());
                };
                let (y, Sort::Nat) = self.term(right, d)? else {
                    return Err("arithmetic expects Nat".into());
                };
                let result = match (op, x, y) {
                    (BinOp::Add, x, y) => Expr::Add(x.into(), y.into()),
                    (BinOp::Mul, Expr::Lit(k), y) => Expr::Scale(k, y.into()),
                    _ => {
                        return Err(
                            "expected Nat addition or multiplication by a literal coefficient"
                                .into(),
                        )
                    }
                };
                (result, Sort::Nat)
            }
            _ => return Err("expected a Nat or Fin term".into()),
        })
    }

    fn atom(&self, e: &Ast) -> Checked<Prop> {
        let Ast::Binary {
            op, left, right, ..
        } = e
        else {
            return Err("expected a comparison in the theorem".into());
        };
        let (x, a) = self.term(left, 96)?;
        let (y, b) = self.term(right, 96)?;
        if a != b {
            return Err("theorem comparison requires identical types and finite bounds".into());
        }
        Ok(match op {
            BinOp::Eq => Prop::Eq(x, y),
            BinOp::NotEq => Prop::Not(Prop::Eq(x, y).into()),
            _ if a != Sort::Nat => {
                return Err("use .val for natural ordering of finite indices".into())
            }
            BinOp::Lt => Prop::Lt(x, y),
            BinOp::LtEq => Prop::Le(x, y),
            BinOp::Gt => Prop::Lt(y, x),
            BinOp::GtEq => Prop::Le(y, x),
            _ => return Err("expected a theorem comparison".into()),
        })
    }

    fn proposition(&mut self, p: &Clause) -> Checked<Prop> {
        match p {
            Clause::Atom(e) => self.atom(e),
            Clause::Not(p) => Ok(Prop::Not(self.proposition(p)?.into())),
            Clause::Exists(bs, p) => {
                let start = self.names.len();
                if start + bs.len() > super::index::MAX_NODES {
                    return Err("too many data binders for an existential theorem".into());
                }
                for b in bs {
                    if self.bind(b)? != Binder::Nat {
                        return Err("the index model supports existential Nat binders only".into());
                    }
                }
                let mut result = self.proposition(p)?;
                for i in (start..self.names.len()).rev() {
                    result = existential(i, result);
                }
                self.names.truncate(start);
                Ok(result)
            }
            _ => Err("universal binders and implications belong in the outer telescope".into()),
        }
    }
}

// Odd is the shared model's abbreviation for this exact quantified
// formula. Never capture an occurrence of the existential variable
// on its left side. Every other existential keeps its complete body.
fn existential(i: usize, p: Prop) -> Prop {
    fn independent(e: &Expr, i: usize) -> bool {
        match e {
            Expr::Lit(_) => true,
            Expr::Arg(j) => *j < i,
            Expr::Add(x, y) => independent(x, i) && independent(y, i),
            Expr::Rev(x) | Expr::Val(x) | Expr::Scale(_, x) => independent(x, i),
        }
    }
    if let Prop::Eq(x, y) = &p {
        let twice = Expr::Scale(2, Expr::Arg(i).into());
        if independent(x, i) && *y == Expr::Add(twice.into(), Expr::Lit(1).into()) {
            return Prop::Odd(x.clone());
        }
    }
    Prop::ExistsNat(p.into())
}

fn statement(mut p: &Clause) -> Checked<Statement> {
    let mut env = Scope::default();
    let mut binders = vec![];
    loop {
        match p {
            Clause::Forall(bs, q) => {
                for b in bs {
                    binders.push(env.bind(b)?);
                }
                p = q;
            }
            Clause::Implies(a, q) => {
                binders.push(Binder::Assume(env.proposition(a)?));
                p = q;
            }
            _ => break,
        }
    }
    Ok(Statement {
        binders,
        conclusion: env.proposition(p)?,
    })
}

pub fn lower(p: &Clause) -> Predicate {
    match statement(p) {
        Ok(s) => Predicate::Index(s),
        Err(why) => Predicate::InvalidIndex(why),
    }
}

pub(super) fn evaluate(
    s: &Statement,
    search: bool,
) -> Result<super::index::Candidate, super::Refusal> {
    use super::{
        index::{self, Error},
        Refusal,
    };
    use hale_syntax::error::ProofDiagnostic;
    let mut arity = 0;
    let mut assumptions = vec![];
    for b in &s.binders {
        match b {
            Binder::Assume(p) => assumptions.push(p.surface(arity)),
            Binder::Nat | Binder::Fin(_) => arity += 1,
        }
    }
    let mut report = ProofDiagnostic {
        ordinal: 0,
        kind: "unchecked",
        obligation: s.conclusion.surface(arity),
        assumptions,
        budgets: vec![],
        unsupported: vec![],
        detail: "Use --lean-derive to request a proof of this theorem".into(),
    };
    if search {
        match index::discover(s) {
            Ok(candidate) => return Ok(candidate),
            Err(Error::Invalid(why)) => {
                report.kind = "unsupported";
                report.detail = why.into();
                report.unsupported.push("index_proposition");
            }
            Err(Error::Limit {
                configured,
                consumed,
            }) => {
                report.kind = "exhausted";
                let mut b = super::diagnostic::limit(
                    if configured == index::MAX_NODES {
                        "index_nodes"
                    } else {
                        "index_search"
                    },
                    configured,
                    consumed + 1,
                );
                b.consumed = consumed;
                report.budgets.push(b);
                report.detail = "Index proof search exceeded its budget".into();
            }
            Err(Error::Coefficient) => {
                report.kind = "unsupported";
                report.unsupported.push("index_coefficient");
                report.detail = "An exact coefficient exceeds the arithmetic representation".into();
            }
            Err(Error::Open) => {
                report.kind = "unresolved";
                report.detail = "Index arithmetic did not establish the theorem".into();
            }
        }
    }
    Err(Refusal::Open(Box::new(report)))
}
