//! Interpret de Bruijn variables under each occurrence's scope. Only
//! closed, exact word representations may cross into the proof model.
use hale_model::proof::{Compare, Condition, Term};
use serde::Deserialize;
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, String>;
type Predicate = Condition<usize>;

#[derive(Deserialize)]
pub(super) struct Declaration {
    pub schema: usize,
    pub name: String,
    pub components: serde_json::Value,
    pub module: String,
    pub kind: String,
    pub root: bool,
    #[serde(rename = "unsafe")]
    is_unsafe: bool,
    partial: bool,
    level_params: Vec<String>,
    #[serde(rename = "type")]
    ty: usize,
    value: Option<usize>,
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Node {
    Const {
        name: String,
    },
    App {
        r#fn: usize,
        arg: usize,
    },
    Bvar {
        index: usize,
    },
    Forall {
        name: String,
        r#type: usize,
        body: usize,
    },
    Lam {
        r#type: usize,
        body: usize,
    },
    Let {
        r#type: usize,
        value: usize,
        body: usize,
    },
    Proj {
        name: String,
        index: usize,
        body: usize,
    },
    Nat {
        value: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scalar {
    Signed,
    Unsigned,
    Bits,
    Bool,
}

impl Scalar {
    pub fn lean(self) -> &'static str {
        match self {
            Self::Signed => "Int64",
            Self::Unsigned => "UInt64",
            Self::Bits => "BitVec 64",
            Self::Bool => "Bool",
        }
    }

    pub fn bits(self, name: &str) -> String {
        match self {
            Self::Bits | Self::Bool => name.to_owned(),
            _ => format!("{name}.toBitVec"),
        }
    }
}

pub(super) enum Translation {
    Function(Scalar, Term),
    Claim(Predicate),
}

pub(super) struct Item {
    pub parameters: Vec<(String, Scalar)>,
    pub translation: Translation,
}

impl Declaration {
    // Every interned node belongs to the type or the value. Proof bodies
    // are deliberately absent from the executable dependency graph.
    pub(super) fn uses(&self) -> impl Iterator<Item = &str> {
        self.nodes.iter().filter_map(|node| match node {
            Node::Const { name } => Some(name.as_str()),
            _ => None,
        })
    }

    fn node(&self, id: usize) -> Result<&Node> {
        self.nodes
            .get(id)
            .ok_or_else(|| format!("invalid expression index {id}"))
    }

    fn spine(&self, mut id: usize) -> Result<(&str, Vec<usize>)> {
        let mut args = vec![];
        while let Node::App { r#fn, arg } = self.node(id)? {
            if *r#fn >= id || args.len() >= 64 {
                return Err("invalid or oversized application".into());
            }
            args.push(*arg);
            id = *r#fn;
        }
        args.reverse();
        match self.node(id)? {
            Node::Const { name } => Ok((name, args)),
            _ => Err(format!("expected a constant at node {id}")),
        }
    }

    fn numeral(&self, id: usize) -> Option<u64> {
        let lit = |idx: usize| match self.nodes.get(idx)? {
            Node::Nat { value } => value.parse().ok(),
            _ => None,
        };
        if let Some(n) = lit(id) {
            return Some(n);
        }
        match self.spine(id).ok()? {
            ("OfNat.ofNat", args) if args.len() == 3 => lit(args[1]),
            _ => None,
        }
    }

    fn scalar(&self, id: usize) -> Result<Scalar> {
        let (head, args) = self.spine(id)?;
        match (head, args.as_slice()) {
            ("Int64", []) => Ok(Scalar::Signed),
            ("UInt64", []) => Ok(Scalar::Unsigned),
            ("BitVec", [w]) if self.numeral(*w) == Some(64) => Ok(Scalar::Bits),
            _ => Err(format!("unsupported scalar {head} at node {id}")),
        }
    }

    fn supported(&self) -> Result<()> {
        if self.is_unsafe || self.partial {
            return Err("unsafe or partial declaration".into());
        }
        if !self.level_params.is_empty() {
            return Err("universe-polymorphic declaration".into());
        }
        if !matches!(self.kind.as_str(), "def" | "theorem") {
            return Err(format!("unsupported declaration kind {}", self.kind));
        }
        Ok(())
    }

    pub fn lower(&self, rows: &BTreeMap<String, Declaration>) -> Result<Item> {
        self.supported()?;
        let mut parameters = vec![];
        let mut ty = self.ty;
        while let Node::Forall { name, r#type, body } = self.node(ty)? {
            let t = match self.scalar(*r#type) {
                Ok(t) => t,
                Err(_)
                    if self.kind == "theorem"
                        && matches!(self.node(*r#type)?,Node::Const{name} if name=="Bool") =>
                {
                    Scalar::Bool
                }
                Err(_) => break,
            };
            if parameters.len() >= 32 {
                return Err("more than 32 word parameters".into());
            }
            parameters.push((name.clone(), t));
            ty = *body;
        }
        let mut scope = (0..parameters.len()).map(|i| Some(Term::Arg(i))).collect();
        let mut ctx = Lower {
            rows,
            fuel: 2048,
            formula: self.kind == "theorem",
        };
        let translation = if self.kind == "theorem" {
            Translation::Claim(ctx.prop(self, ty, &mut scope, 0)?)
        } else {
            Translation::Function(self.scalar(ty)?, ctx.apply(self, scope, 0)?)
        };
        // Substituting let-bound values can make the result deeper than
        // the source walk. Stay inside the frontend's 128-level limit.
        let size = match &translation {
            Translation::Function(_, term) => term.nodes(),
            Translation::Claim(p) => p.nodes(),
        };
        if size > 120 {
            return Err("expanded term exceeds 120 nodes".into());
        }
        Ok(Item {
            parameters,
            translation,
        })
    }
}

// None accounts for a proof binder in a dependent arrow. It shifts de
// Bruijn indices but cannot be used as a word or silently discharged.
type Scope = Vec<Option<Term>>;

struct Lower<'a> {
    rows: &'a BTreeMap<String, Declaration>,
    fuel: usize,
    formula: bool,
}

fn literal(value: Option<u64>) -> Result<Term> {
    let n = value.ok_or("literal exceeds 64 bits")?;
    // Split the upper half into representable signed literals.
    Ok(if n <= i64::MAX as u64 {
        Term::Lit(n as i64)
    } else {
        let high = Term::Add(Term::Lit(i64::MAX).into(), Term::Lit(1).into());
        Term::Add(high.into(), Term::Lit((n - (1u64 << 63)) as i64).into())
    })
}

impl Lower<'_> {
    fn step(&mut self, depth: usize, size: usize) -> Result<()> {
        if depth > 64 || self.fuel < size {
            return Err("expression expansion limit".into());
        }
        self.fuel -= size;
        Ok(())
    }

    fn apply(&mut self, d: &Declaration, mut scope: Scope, depth: usize) -> Result<Term> {
        d.supported()?;
        let mut value = d
            .value
            .ok_or_else(|| format!("no definition body for {}", d.name))?;
        let mut ty = d.ty;
        for _ in &scope {
            let Node::Lam { r#type, body } = d.node(value)? else {
                return Err("expected lambda".into());
            };
            d.scalar(*r#type)?;
            let Node::Forall {
                r#type, body: next, ..
            } = d.node(ty)?
            else {
                return Err("arity mismatch".into());
            };
            d.scalar(*r#type)?;
            value = *body;
            ty = *next;
        }
        d.scalar(ty)?;
        self.word(d, value, &mut scope, depth + 1)
    }

    fn word(
        &mut self,
        d: &Declaration,
        id: usize,
        scope: &mut Scope,
        depth: usize,
    ) -> Result<Term> {
        self.step(depth, 1)?;
        match d.node(id)? {
            Node::Bvar { index } => {
                let term = scope
                    .iter()
                    .rev()
                    .nth(*index)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| format!("unbound or proof variable at node {id}"))?;
                self.step(depth, term.nodes())?;
                return Ok(term.clone());
            }
            Node::Let {
                r#type,
                value,
                body,
            } => {
                d.scalar(*r#type)?;
                let v = self.word(d, *value, scope, depth + 1)?;
                scope.push(Some(v));
                let result = self.word(d, *body, scope, depth + 1);
                scope.pop();
                return result;
            }
            Node::Proj {
                name,
                index: 0,
                body,
            } if matches!(name.as_str(), "Int64" | "UInt64") => {
                return self.word(d, *body, scope, depth + 1)
            }
            _ => (),
        }
        let (head, args) = d.spine(id)?;
        let rows = self.rows;
        let formula = self.formula;
        let mut w = |i| self.word(d, i, scope, depth + 1);
        match (head, args.as_slice()) {
            ("OfNat.ofNat", [ty, _, _]) => {
                d.scalar(*ty)?;
                literal(d.numeral(id))
            }
            ("BitVec.ofNat", [width, n]) if d.numeral(*width) == Some(64) => literal(d.numeral(*n)),
            ("BitVec.intMax", [width]) if d.numeral(*width) == Some(64) => {
                literal(Some(i64::MAX as u64))
            }
            ("BitVec.intMin", [width]) if d.numeral(*width) == Some(64) => {
                literal(Some(1u64 << 63))
            }
            (
                "Int64.toBitVec" | "UInt64.toBitVec" | "Int64.ofUInt64" | "Int64.toUInt64"
                | "UInt64.toInt64" | "Int64.ofBitVec" | "UInt64.ofBitVec",
                [x],
            ) => w(*x),
            ("Neg.neg", [ty, _, x]) => {
                d.scalar(*ty)?;
                // Claim lowering folds unary minus on literals. Executable bodies preserve it.
                Ok(match w(*x)? {
                    Term::Lit(n) if formula => Term::Lit(n.wrapping_neg()),
                    value => Term::Neg(value.into()),
                })
            }
            ("HAdd.hAdd" | "HSub.hSub" | "HMul.hMul", [a, b, c, _, x, y])
                if d.scalar(*a)? == d.scalar(*b)? && d.scalar(*b)? == d.scalar(*c)? =>
            {
                let (l, r) = (w(*x)?.into(), w(*y)?.into());
                Ok(match head {
                    "HAdd.hAdd" => Term::Add(l, r),
                    "HSub.hSub" => Term::Sub(l, r),
                    _ => Term::Mul(l, r),
                })
            }
            _ => {
                let Some(callee) = rows.get(head) else {
                    return Err(format!("unsupported word {head} at node {id}"));
                };
                let supplied = args
                    .into_iter()
                    .map(|i| w(i).map(Some))
                    .collect::<Result<Scope>>()?;
                self.apply(callee, supplied, depth + 1)
            }
        }
    }

    // A Bool parameter is the total predicate (input == 1). Its
    // surjectivity is checked by boolInputs in the isolated replay module.
    fn boolean(
        &mut self,
        d: &Declaration,
        id: usize,
        scope: &Scope,
        depth: usize,
    ) -> Result<Predicate> {
        self.step(depth, 1)?;
        if let Node::Bvar { index } = d.node(id)? {
            let Some(Some(Term::Arg(slot))) = scope.iter().rev().nth(*index) else {
                return Err("expected Bool input".into());
            };
            return Ok(Condition::Compare(
                Compare::Eq,
                Term::Arg(*slot),
                Term::Lit(1),
            ));
        }
        let (head, args) = d.spine(id)?;
        match (head, args.as_slice()) {
            ("Bool.true" | "Bool.false", []) => Ok(Condition::Bool(head == "Bool.true")),
            ("Bool.not", [p]) => Ok(Condition::Not(
                self.boolean(d, *p, scope, depth + 1)?.into(),
            )),
            ("Bool.and" | "Bool.or", [p, q]) => {
                let a = self.boolean(d, *p, scope, depth + 1)?.into();
                let b = self.boolean(d, *q, scope, depth + 1)?.into();
                Ok(if head == "Bool.and" {
                    Condition::And(a, b)
                } else {
                    Condition::Or(a, b)
                })
            }
            _ => Err(format!("unsupported Bool expression {head} at node {id}")),
        }
    }

    fn prop(
        &mut self,
        d: &Declaration,
        id: usize,
        scope: &mut Scope,
        depth: usize,
    ) -> Result<Predicate> {
        self.step(depth, 1)?;
        if let Node::Forall { r#type, body, .. } = d.node(id)? {
            if let Node::Const { name } = d.node(*r#type)? {
                if !matches!(name.as_str(), "True" | "False") {
                    return Err(format!(
                        "unsupported binder domain {name} at node {}",
                        r#type
                    ));
                }
            }
            let premise = self.prop(d, *r#type, scope, depth + 1)?;
            scope.push(None);
            let conclusion = self.prop(d, *body, scope, depth + 1)?;
            scope.pop();
            return Ok(Condition::Implies(premise.into(), conclusion.into()));
        }
        if let Node::Let {
            r#type,
            value,
            body,
        } = d.node(id)?
        {
            d.scalar(*r#type)?;
            let v = self.word(d, *value, scope, depth + 1)?;
            scope.push(Some(v));
            let result = self.prop(d, *body, scope, depth + 1);
            scope.pop();
            return result;
        }
        let (head, args) = d.spine(id)?;
        match (head, args.as_slice()) {
            ("True" | "False", []) => Ok(Condition::Bool(head == "True")),
            ("Not", [p]) => Ok(Condition::Not(self.prop(d, *p, scope, depth + 1)?.into())),
            ("Iff", [p, q]) => {
                let a = self.prop(d, *p, scope, depth + 1)?;
                let b = self.prop(d, *q, scope, depth + 1)?;
                self.step(depth, a.nodes() + b.nodes() + 2)?;
                Ok(Condition::And(
                    Condition::Implies(a.clone().into(), b.clone().into()).into(),
                    Condition::Implies(b.into(), a.into()).into(),
                ))
            }
            ("And" | "Or", [p, q]) => {
                let a = self.prop(d, *p, scope, depth + 1)?.into();
                let b = self.prop(d, *q, scope, depth + 1)?.into();
                Ok(if head == "And" {
                    Condition::And(a, b)
                } else {
                    Condition::Or(a, b)
                })
            }
            ("Eq", [ty, x, y]) if matches!(d.node(*ty)?,Node::Const{name} if name=="Bool") => {
                let p = self.boolean(d, *x, scope, depth + 1)?;
                match d.node(*y)? {
                    Node::Const { name } if name == "Bool.true" => Ok(p),
                    Node::Const { name } if name == "Bool.false" => Ok(Condition::Not(p.into())),
                    _ => Err("expected a Boolean literal on the right".into()),
                }
            }
            ("Eq" | "Ne", [ty, x, y]) | ("LE.le" | "LT.lt" | "GE.ge" | "GT.gt", [ty, _, x, y]) => {
                // An Int comparison is exact when both sides are explicit
                // signed views of words. Never narrow an arbitrary Int.
                let (t, x, y) = if matches!(d.node(*ty)?,Node::Const{name} if name=="Int") {
                    let view = |idx| match d.spine(idx)? {
                        ("Int64.toInt", args) if args.len() == 1 => Ok(args[0]),
                        ("BitVec.toInt", args)
                            if args.len() == 2 && d.numeral(args[0]) == Some(64) =>
                        {
                            Ok(args[1])
                        }
                        _ => Err("unbounded Int expression".to_string()),
                    };
                    (Scalar::Signed, view(*x)?, view(*y)?)
                } else {
                    (d.scalar(*ty)?, *x, *y)
                };
                let cmp = match head {
                    "Eq" => Compare::Eq,
                    "Ne" => Compare::Ne,
                    _ if t != Scalar::Signed => {
                        return Err("unsigned order is not signed order".into())
                    }
                    "LE.le" => Compare::Le,
                    "LT.lt" => Compare::Lt,
                    "GE.ge" => Compare::Ge,
                    _ => Compare::Gt,
                };
                Ok(Condition::Compare(
                    cmp,
                    self.word(d, x, scope, depth + 1)?,
                    self.word(d, y, scope, depth + 1)?,
                ))
            }
            _ => Err(format!("unsupported proposition {head} at node {id}")),
        }
    }
}
