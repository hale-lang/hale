//! Tactic-free Lean 4 theorem and proof emitter targeting `HaleIR.Algebra`
//! (`lean/Verification/Algebra.lean`).
//!
//! Renders the original unnormalized `BitVec 64` verification condition and
//! replays every compiler-generated certificate via `decide +kernel` and `rfl`.
use super::replay::{assume_push, node_term, replay, select_cond_branch, ReplayError};
use hale_model::proof::{
    algebra::{
        BaseFact, CancelKind, Derivation, LinIneq, LinRefuteCert, LinStep, Proof, RingAtom,
        RingCert, RingPoly, SignedConclusion, SignedNode, SignedProof,
    },
    Compare, Condition, Term,
};
use std::fmt::Write;

pub fn render_word(t: &Term) -> String {
    match t {
        Term::Arg(i) => format!("x{i}"),
        Term::Lit(k) => format!("({k} : BitVec 64)"),
        Term::Neg(x) => format!("(-{})", render_word(x)),
        Term::BitNot(x) => format!("({} ^^^ (-1 : BitVec 64))", render_word(x)),
        Term::Shl(x, k) => format!("({} <<< ({k} : Nat))", render_word(x)),
        Term::Shr(x, k) => format!("({} >>> ({k} : Nat))", render_word(x)),
        Term::BitAnd(x, y) => format!("({} &&& {})", render_word(x), render_word(y)),
        Term::BitOr(x, y) => format!("({} ||| {})", render_word(x), render_word(y)),
        Term::BitXor(x, y) => format!("({} ^^^ {})", render_word(x), render_word(y)),
        Term::Add(x, y) => format!("({} + {})", render_word(x), render_word(y)),
        Term::Sub(x, y) => format!("({} - {})", render_word(x), render_word(y)),
        Term::Mul(x, y) => format!("({} * {})", render_word(x), render_word(y)),
        Term::If(p, x, y) => format!(
            "(if {} then {} else {})",
            render_cond(p),
            render_word(x),
            render_word(y)
        ),
        Term::Repeat(n, x, s) => format!(
            "(HaleControl.repeatAdd {} {} {})",
            render_word(n),
            render_word(x),
            render_word(s)
        ),
    }
}

pub fn render_cond(c: &Condition<usize>) -> String {
    match c {
        Condition::Bool(b) => if *b { "True" } else { "False" }.into(),
        Condition::Compare(op, a, b) => {
            let x = render_word(a);
            let y = render_word(b);
            match op {
                Compare::Eq => format!("({x} = {y})"),
                Compare::Ne => format!("({x} ≠ {y})"),
                c => format!("(({x}).toInt {} ({y}).toInt)", c.symbol()),
            }
        }
        Condition::Not(p) => format!("(¬ {})", render_cond(p)),
        Condition::And(p, q) => format!("({} ∧ {})", render_cond(p), render_cond(q)),
        Condition::Or(p, q) => format!("({} ∨ {})", render_cond(p), render_cond(q)),
        Condition::Implies(p, q) => format!("({} → {})", render_cond(p), render_cond(q)),
    }
}

// Simplifying an if can close the goal by reflexivity. Check the selected
// branch against its own proposition first, even when no goal will remain.
fn branch_proof(goal: &Condition<usize>, positive: bool, proof: &str) -> String {
    let sign = if positive { "" } else { "¬ " };
    format!("have selected : {sign}{} := {proof}", render_cond(goal))
}

fn wrap_negative_compare(op: Compare, inner_proof: &str) -> String {
    match op {
        Compare::Eq => inner_proof.to_owned(),
        Compare::Ne => format!("(fun hne => hne ({inner_proof}))"),
        Compare::Lt | Compare::Gt => format!("(Int.not_lt.mpr ({inner_proof}))"),
        Compare::Le | Compare::Ge => format!("(Int.not_le.mpr ({inner_proof}))"),
    }
}

fn render_ring_expr(t: &Term, atoms: &[RingAtom]) -> Result<String, ReplayError> {
    Ok(match t {
        Term::Lit(k) => format!("(HaleIR.Algebra.RingExpr.lit ({k} : BitVec 64))"),
        Term::Arg(i) => {
            let idx = atoms
                .iter()
                .position(|a| a == &RingAtom::Input(*i))
                .ok_or_else(|| ReplayError::Message(format!("missing atom Input({i})")))?;
            format!("(HaleIR.Algebra.RingExpr.var {idx})")
        }
        Term::Neg(x) => format!(
            "(HaleIR.Algebra.RingExpr.neg {})",
            render_ring_expr(x, atoms)?
        ),
        Term::Add(x, y) => format!(
            "(HaleIR.Algebra.RingExpr.add {} {})",
            render_ring_expr(x, atoms)?,
            render_ring_expr(y, atoms)?
        ),
        Term::Sub(x, y) => format!(
            "(HaleIR.Algebra.RingExpr.sub {} {})",
            render_ring_expr(x, atoms)?,
            render_ring_expr(y, atoms)?
        ),
        Term::Mul(x, y) => format!(
            "(HaleIR.Algebra.RingExpr.mul {} {})",
            render_ring_expr(x, atoms)?,
            render_ring_expr(y, atoms)?
        ),
        Term::If(..)
        | Term::Repeat(..)
        | Term::BitNot(..)
        | Term::Shl(..)
        | Term::Shr(..)
        | Term::BitAnd(..)
        | Term::BitOr(..)
        | Term::BitXor(..) => {
            let idx = atoms
                .iter()
                .position(|a| a == &RingAtom::Opaque(t.clone()))
                .ok_or_else(|| ReplayError::Message("missing opaque RingAtom".into()))?;
            format!("(HaleIR.Algebra.RingExpr.var {idx})")
        }
    })
}

fn render_poly_as_ring_expr(p: &RingPoly) -> String {
    if p.is_empty() {
        return "(HaleIR.Algebra.RingExpr.lit (0 : BitVec 64))".into();
    }
    let mut terms = Vec::with_capacity(p.len());
    for (m, &coeff) in p {
        let c_expr = format!("(HaleIR.Algebra.RingExpr.lit ({} : BitVec 64))", coeff as i64);
        if m.is_empty() {
            terms.push(c_expr);
        } else {
            let mono = m
                .iter()
                .map(|i| format!("(HaleIR.Algebra.RingExpr.var {i})"))
                .reduce(|acc, v| format!("(HaleIR.Algebra.RingExpr.mul {acc} {v})"))
                .unwrap();
            terms.push(format!("(HaleIR.Algebra.RingExpr.mul {c_expr} {mono})"));
        }
    }
    terms
        .into_iter()
        .reduce(|acc, t| format!("(HaleIR.Algebra.RingExpr.add {acc} {t})"))
        .unwrap()
}

fn render_ring_env(atoms: &[RingAtom]) -> String {
    let items: Vec<String> = atoms
        .iter()
        .map(|a| match a {
            RingAtom::Input(i) => format!("x{i}"),
            RingAtom::Opaque(t) => render_word(t),
        })
        .collect();
    format!("[{}]", items.join(", "))
}

/// Render `(pairs_list, hyps_hold_proof)` for `RingCert.factors`.
fn render_ring_ideal(
    cert: &RingCert,
    facts: &[(Condition<usize>, bool, String)],
) -> Result<(String, String), ReplayError> {
    let mut pairs = Vec::with_capacity(cert.factors.len());
    let mut proofs = Vec::with_capacity(cert.factors.len());
    for f in &cert.factors {
        let (cond, pos, h_expr) = facts
            .get(f.hypothesis)
            .ok_or_else(|| ReplayError::Message("missing ring hypothesis".into()))?;
        let Condition::Compare(cop, u, v) = cond else {
            return Err(ReplayError::Message("invalid ring hypothesis".into()));
        };
        let eq_proof = match (cop, pos) {
            (Compare::Eq, true) => h_expr.clone(),
            (Compare::Ne, false) => format!("(Classical.not_not.mp {h_expr})"),
            _ => return Err(ReplayError::Message("non-eq ring hypothesis".into())),
        };
        let q = render_poly_as_ring_expr(&f.multiplier);
        let ru = render_ring_expr(u, &cert.atoms)?;
        let rv = render_ring_expr(v, &cert.atoms)?;
        pairs.push(format!("({q}, ({ru}, {rv}))"));
        proofs.push(eq_proof);
    }
    let pairs_str = format!("[{}]", pairs.join(", "));
    let proof_str = proofs
        .into_iter()
        .rev()
        .fold("True.intro".to_string(), |acc, p| format!("⟨{p}, {acc}⟩"));
    Ok((pairs_str, proof_str))
}

fn emit_ring_eq_term(
    lhs: &Term,
    rhs: &Term,
    cert: &RingCert,
    facts: &[(Condition<usize>, bool, String)],
) -> Result<String, ReplayError> {
    let env = render_ring_env(&cert.atoms);
    let rl = render_ring_expr(lhs, &cert.atoms)?;
    let rr = render_ring_expr(rhs, &cert.atoms)?;
    if cert.factors.is_empty() {
        Ok(format!(
            "(HaleIR.Algebra.eq_of_norm {env} {rl} {rr} (by decide +kernel))"
        ))
    } else {
        let (pairs, hhyps) = render_ring_ideal(cert, facts)?;
        Ok(format!(
            "(HaleIR.Algebra.eq_of_ideal {env} {rl} {rr} {pairs} {hhyps} (by decide +kernel))"
        ))
    }
}

fn render_lin_steps(steps: &[LinStep]) -> String {
    let items: Vec<String> = steps
        .iter()
        .map(|s| match s {
            LinStep::Hyp(i) => format!("HaleIR.Algebra.LinStep.hyp {i}"),
            LinStep::Combine {
                left,
                scale_left,
                right,
                scale_right,
            } => format!(
                "HaleIR.Algebra.LinStep.combine {left} {scale_left} {right} {scale_right}"
            ),
            LinStep::Divide { step, divisor } => {
                format!("HaleIR.Algebra.LinStep.divide {step} {divisor}")
            }
            LinStep::Weaken { step, slack } => {
                format!("HaleIR.Algebra.LinStep.weaken {step} {slack}")
            }
        })
        .collect();
    format!("[{}]", items.join(", "))
}

fn render_lin_refute(
    zenv_var: &str,
    base_ineqs: &[String],
    hb_prefix: &str,
    cert: &LinRefuteCert,
    target_terms: &[(usize, i128)],
    target_const: i128,
) -> Result<String, ReplayError> {
    LinIneq::from_terms(target_terms, target_const)
        .ok_or_else(|| ReplayError::Message("overflow rendering target LinIneq".into()))?;
    let hyps_list: Vec<&str> = cert
        .used_facts
        .iter()
        .map(|&idx| base_ineqs[idx].as_str())
        .collect();
    let hyps_proof = cert
        .used_facts
        .iter()
        .rev()
        .fold("True.intro".to_string(), |acc, &idx| {
            format!("⟨{hb_prefix}_{idx}, {acc}⟩")
        });
    let pairs_expr: Vec<String> = target_terms
        .iter()
        .map(|(i, c)| format!("({i}, ({c} : Int))"))
        .collect();
    let target_of_list = format!(
        "(HaleIR.Algebra.LinIneq.ofList [{}] ({target_const} : Int))",
        pairs_expr.join(", ")
    );
    Ok(format!(
        "(HaleIR.Algebra.checkLinRefute_sound {zenv_var} [{}] {} {} ({} : Int) {target_of_list} {hyps_proof} (by decide +kernel))",
        hyps_list.join(", "),
        render_lin_steps(&cert.steps),
        cert.contradiction_step,
        cert.contradiction_const
    ))
}

struct Emitter {
    counter: usize,
}

impl Emitter {
    fn fresh(&mut self, prefix: &str) -> String {
        let id = self.counter;
        self.counter += 1;
        format!("{prefix}_{id}")
    }

    fn push_fact_with_lean(
        &mut self,
        facts: &mut Vec<(Condition<usize>, bool, String)>,
        cond: &Condition<usize>,
        yes: bool,
        proof_expr: String,
    ) {
        facts.push((cond.clone(), yes, proof_expr.clone()));
        match cond {
            Condition::And(a, b) if yes => {
                self.push_fact_with_lean(facts, a, true, format!("({proof_expr}).1"));
                self.push_fact_with_lean(facts, b, true, format!("({proof_expr}).2"));
            }
            Condition::Or(a, b) if !yes => {
                let ha = self.fresh("ha");
                let hb = self.fresh("hb");
                self.push_fact_with_lean(
                    facts,
                    a,
                    false,
                    format!("(fun {ha} => ({proof_expr}) (Or.inl {ha}))"),
                );
                self.push_fact_with_lean(
                    facts,
                    b,
                    false,
                    format!("(fun {hb} => ({proof_expr}) (Or.inr {hb}))"),
                );
            }
            Condition::Not(a) => {
                if yes {
                    self.push_fact_with_lean(facts, a, false, proof_expr);
                } else {
                    self.push_fact_with_lean(
                        facts,
                        a,
                        true,
                        format!("(Classical.not_not.mp ({proof_expr}))"),
                    );
                }
            }
            _ => {}
        }
    }

    fn emit_signed_block(
        &mut self,
        expected: Option<(Compare, bool)>,
        sp: &SignedProof,
        proof_domains: &[hale_model::proof::algebra::InputDomain],
        facts: &[(Condition<usize>, bool, String)],
    ) -> Result<String, ReplayError> {
        let tag = self.fresh("s");
        let zenv = format!("{tag}_zenv");
        let hb_pre = format!("{tag}_hb");
        let hf_pre = format!("{tag}_hf");
        let mut out = String::from("(by\n");

        let mut node_terms = Vec::with_capacity(sp.nodes.len());
        for i in 0..sp.nodes.len() {
            node_terms.push(node_term(&sp.nodes, i)?);
        }

        let mut z_vars = Vec::with_capacity(sp.nodes.len());
        for (i, node) in sp.nodes.iter().enumerate() {
            let zv = format!("{tag}_z_{i}");
            let z_rhs = match node {
                SignedNode::Input(arg) => format!("x{arg}.toInt"),
                SignedNode::Literal(k) => format!("({k} : Int)"),
                SignedNode::Neg { operand, .. } => format!("(- {tag}_z_{operand})"),
                SignedNode::Add { left, right, .. } => {
                    format!("({tag}_z_{left} + {tag}_z_{right})")
                }
                SignedNode::Sub { left, right, .. } => {
                    format!("({tag}_z_{left} - {tag}_z_{right})")
                }
                SignedNode::Scale {
                    factor, operand, ..
                } => format!("(({factor} : Int) * {tag}_z_{operand})"),
                SignedNode::Square { left, .. } => format!("({tag}_z_{left} * {tag}_z_{left})"),
                SignedNode::MulBounded { left, right, .. } => {
                    format!("({tag}_z_{left} * {tag}_z_{right})")
                }
                SignedNode::Rewrite { simplified, .. } => {
                    format!("((1 : Int) * {tag}_z_{simplified})")
                }
            };
            writeln!(out, "  let {zv} : Int := {z_rhs}").unwrap();
            z_vars.push(zv);
        }
        writeln!(out, "  let {zenv} : List Int := [{}]", z_vars.join(", ")).unwrap();

        let mut base_ineqs: Vec<String> = Vec::with_capacity(sp.base_facts.len());
        let mut bf_cursor = 0usize;

        for stage in 0..=sp.nodes.len() {
            while bf_cursor < sp.base_facts.len() && sp.base_facts[bf_cursor].0 == stage {
                let bf_idx = bf_cursor;
                let (_, fact) = &sp.base_facts[bf_idx];
                let (ineq_expr, proof_term) = match fact {
                    BaseFact::CarrierLower { node } => {
                        let SignedNode::Input(arg) = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Input".into()));
                        };
                        (
                            format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1)] 9223372036854775808)"),
                            format!("HaleIR.Algebra.inputLowerLin {zenv} {node} x{arg} rfl"),
                        )
                    }
                    BaseFact::CarrierUpper { node } => {
                        let SignedNode::Input(arg) = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Input".into()));
                        };
                        (
                            format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1)] 9223372036854775807)"),
                            format!("HaleIR.Algebra.inputUpperLin {zenv} {node} x{arg} rfl"),
                        )
                    }
                    BaseFact::TypeRangeLower { node } => {
                        let SignedNode::Input(arg) = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Input".into()));
                        };
                        let (lo, _) = proof_domains[arg].range.unwrap();
                        (
                            format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1)] (-({lo} : Int)))"),
                            format!(
                                "HaleIR.Algebra.rangeLowerLin {zenv} {node} ({lo} : Int) hrange_lo_{arg}"
                            ),
                        )
                    }
                    BaseFact::TypeRangeUpper { node } => {
                        let SignedNode::Input(arg) = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Input".into()));
                        };
                        let (_, hi) = proof_domains[arg].range.unwrap();
                        let hi_inc = hi - 1;
                        (
                            format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1)] ({hi_inc} : Int))"),
                            format!(
                                "HaleIR.Algebra.rangeUpperLin {zenv} {node} ({hi_inc} : Int) hrange_hi_{arg}"
                            ),
                        )
                    }
                    BaseFact::LiteralExact { node, upper } => {
                        let SignedNode::Literal(k) = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Literal".into()));
                        };
                        if *upper {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1)] ({k} : Int))"),
                                format!("HaleIR.Algebra.exactHiLin {zenv} {node} ({k} : Int) rfl"),
                            )
                        } else {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1)] (-({k} : Int)))"),
                                format!("HaleIR.Algebra.exactLoLin {zenv} {node} ({k} : Int) rfl"),
                            )
                        }
                    }
                    BaseFact::DefAdd { node, upper } => {
                        let SignedNode::Add { left, right, .. } = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Add".into()));
                        };
                        if *upper {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1), ({left}, 1), ({right}, 1)] 0)"),
                                format!("HaleIR.Algebra.defAddHiLin {zenv} {node} {left} {right} rfl"),
                            )
                        } else {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1), ({left}, -1), ({right}, -1)] 0)"),
                                format!("HaleIR.Algebra.defAddLoLin {zenv} {node} {left} {right} rfl"),
                            )
                        }
                    }
                    BaseFact::DefSub { node, upper } => {
                        let SignedNode::Sub { left, right, .. } = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Sub".into()));
                        };
                        if *upper {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1), ({left}, 1), ({right}, -1)] 0)"),
                                format!("HaleIR.Algebra.defSubHiLin {zenv} {node} {left} {right} rfl"),
                            )
                        } else {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1), ({left}, -1), ({right}, 1)] 0)"),
                                format!("HaleIR.Algebra.defSubLoLin {zenv} {node} {left} {right} rfl"),
                            )
                        }
                    }
                    BaseFact::DefNeg { node, upper } => {
                        let SignedNode::Neg { operand, .. } = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Neg".into()));
                        };
                        if *upper {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1), ({operand}, -1)] 0)"),
                                format!("HaleIR.Algebra.defNegHiLin {zenv} {node} {operand} rfl"),
                            )
                        } else {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1), ({operand}, 1)] 0)"),
                                format!("HaleIR.Algebra.defNegLoLin {zenv} {node} {operand} rfl"),
                            )
                        }
                    }
                    BaseFact::DefScale { node, upper } => {
                        let (kz, op) = match sp.nodes[*node] {
                            SignedNode::Scale {
                                factor, operand, ..
                            } => (i128::from(factor), operand),
                            SignedNode::Rewrite { simplified, .. } => (1_i128, simplified),
                            _ => return Err(ReplayError::Message("expected Scale/Rewrite".into())),
                        };
                        if *upper {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1), ({op}, ({kz} : Int))] 0)"),
                                format!(
                                    "HaleIR.Algebra.defScaleHiLin {zenv} {node} {op} ({kz} : Int) rfl"
                                ),
                            )
                        } else {
                            (
                                format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1), ({op}, -({kz} : Int))] 0)"),
                                format!(
                                    "HaleIR.Algebra.defScaleLoLin {zenv} {node} {op} ({kz} : Int) rfl"
                                ),
                            )
                        }
                    }
                    BaseFact::SquareLower { node } => (
                        format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1)] (-(0 : Int)))"),
                        format!(
                            "HaleIR.Algebra.boundLowerLin {zenv} {node} (0 : Int) {tag}_hsq_{node}.2.1"
                        ),
                    ),
                    BaseFact::SquareUpper { node } => {
                        let SignedNode::Square { bound, .. } = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected Square".into()));
                        };
                        let m2 = i128::from(bound) * i128::from(bound);
                        (
                            format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1)] ({m2} : Int))"),
                            format!(
                                "HaleIR.Algebra.boundUpperLin {zenv} {node} ({m2} : Int) {tag}_hsq_{node}.2.2"
                            ),
                        )
                    }
                    BaseFact::MulLower { node } => {
                        let SignedNode::MulBounded { pmin, .. } = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected MulBounded".into()));
                        };
                        (
                            format!("(HaleIR.Algebra.LinIneq.ofList [({node}, 1)] (-({pmin} : Int)))"),
                            format!(
                                "HaleIR.Algebra.boundLowerLin {zenv} {node} ({pmin} : Int) {tag}_hmul_{node}.2.1"
                            ),
                        )
                    }
                    BaseFact::MulUpper { node } => {
                        let SignedNode::MulBounded { pmax, .. } = sp.nodes[*node] else {
                            return Err(ReplayError::Message("expected MulBounded".into()));
                        };
                        (
                            format!("(HaleIR.Algebra.LinIneq.ofList [({node}, -1)] ({pmax} : Int))"),
                            format!(
                                "HaleIR.Algebra.boundUpperLin {zenv} {node} ({pmax} : Int) {tag}_hmul_{node}.2.2"
                            ),
                        )
                    }
                    BaseFact::Assumption {
                        hypothesis,
                        left_node,
                        right_node,
                        eq_upper,
                    } => {
                        let (cond, pos, h_expr) = &facts[*hypothesis];
                        let Condition::Compare(cop, _, _) = cond else {
                            return Err(ReplayError::Message("expected Compare".into()));
                        };
                        let (l, r) = (*left_node, *right_node);
                        let (lemma, ineq_expr) = match (*cop, *pos, *eq_upper) {
                            (Compare::Le, true, _) => (
                                "assumeLeLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({r}, 1), ({l}, -1)] 0)"),
                            ),
                            (Compare::Lt, true, _) => (
                                "assumeLtLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({r}, 1), ({l}, -1)] (-1))"),
                            ),
                            (Compare::Ge, true, _) => (
                                "assumeGeLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({l}, 1), ({r}, -1)] 0)"),
                            ),
                            (Compare::Gt, true, _) => (
                                "assumeGtLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({l}, 1), ({r}, -1)] (-1))"),
                            ),
                            (Compare::Eq, true, false) => (
                                "assumeEqLoLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({r}, 1), ({l}, -1)] 0)"),
                            ),
                            (Compare::Eq, true, true) => (
                                "assumeEqHiLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({l}, 1), ({r}, -1)] 0)"),
                            ),
                            (Compare::Le, false, _) => (
                                "assumeNotLeLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({l}, 1), ({r}, -1)] (-1))"),
                            ),
                            (Compare::Lt, false, _) => (
                                "assumeNotLtLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({l}, 1), ({r}, -1)] 0)"),
                            ),
                            (Compare::Ge, false, _) => (
                                "assumeNotGeLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({r}, 1), ({l}, -1)] (-1))"),
                            ),
                            (Compare::Gt, false, _) => (
                                "assumeNotGtLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({r}, 1), ({l}, -1)] 0)"),
                            ),
                            (Compare::Ne, false, false) => (
                                "assumeNotNeLoLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({r}, 1), ({l}, -1)] 0)"),
                            ),
                            (Compare::Ne, false, true) => (
                                "assumeNotNeHiLin",
                                format!("(HaleIR.Algebra.LinIneq.ofList [({l}, 1), ({r}, -1)] 0)"),
                            ),
                            _ => {
                                return Err(ReplayError::Message("invalid assumption op".into()));
                            }
                        };
                        (
                            ineq_expr,
                            format!(
                                "HaleIR.Algebra.{lemma} {zenv} {l} {r} {hf_pre}_{l} {hf_pre}_{r} ({h_expr})"
                            ),
                        )
                    }
                    BaseFact::IntegralCancel {
                        factor_node,
                        left_node,
                        right_node,
                        mul_left_node,
                        mul_right_node,
                        kind,
                    } => {
                        let (fc, a, b, mla, mrb) = (
                            *factor_node,
                            *left_node,
                            *right_node,
                            *mul_left_node,
                            *mul_right_node,
                        );
                        let mul_eq_proof = |mul_idx: usize, arg_idx: usize| -> String {
                            match &sp.nodes[mul_idx] {
                                SignedNode::Scale { .. } => "rfl".into(),
                                SignedNode::Square { left, .. }
                                | SignedNode::MulBounded { left, .. } => {
                                    if *left == fc {
                                        "rfl".into()
                                    } else {
                                        format!("(Int.mul_comm ({zenv}.getD {arg_idx} 0) ({zenv}.getD {fc} 0))")
                                    }
                                }
                                _ => "rfl".into(),
                            }
                        };
                        let hmla = mul_eq_proof(mla, a);
                        let hmrb = mul_eq_proof(mrb, b);
                        match kind {
                            CancelKind::Positive {
                                strict,
                                factor_pos,
                                prod_cmp,
                            } => {
                                let hc = render_lin_refute(
                                    &zenv,
                                    &base_ineqs,
                                    &hb_pre,
                                    factor_pos,
                                    &[(fc, 1)],
                                    -1,
                                )?;
                                let k = if *strict { -1 } else { 0 };
                                let hp = render_lin_refute(
                                    &zenv,
                                    &base_ineqs,
                                    &hb_pre,
                                    prod_cmp,
                                    &[(mrb, 1), (mla, -1)],
                                    k,
                                )?;
                                let (lemma, k_str) = if *strict {
                                    ("cancelPosLtLin", "(-1)")
                                } else {
                                    ("cancelPosLeLin", "0")
                                };
                                (
                                    format!("(HaleIR.Algebra.LinIneq.ofList [({b}, 1), ({a}, -1)] {k_str})"),
                                    format!(
                                        "HaleIR.Algebra.{lemma} {zenv} {fc} {a} {b} {mla} {mrb} {hmla} {hmrb} {hc} {hp}"
                                    ),
                                )
                            }
                            CancelKind::Negative {
                                strict,
                                factor_neg,
                                prod_cmp,
                            } => {
                                let hc = render_lin_refute(
                                    &zenv,
                                    &base_ineqs,
                                    &hb_pre,
                                    factor_neg,
                                    &[(fc, -1)],
                                    -1,
                                )?;
                                let k = if *strict { -1 } else { 0 };
                                let hp = render_lin_refute(
                                    &zenv,
                                    &base_ineqs,
                                    &hb_pre,
                                    prod_cmp,
                                    &[(mrb, 1), (mla, -1)],
                                    k,
                                )?;
                                let (lemma, k_str) = if *strict {
                                    ("cancelNegLtLin", "(-1)")
                                } else {
                                    ("cancelNegLeLin", "0")
                                };
                                (
                                    format!("(HaleIR.Algebra.LinIneq.ofList [({a}, 1), ({b}, -1)] {k_str})"),
                                    format!(
                                        "HaleIR.Algebra.{lemma} {zenv} {fc} {a} {b} {mla} {mrb} {hmla} {hmrb} {hc} {hp}"
                                    ),
                                )
                            }
                            CancelKind::NonZeroEq {
                                upper,
                                nz_hypothesis,
                                factor_on_left_in_hyp,
                                prod_le,
                                prod_ge,
                            } => {
                                let (_, _, h_nz_raw) = &facts[*nz_hypothesis];
                                let h_nz = if *factor_on_left_in_hyp {
                                    format!("({h_nz_raw})")
                                } else {
                                    format!("(Ne.symm ({h_nz_raw}))")
                                };
                                let hle = render_lin_refute(
                                    &zenv,
                                    &base_ineqs,
                                    &hb_pre,
                                    prod_le,
                                    &[(mrb, 1), (mla, -1)],
                                    0,
                                )?;
                                let hge = render_lin_refute(
                                    &zenv,
                                    &base_ineqs,
                                    &hb_pre,
                                    prod_ge,
                                    &[(mla, 1), (mrb, -1)],
                                    0,
                                )?;
                                let (lemma, ineq_expr) = if *upper {
                                    (
                                        "cancelNzEqHiLin",
                                        format!("(HaleIR.Algebra.LinIneq.ofList [({a}, 1), ({b}, -1)] 0)"),
                                    )
                                } else {
                                    (
                                        "cancelNzEqLoLin",
                                        format!("(HaleIR.Algebra.LinIneq.ofList [({b}, 1), ({a}, -1)] 0)"),
                                    )
                                };
                                (
                                    ineq_expr,
                                    format!(
                                        "HaleIR.Algebra.{lemma} {zenv} {fc} {a} {b} {mla} {mrb} {hf_pre}_{fc} {h_nz} {hmla} {hmrb} {hle} {hge}"
                                    ),
                                )
                            }
                        }
                    }
                };
                writeln!(out, "  have {hb_pre}_{bf_idx} := {proof_term}").unwrap();
                base_ineqs.push(ineq_expr);
                bf_cursor += 1;
            }

            if stage < sp.nodes.len() {
                match &sp.nodes[stage] {
                    SignedNode::Input(arg) => {
                        writeln!(
                            out,
                            "  have {hf_pre}_{stage} : HaleIR.Algebra.SignedFits x{arg} ({zenv}.getD {stage} 0) := HaleIR.Algebra.SignedFits.input x{arg}"
                        )
                        .unwrap();
                    }
                    SignedNode::Literal(k) => {
                        writeln!(
                            out,
                            "  have {hf_pre}_{stage} : HaleIR.Algebra.SignedFits ({k} : BitVec 64) ({zenv}.getD {stage} 0) := HaleIR.Algebra.SignedFits.lit ({k} : BitVec 64) ({k} : Int) (by decide +kernel)"
                        )
                        .unwrap();
                    }
                    SignedNode::Neg {
                        operand,
                        no_overflow,
                    } => {
                        let hhi = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            no_overflow,
                            &[(*operand, 1)],
                            9_223_372_036_854_775_807,
                        )?;
                        writeln!(
                            out,
                            "  have {hf_pre}_{stage} := HaleIR.Algebra.negFitsLin {zenv} {operand} {hf_pre}_{operand} {hhi}"
                        )
                        .unwrap();
                    }
                    SignedNode::Add {
                        left,
                        right,
                        lo,
                        hi,
                    } => {
                        let hlo = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            lo,
                            &[(*left, 1), (*right, 1)],
                            9_223_372_036_854_775_808,
                        )?;
                        let hhi = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            hi,
                            &[(*left, -1), (*right, -1)],
                            9_223_372_036_854_775_807,
                        )?;
                        writeln!(
                            out,
                            "  have {hf_pre}_{stage} := HaleIR.Algebra.addFitsLin {zenv} {left} {right} {hf_pre}_{left} {hf_pre}_{right} {hlo} {hhi}"
                        )
                        .unwrap();
                    }
                    SignedNode::Sub {
                        left,
                        right,
                        lo,
                        hi,
                    } => {
                        let hlo = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            lo,
                            &[(*left, 1), (*right, -1)],
                            9_223_372_036_854_775_808,
                        )?;
                        let hhi = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            hi,
                            &[(*left, -1), (*right, 1)],
                            9_223_372_036_854_775_807,
                        )?;
                        writeln!(
                            out,
                            "  have {hf_pre}_{stage} := HaleIR.Algebra.subFitsLin {zenv} {left} {right} {hf_pre}_{left} {hf_pre}_{right} {hlo} {hhi}"
                        )
                        .unwrap();
                    }
                    SignedNode::Scale {
                        factor,
                        scale_on_left,
                        operand,
                        lo,
                        hi,
                    } => {
                        let kz = i128::from(*factor);
                        let hlo = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            lo,
                            &[(*operand, kz)],
                            9_223_372_036_854_775_808,
                        )?;
                        let hhi = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            hi,
                            &[(*operand, -kz)],
                            9_223_372_036_854_775_807,
                        )?;
                        if *scale_on_left {
                            writeln!(
                                out,
                                "  have {hf_pre}_{stage} := HaleIR.Algebra.scaleLeftFitsLin {zenv} {operand} (kw := ({factor} : BitVec 64)) ({factor} : Int) (by decide +kernel) {hf_pre}_{operand} {hlo} {hhi}"
                            )
                            .unwrap();
                        } else {
                            writeln!(
                                out,
                                "  have {hf_pre}_{stage} := HaleIR.Algebra.scaleRightFitsLin {zenv} {operand} (kw := ({factor} : BitVec 64)) ({factor} : Int) {hf_pre}_{operand} (by decide +kernel) {hlo} {hhi}"
                            )
                            .unwrap();
                        }
                    }
                    SignedNode::Square {
                        left,
                        right,
                        bound,
                        lo,
                        hi,
                    } => {
                        let m = i128::from(*bound);
                        let hlo =
                            render_lin_refute(&zenv, &base_ineqs, &hb_pre, lo, &[(*left, 1)], m)?;
                        let hhi =
                            render_lin_refute(&zenv, &base_ineqs, &hb_pre, hi, &[(*left, -1)], m)?;
                        writeln!(
                            out,
                            "  have {tag}_hsq_{stage} := HaleIR.Algebra.squareFitsLin {zenv} {left} ({bound} : Int) {hf_pre}_{left} {hf_pre}_{right} (by decide +kernel) {hlo} {hhi}"
                        )
                        .unwrap();
                        writeln!(out, "  have {hf_pre}_{stage} := {tag}_hsq_{stage}.1").unwrap();
                    }
                    SignedNode::MulBounded {
                        left,
                        right,
                        lx,
                        ux,
                        ly,
                        uy,
                        pmin,
                        pmax,
                        left_lo,
                        left_hi,
                        right_lo,
                        right_hi,
                    } => {
                        let hlx = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            left_lo,
                            &[(*left, 1)],
                            -i128::from(*lx),
                        )?;
                        let hux = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            left_hi,
                            &[(*left, -1)],
                            i128::from(*ux),
                        )?;
                        let hly = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            right_lo,
                            &[(*right, 1)],
                            -i128::from(*ly),
                        )?;
                        let huy = render_lin_refute(
                            &zenv,
                            &base_ineqs,
                            &hb_pre,
                            right_hi,
                            &[(*right, -1)],
                            i128::from(*uy),
                        )?;
                        writeln!(
                            out,
                            "  have {tag}_hmul_{stage} := HaleIR.Algebra.mulBoundedFitsLin {zenv} {left} {right} ({lx} : Int) ({ux} : Int) ({ly} : Int) ({uy} : Int) ({pmin} : Int) ({pmax} : Int) {hf_pre}_{left} {hf_pre}_{right} {hlx} {hux} {hly} {huy} (by decide +kernel)"
                        )
                        .unwrap();
                        writeln!(out, "  have {hf_pre}_{stage} := {tag}_hmul_{stage}.1").unwrap();
                    }
                    SignedNode::Rewrite {
                        original,
                        simplified,
                        ring_eq,
                    } => {
                        let heq =
                            emit_ring_eq_term(original, &node_terms[*simplified], ring_eq, facts)?;
                        let orig_w = render_word(original);
                        writeln!(
                            out,
                            "  have {hf_pre}_{stage} : HaleIR.Algebra.SignedFits {orig_w} ({zenv}.getD {stage} 0) := by\n    change HaleIR.Algebra.SignedFits {orig_w} ((1 : Int) * {tag}_z_{simplified})\n    rw [Int.one_mul]\n    exact HaleIR.Algebra.SignedFits.rewrite {heq} {hf_pre}_{simplified}"
                        )
                        .unwrap();
                    }
                }
            }
        }

        let finish_expr = match &sp.conclusion {
            SignedConclusion::Defined { .. } => {
                return Err(ReplayError::Message(
                    "SignedConclusion::Defined is only valid inside WellDefined".into(),
                ));
            }
            SignedConclusion::Contradiction(cert) => {
                let hyps_list: Vec<&str> = cert
                    .used_facts
                    .iter()
                    .map(|&idx| base_ineqs[idx].as_str())
                    .collect();
                let hyps_proof = cert
                    .used_facts
                    .iter()
                    .rev()
                    .fold("True.intro".to_string(), |acc, &idx| {
                        format!("⟨{hb_pre}_{idx}, {acc}⟩")
                    });
                format!(
                    "HaleIR.Algebra.contradiction _ (HaleIR.Algebra.checkLinAt_sound {zenv} [{}] {} {} {{ coeffs := [], const := ({} : Int) }} {hyps_proof} (by decide +kernel)) (by decide +kernel)",
                    hyps_list.join(", "),
                    render_lin_steps(&cert.steps),
                    cert.contradiction_step,
                    cert.contradiction_const
                )
            }
            SignedConclusion::Order {
                op,
                left_node,
                right_node,
                cert,
            } => {
                let (l, r) = (*left_node, *right_node);
                let (lemma, terms, k) = match op {
                    Compare::Le => ("finishLeLin", [(r, 1), (l, -1)], 0),
                    Compare::Lt => ("finishLtLin", [(r, 1), (l, -1)], -1),
                    Compare::Ge => ("finishGeLin", [(l, 1), (r, -1)], 0),
                    Compare::Gt => ("finishGtLin", [(l, 1), (r, -1)], -1),
                    _ => return Err(ReplayError::Message("invalid Order op".into())),
                };
                let hc = render_lin_refute(&zenv, &base_ineqs, &hb_pre, cert, &terms, k)?;
                let raw = format!(
                    "HaleIR.Algebra.{lemma} {zenv} {l} {r} {hf_pre}_{l} {hf_pre}_{r} {hc}"
                );
                match expected {
                    Some((orig_op, false)) => wrap_negative_compare(orig_op, &raw),
                    _ => raw,
                }
            }
            SignedConclusion::Equal {
                left_node,
                right_node,
                le_cert,
                ge_cert,
            } => {
                let (l, r) = (*left_node, *right_node);
                let hle =
                    render_lin_refute(&zenv, &base_ineqs, &hb_pre, le_cert, &[(r, 1), (l, -1)], 0)?;
                let hge =
                    render_lin_refute(&zenv, &base_ineqs, &hb_pre, ge_cert, &[(l, 1), (r, -1)], 0)?;
                let raw = format!(
                    "HaleIR.Algebra.finishEqLin {zenv} {l} {r} {hf_pre}_{l} {hf_pre}_{r} {hle} {hge}"
                );
                match expected {
                    Some((orig_op, false)) => wrap_negative_compare(orig_op, &raw),
                    _ => raw,
                }
            }
            SignedConclusion::NotEqual {
                left_node,
                right_node,
                greater,
                cert,
            } => {
                let (l, r) = (*left_node, *right_node);
                let (lemma, terms) = if *greater {
                    ("finishNeGtLin", [(l, 1), (r, -1)])
                } else {
                    ("finishNeLtLin", [(r, 1), (l, -1)])
                };
                let hc = render_lin_refute(&zenv, &base_ineqs, &hb_pre, cert, &terms, -1)?;
                let raw = format!(
                    "HaleIR.Algebra.{lemma} {zenv} {l} {r} {hf_pre}_{l} {hf_pre}_{r} {hc}"
                );
                match expected {
                    Some((orig_op, false)) => wrap_negative_compare(orig_op, &raw),
                    _ => raw,
                }
            }
        };

        writeln!(out, "  exact {finish_expr})").unwrap();
        Ok(out)
    }

    fn emit_derivation(
        &mut self,
        d: &Derivation,
        goal: &Condition<usize>,
        positive: bool,
        domains: &[hale_model::proof::algebra::InputDomain],
        facts: &mut Vec<(Condition<usize>, bool, String)>,
    ) -> Result<String, ReplayError> {
        match d {
            Derivation::BoolLiteral => match (goal, positive) {
                (Condition::Bool(true), true) => Ok("True.intro".into()),
                (Condition::Bool(false), false) => Ok("False.elim".into()),
                _ => Err(ReplayError::Message("invalid BoolLiteral".into())),
            },
            Derivation::ExactAssumption(idx) => Ok(facts[*idx].2.clone()),
            Derivation::Not(inner) => {
                let Condition::Not(p) = goal else {
                    return Err(ReplayError::Message("expected Not".into()));
                };
                if positive {
                    // Goal is `¬ P`, which equals `(P, false)`!
                    self.emit_derivation(inner, p, false, domains, facts)
                } else {
                    // Goal is `¬ (¬ P)`; `inner` proves `(P, true)` i.e. `P`!
                    let hp = self.emit_derivation(inner, p, true, domains, facts)?;
                    let hnn = self.fresh("hnn");
                    Ok(format!("(fun {hnn} => {hnn} ({hp}))"))
                }
            }
            Derivation::Both(l, r) => match (goal, positive) {
                (Condition::And(a, b), true) => {
                    let pl = self.emit_derivation(l, a, true, domains, facts)?;
                    let pr = self.emit_derivation(r, b, true, domains, facts)?;
                    Ok(format!("(And.intro {pl} {pr})"))
                }
                (Condition::Or(a, b), false) => {
                    let pl = self.emit_derivation(l, a, false, domains, facts)?;
                    let pr = self.emit_derivation(r, b, false, domains, facts)?;
                    let hor = self.fresh("hor");
                    Ok(format!(
                        "(fun {hor} => Or.elim {hor} ({pl} : ¬ {}) ({pr} : ¬ {}))",
                        render_cond(a),
                        render_cond(b)
                    ))
                }
                (Condition::Implies(a, b), false) => {
                    let pl = self.emit_derivation(l, a, true, domains, facts)?;
                    let pr = self.emit_derivation(r, b, false, domains, facts)?;
                    let himp = self.fresh("himp");
                    Ok(format!(
                        "(fun {himp} => ({pr} : ¬ {}) ({himp} ({pl} : {})))",
                        render_cond(b),
                        render_cond(a)
                    ))
                }
                _ => Err(ReplayError::Message("invalid Both".into())),
            },
            Derivation::Either { left, proof, .. } => match (goal, positive) {
                (Condition::Or(a, b), true) => {
                    if *left {
                        let p = self.emit_derivation(proof, a, true, domains, facts)?;
                        Ok(format!("(Or.inl {p})"))
                    } else {
                        let p = self.emit_derivation(proof, b, true, domains, facts)?;
                        Ok(format!("(Or.inr {p})"))
                    }
                }
                (Condition::And(a, b), false) => {
                    let hand = self.fresh("hand");
                    if *left {
                        let p = self.emit_derivation(proof, a, false, domains, facts)?;
                        Ok(format!("(fun {hand} => ({p} : ¬ {}) {hand}.1)", render_cond(a)))
                    } else {
                        let p = self.emit_derivation(proof, b, false, domains, facts)?;
                        Ok(format!("(fun {hand} => ({p} : ¬ {}) {hand}.2)", render_cond(b)))
                    }
                }
                _ => Err(ReplayError::Message("invalid Either".into())),
            },
            Derivation::VacuousImplies(refute_a) => {
                let Condition::Implies(a, _) = goal else {
                    return Err(ReplayError::Message("expected Implies".into()));
                };
                let na = self.emit_derivation(refute_a, a, false, domains, facts)?;
                let ha = self.fresh("ha");
                Ok(format!(
                    "(fun {ha} => False.elim (({na} : ¬ {}) {ha}))",
                    render_cond(a)
                ))
            }
            Derivation::Implies { body, .. } => {
                let Condition::Implies(a, b) = goal else {
                    return Err(ReplayError::Message("expected Implies".into()));
                };
                let ha = self.fresh("h");
                let saved = facts.len();
                self.push_fact_with_lean(facts, a, true, ha.clone());
                let pb = self.emit_derivation(body, b, true, domains, facts)?;
                facts.truncate(saved);
                Ok(format!("(fun {ha} => {pb})"))
            }
            Derivation::ClassicalSplit {
                hypothesis,
                when_true,
                when_false,
                ..
            } => {
                let hg = self.fresh("hcs");
                let g_str = render_cond(hypothesis);
                let saved = facts.len();
                self.push_fact_with_lean(facts, hypothesis, true, hg.clone());
                let pt = self.emit_derivation(when_true, goal, positive, domains, facts)?;
                facts.truncate(saved);

                self.push_fact_with_lean(facts, hypothesis, false, hg.clone());
                let pf = self.emit_derivation(when_false, goal, positive, domains, facts)?;
                facts.truncate(saved);

                Ok(format!(
                    "(by\n  by_cases {hg} : {g_str}\n  · exact {pt}\n  · exact {pf})"
                ))
            }
            Derivation::CaseSplit {
                guard,
                when_true,
                when_false,
                ..
            } => {
                let hg = self.fresh("hg");
                let hrew = self.fresh("hrew");
                let g_str = render_cond(guard);
                let has_repeat = cond_has_repeat(goal);

                let sub_true = select_cond_branch(goal, guard, true);
                let saved = facts.len();
                self.push_fact_with_lean(facts, guard, true, hg.clone());
                let pt = self.emit_derivation(when_true, &sub_true, positive, domains, facts)?;
                facts.truncate(saved);

                let sub_false = select_cond_branch(goal, guard, false);
                self.push_fact_with_lean(facts, guard, false, hg.clone());
                let pf = self.emit_derivation(when_false, &sub_false, positive, domains, facts)?;
                facts.truncate(saved);

                let pt = branch_proof(&sub_true, positive, &pt);
                let pf = branch_proof(&sub_false, positive, &pf);
                let simp_true = if has_repeat {
                    format!(
                        "try simp only [show ((0 : BitVec 64).toInt = 0) from rfl] at {hrew}\n    try simp only [HaleControl.repeatAdd_eq]\n    try simp only [{hrew}]\n    try simp only [↓reduceIte]"
                    )
                } else {
                    format!("try simp only [{hrew}]\n    try simp only [↓reduceIte]")
                };
                let simp_false = if has_repeat {
                    format!(
                        "try simp only [show ((0 : BitVec 64).toInt = 0) from rfl] at {hrew}\n    try simp only [HaleControl.repeatAdd_eq]\n    try simp only [{hrew}]\n    try simp only [↓reduceIte]\n    try simp only [HaleIR.Algebra.add_zero_64]"
                    )
                } else {
                    format!("try simp only [{hrew}]\n    try simp only [↓reduceIte]")
                };

                Ok(format!(
                    "(by\n  by_cases {hg} : {g_str}\n  · have {hrew} : {g_str} = True := propext ⟨fun _ => True.intro, fun _ => {hg}⟩\n    {pt}\n    {simp_true}\n    all_goals exact selected\n  · have {hrew} : {g_str} = False := propext ⟨fun hp => {hg} hp, False.elim⟩\n    {pf}\n    {simp_false}\n    all_goals exact selected)"
                ))
            }
            Derivation::DeadBranch {
                guard,
                live_polarity,
                dead_proof,
                live_proof,
                ..
            } => {
                let hg = self.fresh("hg");
                let hrew = self.fresh("hrew");
                let g_str = render_cond(guard);
                let has_repeat = cond_has_repeat(goal);
                let p_guard =
                    self.emit_derivation(dead_proof, guard, *live_polarity, domains, facts)?;
                let sub_live = select_cond_branch(goal, guard, *live_polarity);
                let saved = facts.len();
                self.push_fact_with_lean(facts, guard, *live_polarity, hg.clone());
                let pl = self.emit_derivation(live_proof, &sub_live, positive, domains, facts)?;
                facts.truncate(saved);
                let pl = branch_proof(&sub_live, positive, &pl);
                if *live_polarity {
                    let simp_cmd = if has_repeat {
                        format!(
                            "try simp only [show ((0 : BitVec 64).toInt = 0) from rfl] at {hrew}\n  try simp only [HaleControl.repeatAdd_eq]\n  try simp only [{hrew}]\n  try simp only [↓reduceIte]"
                        )
                    } else {
                        format!("try simp only [{hrew}]\n  try simp only [↓reduceIte]")
                    };
                    Ok(format!(
                        "(by\n  have {hg} : {g_str} := {p_guard}\n  have {hrew} : {g_str} = True := propext ⟨fun _ => True.intro, fun _ => {hg}⟩\n  {pl}\n  {simp_cmd}\n  all_goals exact selected)"
                    ))
                } else {
                    let simp_cmd = if has_repeat {
                        format!(
                            "try simp only [show ((0 : BitVec 64).toInt = 0) from rfl] at {hrew}\n  try simp only [HaleControl.repeatAdd_eq]\n  try simp only [{hrew}]\n  try simp only [↓reduceIte]\n  try simp only [HaleIR.Algebra.add_zero_64]"
                        )
                    } else {
                        format!("try simp only [{hrew}]\n  try simp only [↓reduceIte]")
                    };
                    Ok(format!(
                        "(by\n  have {hg} : ¬ {g_str} := {p_guard}\n  have {hrew} : {g_str} = False := propext ⟨fun hp => {hg} hp, False.elim⟩\n  {pl}\n  {simp_cmd}\n  all_goals exact selected)"
                    ))
                }
            }
            Derivation::RingEq(cert) => {
                let Condition::Compare(op, a, b) = goal else {
                    return Err(ReplayError::Message("expected Compare".into()));
                };
                let eff = if positive { *op } else { op.negate() };
                let heq = emit_ring_eq_term(a, b, cert, facts)?;
                let raw = match eff {
                    Compare::Eq => heq,
                    Compare::Le | Compare::Ge => {
                        let he = self.fresh("he");
                        format!(
                            "(by have {he} : {} = {} := {heq}; rw [{he}]; exact Int.le_refl _)",
                            render_word(a),
                            render_word(b)
                        )
                    }
                    _ => return Err(ReplayError::Message("invalid RingEq op".into())),
                };
                if positive {
                    Ok(raw)
                } else {
                    Ok(wrap_negative_compare(*op, &raw))
                }
            }
            Derivation::RingNeConst { cert, constant } => {
                let Condition::Compare(op, a, b) = goal else {
                    return Err(ReplayError::Message("expected Compare".into()));
                };
                let env = render_ring_env(&cert.atoms);
                let rl = render_ring_expr(a, &cert.atoms)?;
                let rr = render_ring_expr(b, &cert.atoms)?;
                let (pairs, hhyps) = render_ring_ideal(cert, facts)?;
                let k = *constant as i64;
                let raw = format!(
                    "(HaleIR.Algebra.ne_of_ideal_const {env} {rl} {rr} ({k} : BitVec 64) {pairs} {hhyps} (by decide +kernel) (by decide +kernel))"
                );
                if positive {
                    Ok(raw)
                } else {
                    Ok(wrap_negative_compare(*op, &raw))
                }
            }
            Derivation::RingContradiction {
                hypothesis,
                cert,
                constant,
            } => {
                let (cond, pos, h_expr) = &facts[*hypothesis];
                let Condition::Compare(cop, u, v) = cond else {
                    return Err(ReplayError::Message("expected Compare".into()));
                };
                let hab = match (cop, pos) {
                    (Compare::Eq, true) => h_expr.clone(),
                    (Compare::Ne, false) => format!("(Classical.not_not.mp ({h_expr}))"),
                    _ => return Err(ReplayError::Message("expected Eq hyp".into())),
                };
                let env = render_ring_env(&cert.atoms);
                let ru = render_ring_expr(u, &cert.atoms)?;
                let rv = render_ring_expr(v, &cert.atoms)?;
                let (pairs, hhyps) = render_ring_ideal(cert, facts)?;
                let k = *constant as i64;
                Ok(format!(
                    "(False.elim (HaleIR.Algebra.false_of_ideal_const {env} {ru} {rv} ({k} : BitVec 64) {pairs} {hab} {hhyps} (by decide +kernel) (by decide +kernel)))"
                ))
            }
            Derivation::Signed(sp) => {
                let expected = match goal {
                    Condition::Compare(op, _, _) => Some((*op, positive)),
                    _ => None,
                };
                self.emit_signed_block(expected, sp, domains, facts)
            }
        }
    }
}

fn term_has_repeat(t: &Term) -> bool {
    match t {
        Term::Repeat(..) => true,
        Term::Arg(_) | Term::Lit(_) => false,
        Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => term_has_repeat(x),
        Term::Add(x, y)
        | Term::Sub(x, y)
        | Term::Mul(x, y)
        | Term::BitAnd(x, y)
        | Term::BitOr(x, y)
        | Term::BitXor(x, y) => {
            term_has_repeat(x) || term_has_repeat(y)
        }
        Term::If(p, x, y) => cond_has_repeat(p) || term_has_repeat(x) || term_has_repeat(y),
    }
}

fn cond_has_repeat(c: &Condition<usize>) -> bool {
    match c {
        Condition::Bool(_) => false,
        Condition::Compare(_, a, b) => term_has_repeat(a) || term_has_repeat(b),
        Condition::Not(p) => cond_has_repeat(p),
        Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
            cond_has_repeat(a) || cond_has_repeat(b)
        }
    }
}

/// Independently replay `proof` in Rust first, then emit `(statement, proof_term)`
/// for Lean 4 (`theorem <name> : <statement> := <proof_term>`).
pub fn emit_lean_statement_and_proof(proof: &Proof) -> Result<(String, String), ReplayError> {
    replay(proof)?;
    if proof
        .domains
        .iter()
        .chain(&proof.result_domain)
        .any(|d| !d.is_wrapping_i64())
    {
        return Err(ReplayError::Message(
            "BitVec 64 Lean word emission requires Carrier::INT domains".into(),
        ));
    }

    let n = proof.domains.len();
    let mut goal_str = render_cond(&proof.goal);
    let mut intro_names = Vec::new();

    if proof.domains.iter().any(|d| d.range.is_some()) {
        let mut guards = Vec::new();
        for (i, dom) in proof.domains.iter().enumerate() {
            if let Some((lo, hi)) = dom.range {
                let hi_inc = hi - 1;
                guards.push(format!("(({lo} : Int) ≤ x{i}.toInt)"));
                intro_names.push(format!("hrange_lo_{i}"));
                guards.push(format!("(x{i}.toInt ≤ ({hi_inc} : Int))"));
                intro_names.push(format!("hrange_hi_{i}"));
            }
        }
        for g in guards.into_iter().rev() {
            goal_str = format!("({g} → {goal_str})");
        }
    }

    let vars: Vec<String> = (0..n).map(|i| format!("x{i}")).collect();
    if !vars.is_empty() {
        goal_str = format!("(∀ {} : BitVec 64, {goal_str})", vars.join(" "));
    }

    let mut emitter = Emitter { counter: 0 };
    let mut facts = Vec::new();
    let mut body =
        emitter.emit_derivation(&proof.root, &proof.goal, true, &proof.domains, &mut facts)?;

    let mut all_binders = vars;
    all_binders.extend(intro_names);
    if !all_binders.is_empty() {
        body = format!("fun {} => {body}", all_binders.join(" "));
    }
    let _ = assume_push; // used by replay
    Ok((goal_str, body))
}
