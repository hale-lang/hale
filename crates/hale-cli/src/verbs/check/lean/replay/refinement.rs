//! Reify both original model terms. Normalization and sample inputs are
//! discovery tools only. The kernel reduces a typed interpreter independently.
use hale_model::{
    proof::{algebra::Proof, Compare, Condition, Term},
    FunctionId, GroupId,
};

pub(in crate::verbs::check::lean) fn word(t: &Term) -> String {
    match t {
        Term::Arg(i) => format!("(.arg ⟨{i}, by decide⟩)"),
        Term::Lit(k) => format!("(.lit ({k} : BitVec 64))"),
        Term::Neg(x) => format!("(.neg {})", word(x)),
        Term::BitNot(x) => format!("(.bxor {} (.lit (-1 : BitVec 64)))", word(x)),
        Term::Shl(x,k) => format!("(.shl {} ⟨{k}, by decide⟩)", word(x)),
        Term::Shr(x,k) => format!("(.shr {} ⟨{k}, by decide⟩)", word(x)),
        Term::BitAnd(x,y) => format!("(.band {} {})",word(x),word(y)),
        Term::BitOr(x,y) => format!("(.bor {} {})",word(x),word(y)),
        Term::BitXor(x,y) => format!("(.bxor {} {})",word(x),word(y)),
        Term::Add(a, b) => format!("(.add {} {})", word(a), word(b)),
        Term::Sub(a, b) => format!("(.sub {} {})", word(a), word(b)),
        Term::Mul(a, b) => format!("(.mul {} {})", word(a), word(b)),
        Term::If(p, x, y) => format!("(.choose {} {} {})", flag(p), word(x), word(y)),
        Term::Repeat(k, x, s) => format!("(.repeatAdd {} {} {})", word(k), word(x), word(s)),
    }
}

pub(in crate::verbs::check::lean) fn flag(p: &Condition<usize>) -> String {
    match p {
        Condition::Bool(b) => format!("(.flag {b})"),
        Condition::Compare(op, a, b) => {
            let (x, y) = (word(a), word(b));
            match op {
                Compare::Eq => format!("(.eq {x} {y})"),
                Compare::Ne => format!("(.negated (.eq {x} {y}))"),
                Compare::Lt => format!("(.lt {x} {y})"),
                Compare::Le => format!("(.le {x} {y})"),
                Compare::Gt => format!("(.lt {y} {x})"),
                Compare::Ge => format!("(.le {y} {x})"),
            }
        }
        Condition::Not(x) => format!("(.negated {})", flag(x)),
        Condition::And(a, b) => format!("(.both {} {})", flag(a), flag(b)),
        Condition::Or(a, b) => format!("(.either {} {})", flag(a), flag(b)),
        Condition::Implies(a, b) => format!("(.either (.negated {}) {})", flag(a), flag(b)),
    }
}

const EVAL_CONGR_PRELUDE: &str = "
theorem algebra_if_congr {α : Type} {b : Bool} {P : Prop} {x1 x2 y1 y2 : α}
    (hp : (b = true) ↔ P) [d2 : Decidable P] (hx : x1 = x2) (hy : y1 = y2) :
    (if b = true then x1 else y1) = @ite α P d2 x2 y2 := by
  cases b <;> cases d2 with
  | isFalse h => first | exact hy | exact False.elim (h (hp.mp rfl))
  | isTrue h => first | exact hx | exact False.elim (Bool.noConfusion (hp.mpr h))
theorem algebra_neg_congr {a1 a2 : BitVec 64} (ha : a1 = a2) : (-a1) = (-a2) :=
  congrArg (fun v : BitVec 64 => -v) ha
theorem algebra_add_congr {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (a1 + b1) = (a2 + b2) := by subst ha; subst hb; rfl
theorem algebra_sub_congr {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (a1 - b1) = (a2 - b2) := by subst ha; subst hb; rfl
theorem algebra_mul_congr {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (a1 * b1) = (a2 * b2) := by subst ha; subst hb; rfl
theorem algebra_band_congr {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (a1 &&& b1) = (a2 &&& b2) := by subst ha; subst hb; rfl
theorem algebra_bor_congr {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (a1 ||| b1) = (a2 ||| b2) := by subst ha; subst hb; rfl
theorem algebra_bxor_congr {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (a1 ^^^ b1) = (a2 ^^^ b2) := by subst ha; subst hb; rfl
theorem algebra_shl_congr {k : Nat} {a1 a2 : BitVec 64} (ha : a1 = a2) :
    (a1 <<< k) = (a2 <<< k) := by subst ha; rfl
theorem algebra_shr_congr {k : Nat} {a1 a2 : BitVec 64} (ha : a1 = a2) :
    (a1 >>> k) = (a2 >>> k) := by subst ha; rfl
theorem algebra_repeat_congr {k1 k2 x1 x2 s1 s2 : BitVec 64}
    (hk : k1 = k2) (hx : x1 = x2) (hs : s1 = s2) :
    HaleControl.repeatAdd k1 x1 s1 = HaleControl.repeatAdd k2 x2 s2 := by
  subst hk; subst hx; subst hs; rfl
theorem algebra_flag_true : (true = true) ↔ True := ⟨fun _ => True.intro, fun _ => rfl⟩
theorem algebra_flag_false : (false = true) ↔ False := ⟨fun h => Bool.noConfusion h, False.elim⟩
theorem algebra_flag_eq {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (decide (a1 = b1) = true) ↔ (a2 = b2) := by subst ha; subst hb; exact decide_eq_true_iff
theorem algebra_flag_lt {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (decide (a1.toInt < b1.toInt) = true) ↔ (a2.toInt < b2.toInt) := by
  subst ha; subst hb; exact decide_eq_true_iff
theorem algebra_flag_le {a1 a2 b1 b2 : BitVec 64} (ha : a1 = a2) (hb : b1 = b2) :
    (decide (a1.toInt ≤ b1.toInt) = true) ↔ (a2.toInt ≤ b2.toInt) := by
  subst ha; subst hb; exact decide_eq_true_iff
theorem algebra_flag_not {b : Bool} {P : Prop} (h : (b = true) ↔ P) : ((!b) = true) ↔ ¬ P := by
  cases b with
  | true => exact ⟨fun hc => Bool.noConfusion hc, fun hn => False.elim (hn (h.mp rfl))⟩
  | false => exact ⟨fun _ hp => Bool.noConfusion (h.mpr hp), fun _ => rfl⟩
theorem algebra_flag_and {a b : Bool} {P Q : Prop} (ha : (a = true) ↔ P) (hb : (b = true) ↔ Q) :
    ((a && b) = true) ↔ (P ∧ Q) := Iff.trans (iff_of_eq (Bool.and_eq_true a b)) (and_congr ha hb)
theorem algebra_flag_or {a b : Bool} {P Q : Prop} (ha : (a = true) ↔ P) (hb : (b = true) ↔ Q) :
    ((a || b) = true) ↔ (P ∨ Q) := Iff.trans (iff_of_eq (Bool.or_eq_true a b)) (or_congr ha hb)
theorem algebra_flag_imp {a b : Bool} {P Q : Prop} (ha : (a = true) ↔ P) (hb : (b = true) ↔ Q) :
    (((!a) || b) = true) ↔ (P → Q) := by
  cases a with
  | true =>
    have hP : P := ha.mp rfl
    exact ⟨fun h _ => hb.mp h, fun h => hb.mpr (h hP)⟩
  | false =>
    exact ⟨fun _ hp => False.elim (Bool.noConfusion (ha.mpr hp)), fun _ => rfl⟩
";

fn term_has_if(t: &Term) -> bool {
    match t {
        Term::Lit(_) | Term::Arg(_) => false,
        Term::Neg(x) | Term::BitNot(x) | Term::Shl(x, _) | Term::Shr(x, _) => term_has_if(x),
        Term::Add(a, b)
        | Term::Sub(a, b)
        | Term::Mul(a, b)
        | Term::BitAnd(a, b)
        | Term::BitOr(a, b)
        | Term::BitXor(a, b) => term_has_if(a) || term_has_if(b),
        Term::Repeat(k, x, s) => term_has_if(k) || term_has_if(x) || term_has_if(s),
        Term::If(..) => true,
    }
}

fn eval_word_eq(t: &Term) -> String {
    if !term_has_if(t) {
        return "rfl".to_string();
    }
    match t {
        Term::Lit(_) | Term::Arg(_) => "rfl".to_string(),
        Term::Neg(x) => format!("(algebra_neg_congr {})", eval_word_eq(x)),
        Term::BitNot(x) => format!("(algebra_bxor_congr {} rfl)", eval_word_eq(x)),
        Term::Shl(x, k) => format!("(algebra_shl_congr (k := {k}) {})", eval_word_eq(x)),
        Term::Shr(x, k) => format!("(algebra_shr_congr (k := {k}) {})", eval_word_eq(x)),
        Term::BitAnd(a, b) => {
            format!("(algebra_band_congr {} {})", eval_word_eq(a), eval_word_eq(b))
        }
        Term::BitOr(a, b) => {
            format!("(algebra_bor_congr {} {})", eval_word_eq(a), eval_word_eq(b))
        }
        Term::BitXor(a, b) => {
            format!("(algebra_bxor_congr {} {})", eval_word_eq(a), eval_word_eq(b))
        }
        Term::Add(a, b) => format!("(algebra_add_congr {} {})", eval_word_eq(a), eval_word_eq(b)),
        Term::Sub(a, b) => format!("(algebra_sub_congr {} {})", eval_word_eq(a), eval_word_eq(b)),
        Term::Mul(a, b) => format!("(algebra_mul_congr {} {})", eval_word_eq(a), eval_word_eq(b)),
        Term::Repeat(k, x, s) => format!(
            "(algebra_repeat_congr {} {} {})",
            eval_word_eq(k),
            eval_word_eq(x),
            eval_word_eq(s)
        ),
        Term::If(p, x, y) => format!(
            "(algebra_if_congr {} {} {})",
            eval_flag_iff(p),
            eval_word_eq(x),
            eval_word_eq(y)
        ),
    }
}

fn eval_flag_iff(p: &Condition<usize>) -> String {
    match p {
        Condition::Bool(true) => "algebra_flag_true".to_string(),
        Condition::Bool(false) => "algebra_flag_false".to_string(),
        Condition::Compare(op, a, b) => match op {
            Compare::Eq => format!("(algebra_flag_eq {} {})", eval_word_eq(a), eval_word_eq(b)),
            Compare::Ne => format!(
                "(algebra_flag_not (algebra_flag_eq {} {}))",
                eval_word_eq(a),
                eval_word_eq(b)
            ),
            Compare::Lt => format!("(algebra_flag_lt {} {})", eval_word_eq(a), eval_word_eq(b)),
            Compare::Le => format!("(algebra_flag_le {} {})", eval_word_eq(a), eval_word_eq(b)),
            Compare::Gt => format!("(algebra_flag_lt {} {})", eval_word_eq(b), eval_word_eq(a)),
            Compare::Ge => format!("(algebra_flag_le {} {})", eval_word_eq(b), eval_word_eq(a)),
        },
        Condition::Not(x) => format!("(algebra_flag_not {})", eval_flag_iff(x)),
        Condition::And(a, b) => format!(
            "(algebra_flag_and {} {})",
            eval_flag_iff(a),
            eval_flag_iff(b)
        ),
        Condition::Or(a, b) => format!(
            "(algebra_flag_or {} {})",
            eval_flag_iff(a),
            eval_flag_iff(b)
        ),
        Condition::Implies(a, b) => format!(
            "(algebra_flag_imp {} {})",
            eval_flag_iff(a),
            eval_flag_iff(b)
        ),
    }
}

/// Replay the two original expressions over the typed interpreter.
/// For a finite window the kernel must also unify the independently
/// substituted bodies with the exact requested equality.
pub(super) fn bit_equality(inputs: usize, x: &Term, y: &Term) -> Option<String> {
    use hale_types::proof::bits;
    if bits::agrees(x, y) {
        return Some(format!(
            "@HaleIR.Bits.checked {inputs} {} {} (by decide +kernel)",
            word(x), word(y)
        ));
    }
    let w = bits::window(x, y)?;
    Some(format!(
        "@HaleIR.Bits.masked {inputs} {} ({} : BitVec 64) {} {} (by decide +kernel)",
        word(&w.source), w.mask, word(&w.left), word(&w.right)
    ))
}

pub(super) fn member_equality(
    definitions: &mut String,
    ordinal: u32,
    idx: usize,
    inputs: usize,
    actual: &Term,
    expected: &Term,
    alg_proof: Option<&Proof>,
) -> String {
    if let Some(ap) = alg_proof {
        let args: String = (0..inputs)
            .map(|i| format!(" (ρ (⟨{i}, by decide⟩ : Fin {inputs}))"))
            .collect();
        let intro_binder = if inputs == 0 { "_" } else { "ρ" };
        let needs_congr = term_has_if(actual) || term_has_if(expected);
        if needs_congr && !definitions.contains("theorem algebra_if_congr ") {
            definitions.push_str(EVAL_CONGR_PRELUDE);
        }
        let helper = format!("algebra_refines_{ordinal}_{idx}");
        if !definitions.contains(&format!("\ntheorem {helper} :")) {
            let (stmt, cert_body) =
                hale_types::proof::algebra::emit_lean_statement_and_proof(ap)
                    .expect("checked Carrier::INT algebraic refinement certificate");
            definitions.push_str(&format!("\ntheorem {helper} : {stmt} := {cert_body}\n"));
        }
        if needs_congr {
            format!(
                "by intro {intro_binder}; exact Eq.trans {} (Eq.trans ({helper}{args}) (Eq.symm {}))",
                eval_word_eq(actual),
                eval_word_eq(expected)
            )
        } else {
            format!("by intro {intro_binder}; exact {helper}{args}")
        }
    } else if let Some(term) = bit_equality(inputs, actual, expected) {
        format!("by have h := {term}; exact h")
    } else {
        format!(
            "by intro ρ; simp only [HaleIR.eval] <;> exact ({})",
            super::SOLVE
        )
    }
}

pub(super) fn statement(
    definitions: &mut String,
    ordinal: u32,
    group: GroupId,
    inputs: usize,
    reference: (FunctionId, &Term),
    entries: &[(FunctionId, &Term, Option<Proof>)],
) -> (String, String) {
    let body = |(id, t): (FunctionId, &Term)| format!("⟨{}, {}⟩", id.index(), word(t));
    let members = entries
        .iter()
        .map(|(id, t, _)| body((*id, *t)))
        .collect::<Vec<_>>()
        .join(", ");
    let goal = format!(
        "(@HaleIR.Refines {inputs} model {} {} [{members}])",
        group.index(),
        body(reference)
    );
    let mut entry_proofs = Vec::with_capacity(entries.len());
    for (idx, (_, actual, alg_proof)) in entries.iter().enumerate() {
        entry_proofs.push(member_equality(
            definitions,
            ordinal,
            idx,
            inputs,
            actual,
            reference.1,
            alg_proof.as_ref(),
        ));
    }
    let proof = entry_proofs
        .into_iter()
        .rfold("trivial".to_string(), |rest, p| {
            format!("And.intro ({p}) ({rest})")
        });
    let refines_proof = format!("HaleIR.checked (by decide +kernel) ({proof})");
    if let Some(info) = super::quantity::refinement_uniform_quantity(entries) {
        let prefix = format!("measure_refines_{ordinal}");
        super::quantity::define_unit_from_domain(definitions, &prefix, info);
        (
            format!("(HaleIR.Quantity.ExactArithmetic {prefix} ∧ {goal})"),
            format!(
                "⟨HaleIR.Quantity.arithmetic {prefix} (by decide +kernel), {refines_proof}⟩"
            ),
        )
    } else {
        (goal, refines_proof)
    }
}
