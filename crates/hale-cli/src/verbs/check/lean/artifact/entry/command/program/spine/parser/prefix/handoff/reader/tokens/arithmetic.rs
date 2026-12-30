//! Scalar helpers are reduced at their actual operands. A retained unary
//! helper is independently read from bytes. For an inlined product of
//! bit-selected factors only the bits actually inspected can contribute.
use super::*;

fn selector(v: &Value) -> Option<u64> {
    match v {
        Binary(Op::Mul, x, y) => Some(selector(x)? | selector(y)?),
        Branch(Compare::Eq, t, a, b) => {
            let [Binary(Op::BitAnd, x, m), Lit(0)] = t.as_ref() else {
                return None;
            };
            if **x != Slot(0) || !matches!((&**a, &**b), (Lit(_), Lit(_))) {
                return None;
            }
            Some(literal_word(m)? as u64)
        }
        _ => None,
    }
}

pub(super) fn emit(
    out: &mut String,
    p: &Program,
    bytes: &[u8],
    words: &BTreeSet<usize>,
) -> Option<(String, usize)> {
    let mut rules = String::new();
    let mut retained = None;
    for &i in words {
        let f = &p.functions[i];
        if f.inputs != [Sort::Word] {
            return None;
        }
        if candidate(bytes, &f.name) {
            if retained.replace(i).is_some() {
                return None;
            }
            continue;
        }
        write!(rules, ", f{i}").ok()?;
        let Equations::Return(a) = f.equations.as_ref().ok()? else {
            return None;
        };
        let mut callees = vec![];
        fn visit(v: &Value, items: &mut Vec<usize>) {
            match v {
                Apply(g, args) => {
                    items.push(*g);
                    for x in args {
                        visit(x, items)
                    }
                }
                Binary(_, a, b) => {
                    visit(a, items);
                    visit(b, items)
                }
                Branch(_, _, a, b) => {
                    visit(a, items);
                    visit(b, items)
                }
                _ => {}
            }
        }
        visit(a, &mut callees);
        for g in callees {
            if words.contains(&g) {
                continue;
            }
            let Equations::Return(v) = p.functions[g].equations.as_ref().ok()? else {
                return None;
            };
            let mask = selector(v)?;
            if mask == 0 || mask >= 64 {
                return None;
            }
            let limit = mask + 1;
            writeln!(
                out,
                "
private theorem power{g} (x : BitVec 64) :
    f{g} x = BitVec.twoPow 64 ((x &&& {mask}#64).toNat % 64) := by
  have check : ∀ n : Fin {limit}, f{g} (BitVec.ofNat 64 n.val) =
      BitVec.twoPow 64 (n.val % 64) := by decide +kernel
  have bound : (x &&& {mask}#64).toNat < {limit} :=
    Nat.lt_succ_of_le (Nat.and_le_right (n := x.toNat) (m := {mask}))
  have proof := check ⟨_,bound⟩
  simp only [BitVec.ofNat_toNat, BitVec.setWidth_eq] at proof
  simpa (config := {{ground := true}}) only [f{g}, BitVec.and_assoc] using proof"
            )
            .ok()?;
            write!(rules, ", power{g}").ok()?;
        }
    }
    let i = retained?;
    let name = lean_list(p.functions[i].name.as_bytes());
    writeln!(out,"
private def wordCode := (ParserResult.wordBody artifactBytes
  ((ParserResult.index artifactBytes {name}).getD 0)).getD (.lit 0)
private theorem resolved : wasmStageEq [wordCode] := by decide +kernel

private theorem affine (a b c x : BitVec 64) :
    a + (x-b)*c = x*c + (a + (-b)*c) := by
  rw [BitVec.sub_eq_add_neg, BitVec.add_mul, ← BitVec.add_assoc, BitVec.add_comm a, BitVec.add_assoc]

private theorem scalar (x : BitVec 64) : ParserResult.applyWord wordCode x = f{i} x := by
  rw [(List.cons.inj resolved).1]
  unfold ParserResult.applyWord f{i}
  simp (config := {{decide := true, ground := true}}) only [HaleTrace.Term.eval, HaleTrace.Rel.test,
    environment, List.getElem?_cons_zero, Option.getD_some, BitVec.slt_iff_toInt_lt, bias, affine]
  simp (config := {{ground := true}}) only [BitVec.sub_eq_add_neg]
  have unsigned (h : 0 ≤ x.toInt) : (x.toNat : Int) = x.toInt := by
    rw [BitVec.toInt_eq_toNat_cond] at h ⊢
    split at h <;> split <;> omega
  repeat' first | (with_reducible rfl) | (exfalso; omega) | simp (disch := omega) only [unsigned] | split

private theorem low (x y : BitVec 64) :
    (x + y * 2#64) &&& 1#64 = x &&& 1#64 := by
  apply BitVec.eq_of_toNat_eq
  simp only [BitVec.toNat_and, show (1#64).toNat = 2^1-1 from rfl, Nat.and_two_pow_sub_one_eq_mod,
    BitVec.toNat_add, BitVec.toNat_mul, show (2#64).toNat = 2 from rfl]
  omega

private theorem insertBit (x : BitVec 64) :
    (x &&& 1#64) ||| 2#64 = 2#64 + (x &&& 1#64) := by
  have h : (x &&& 1#64).toNat ≤ 1 := Nat.and_le_right (n := x.toNat) (m := 1)
  have bit : x &&& 1#64 = 0#64 ∨ x &&& 1#64 = 1#64 := by
    simp only [← BitVec.toNat_inj, show (0#64).toNat = 0 from rfl, show (1#64).toNat = 1 from rfl]
    omega
  rcases bit with h|h <;> rw [h] <;> rfl").ok()?;
    Some((rules, i))
}

pub(super) fn dispatch(out: &mut String, rules: &str, retained: usize, split: Option<i64>) {
    let mut proof = String::new();
    let extra=format!(", ParserResult.eval, ite_false, List.cons_append, List.nil_append, low, insertBit,
      BitVec.shiftLeft_eq_mul_twoPow, agree,
      show ∀ a : BitVec 64, a &&& (18446744073709551615#64) = a from fun _ => BitVec.and_allOnes{rules}");
    accumulator::normalize_action(&mut proof, &extra);
    out.push_str(&proof);
    if let Some(bound) = split {
        let offset = bound.wrapping_neg() as u64;
        let next = bound.wrapping_add(1) as u64;
        let bound = bound as u64;
        writeln!(out,"    clear agree
    generalize x0 + x2 * 2#64 = w
    have nonzero (v : BitVec 64) : 1#64 + (v >>> 2) ≠ 0#64 := by
      intro h
      have z := congrArg BitVec.toNat h
      simp (config := {{ground := true}}) only [BitVec.toNat_add, BitVec.toNat_ushiftRight, Nat.shiftRight_eq_div_pow] at z
      have := v.isLt
      omega
    have lower := BitVec.le_toInt w
    have unsigned (h : 0 ≤ w.toInt) : (w.toNat : Int) = w.toInt := by
      rw [BitVec.toInt_eq_toNat_cond] at h ⊢
      split at h <;> split <;> omega
    have addEq (k d : BitVec 64) : (w + k = d) ↔ (w + k).toInt = d.toInt := BitVec.toInt_inj.symm
    by_cases first : x1 = {bound}#64
    · subst x1
      simp (config := {{decide := true, ground := true}}) only [ite_true, ite_false, BitVec.add_assoc, nonzero, eq_self]
      repeat' first
      | (with_reducible rfl)
      | (exfalso; omega)
      | (split <;> try simp (config := {{ground := true}}) (disch := omega) only [addEq, BitVec.toInt_add, Int.bmod_eq_of_le, unsigned, eq_self, ite_true, ite_false, nonzero])
    by_cases second : x1 = {next}#64
    · subst x1
      simp (config := {{decide := true, ground := true}}) only [ite_true, ite_false, BitVec.add_assoc, nonzero, eq_self]
      repeat' first
      | (with_reducible rfl)
      | (exfalso; omega)
      | (split <;> try simp (config := {{ground := true}}) (disch := omega) only [addEq, BitVec.toInt_add, Int.bmod_eq_of_le, unsigned, eq_self, ite_true, ite_false, nonzero])
      all_goals
        simp (config := {{ground := true}}) (disch := omega) only [f{retained}, BitVec.toInt_add, Int.bmod_eq_of_le, ite_eq_right]
    clear nonzero lower unsigned addEq
    have far : 1 < (x1 + {offset}#64).toNat := by
      have notZero : (x1 + {offset}#64).toNat ≠ 0 := fun h => first ((BitVec.add_left_inj ({offset}#64)).mp (BitVec.eq_of_toNat_eq h))
      have notOne : (x1 + {offset}#64).toNat ≠ 1 := fun h => second ((BitVec.add_left_inj ({offset}#64)).mp (BitVec.eq_of_toNat_eq h))
      omega
    simp only [first, second, ite_false]").unwrap();
    }
    writeln!(
        out,
        "    repeat' first | (with_reducible rfl) | (exfalso; omega) | split"
    )
    .unwrap();
}
