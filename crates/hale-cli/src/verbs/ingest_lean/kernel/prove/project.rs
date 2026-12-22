//! Project a checked kernel occurrence graph to exact index obligations.
use hale_model::proof::index::{Binder, Expr, Proposition, Statement};
use hale_types::proof::index::MAX_NODES;
use serde_json::{json, Value};

pub(super) fn project(row: &Value) -> Result<Statement, String> {
    let mut projection = Projection {
        nodes: &row["nodes"],
        uses: &row["occurrences"],
        slots: Vec::new(),
        visited: 0,
        at: None,
    };
    projection.statement(row).ok_or_else(|| {
        if projection.visited > MAX_NODES {
            return format!("expanded statement exceeds {MAX_NODES} index nodes");
        }
        if row["level_params"] != json!([]) {
            return "universe-polymorphic declaration".to_string();
        }
        if let Some((role, mut o)) = projection.at {
            while projection.node(o).is_some_and(|n| n["op"] == "app") {
                let Some(f) = id(&projection.uses[o]["children"][0]) else {
                    break;
                };
                o = f;
            }
            if let Some(n) = projection.node(o) {
                let head = n["name"].as_str().or(n["op"].as_str()).unwrap_or("unknown");
                return format!("unsupported {role}: {head}");
            }
        }
        "unsupported index declaration".to_string()
    })
}

fn id(v: &Value) -> Option<usize> {
    usize::try_from(v.as_u64()?).ok()
}

fn constant(n: &Value) -> Option<&str> {
    let name = n["name"].as_str()?;
    let z = json!({"op":"zero"});
    let levels = match name {
        "Eq" | "Ne" => json!([{"op":"succ","arg":z}]),
        "LE.le" | "LT.lt" | "Odd" | "OfNat.ofNat" | "instHAdd" | "instHMul" => json!([z]),
        "HAdd.hAdd" | "HMul.hMul" => json!([z, z, z]),
        _ => json!([]),
    };
    (n["op"] == "const"
        && n["components"] == json!(name.split('.').collect::<Vec<_>>())
        && n["levels"] == levels)
        .then_some(name)
}

struct Projection<'a> {
    nodes: &'a Value,
    uses: &'a Value,
    // Lean counts proof binders in de Bruijn indices. Hale counts only data arguments.
    slots: Vec<Option<(usize, Binder)>>,
    visited: usize,
    at: Option<(&'static str, usize)>,
}

impl<'a> Projection<'a> {
    // A shared term may occur exponentially often in the statement tree.
    // Stop at the consumer's capacity before allocating the expanded IR.
    fn visit(&mut self) -> Option<()> {
        self.visited += 1;
        (self.visited <= MAX_NODES).then_some(())
    }

    fn node(&self, o: usize) -> Option<&'a Value> {
        self.nodes.get(id(&self.uses[o]["expr"])?)
    }

    fn ty(&self, o: usize) -> Option<&'a Value> {
        self.nodes.get(id(&self.uses[o]["type"])?)
    }

    fn variable(&self, node: &Value) -> Option<&(usize, Binder)> {
        (node["op"] == "bvar").then_some(())?;
        self.slots.iter().rev().nth(id(&node["index"])?)?.as_ref()
    }

    fn bound(&self, node: &Value) -> Option<usize> {
        let (i, Binder::Nat) = self.variable(node)? else {
            return None;
        };
        Some(*i)
    }

    fn domain(&self, n: &Value) -> Option<Binder> {
        match n["op"].as_str()? {
            "const" if constant(n)? == "Nat" => Some(Binder::Nat),
            "app" if constant(&self.nodes[id(&n["fn"])?])? == "Fin" => {
                Some(Binder::Fin(self.bound(&self.nodes[id(&n["arg"])?])?))
            }
            _ => None,
        }
    }

    fn statement(&mut self, row: &Value) -> Option<Statement> {
        if row["kind"] != "theorem"
            || row["unsafe"] != false
            || row["partial"] != false
            || row["level_params"] != json!([])
        {
            return None;
        }
        let mut o = id(&row["type_occurrence"])?;
        let mut binders = Vec::new();
        let mut data = 0;
        while self.node(o)?["op"] == "forall" {
            self.visit()?;
            self.is_prop(o)?;
            let children = &self.uses[o]["children"];
            let domain = id(&children[0])?;
            self.at = Some(("binder domain", domain));
            if self.uses[o]["proof_binder"].as_bool()? {
                binders.push(Binder::Assume(self.prop(domain)?));
                self.slots.push(None);
            } else {
                (self.ty(domain)?
                    == &json!({"op":"sort","level":{"op":"succ","arg":{"op":"zero"}}}))
                    .then_some(())?;
                let sort = self.domain(self.node(domain)?)?;
                self.slots.push(Some((data, sort.clone())));
                data += 1;
                binders.push(sort);
            }
            o = id(&children[1])?;
        }
        Some(Statement {
            binders,
            conclusion: self.prop(o)?,
        })
    }

    fn is_prop(&self, o: usize) -> Option<()> {
        (self.ty(o)? == &json!({"op":"sort","level":{"op":"zero"}})).then_some(())
    }

    fn spine(&self, mut o: usize) -> Option<(&'a str, Vec<usize>)> {
        let mut args = Vec::new();
        while self.node(o)?["op"] == "app" {
            if args.len() == 6 {
                return None;
            }
            let children = &self.uses[o]["children"];
            args.push(id(&children[1])?);
            o = id(&children[0])?;
        }
        args.reverse();
        Some((constant(self.node(o)?)?, args))
    }

    fn prop(&mut self, o: usize) -> Option<Proposition> {
        self.visit()?;
        let previous = self.at.replace(("proposition", o));
        let result = self.proposition_at(o)?;
        self.at = previous;
        Some(result)
    }

    fn proposition_at(&mut self, o: usize) -> Option<Proposition> {
        self.is_prop(o)?;
        let (h, args) = self.spine(o)?;
        use Proposition::*;
        Some(match (h, args.as_slice()) {
            ("Eq" | "Ne", [t, x, y]) => {
                let sort = self.domain(self.node(*t)?)?;
                let p = Eq(self.term(*x, &sort)?, self.term(*y, &sort)?);
                if h == "Ne" {
                    Not(p.into())
                } else {
                    p
                }
            }
            ("Not", [x]) => Not(self.prop(*x)?.into()),
            ("Odd", [t, i, x])
                if constant(self.node(*t)?)? == "Nat"
                    && constant(self.node(*i)?)? == "Nat.instSemiring" =>
            {
                Odd(self.term(*x, &Binder::Nat)?)
            }
            ("LE.le" | "LT.lt", [t, i, x, y]) if constant(self.node(*t)?)? == "Nat" => {
                let x = self.term(*x, &Binder::Nat)?;
                let y = self.term(*y, &Binder::Nat)?;
                match (h, constant(self.node(*i)?)?) {
                    ("LE.le", "instLENat") => Le(x, y),
                    ("LT.lt", "instLTNat") => Lt(x, y),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    fn term(&mut self, o: usize, sort: &Binder) -> Option<Expr> {
        self.visit()?;
        // A successful operand returns to the enclosing occurrence.
        // A refusal propagates before restoring, retaining its own head.
        let previous = self.at.replace(("term", o));
        let result = self.term_at(o, sort)?;
        self.at = previous;
        Some(result)
    }

    fn term_at(&mut self, o: usize, sort: &Binder) -> Option<Expr> {
        (&self.domain(self.ty(o)?)? == sort).then_some(())?;
        let node = self.node(o)?;
        if let Some((index, ty)) = self.variable(node) {
            return (sort == ty).then_some(Expr::Arg(*index));
        }
        if node["op"] == "nat" && sort == &Binder::Nat {
            return Some(Expr::Lit(node["value"].as_str()?.parse().ok()?));
        }
        let (h, args) = self.spine(o)?;
        Some(match (h, args.as_slice()) {
            ("Fin.rev" | "Fin.val", [n, x]) => {
                let fin = Binder::Fin(self.bound(self.node(*n)?)?);
                let x = self.term(*x, &fin)?.into();
                match h {
                    "Fin.rev" if sort == &fin => Expr::Rev(x),
                    "Fin.val" if sort == &Binder::Nat => Expr::Val(x),
                    _ => return None,
                }
            }
            _ if sort != &Binder::Nat => return None,
            ("OfNat.ofNat", [t, n, i])
                if constant(self.node(*t)?)? == "Nat"
                    && self.node(*n)?["op"] == "nat"
                    && self.spine(*i)? == ("instOfNatNat", vec![*n]) =>
            {
                self.term(*n, sort)?
            }
            ("HAdd.hAdd" | "HMul.hMul", [a, b, c, i, x, y])
                if a == b && b == c && constant(self.node(*a)?)? == "Nat" =>
            {
                let (inst, args) = self.spine(*i)?;
                let [t, base] = args.as_slice() else {
                    return None;
                };
                (t == a).then_some(())?;
                let x = self.term(*x, sort)?;
                let y = self.term(*y, sort)?.into();
                match (h, inst, constant(self.node(*base)?)?, x) {
                    ("HAdd.hAdd", "instHAdd", "instAddNat", x) => Expr::Add(x.into(), y),
                    ("HMul.hMul", "instHMul", "instMulNat", Expr::Lit(k)) => Expr::Scale(k, y),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }
}
