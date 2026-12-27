//! Extend a terminal copy through the second word. An unresolved
//! payload is identified by a reached source request with its exact
//! argument and result. Only the other alternative gives a linked return.
use super::*;

pub(super) struct Gate {
    pub deferred: usize,
    pub invalid: usize,
    pub flagged: usize,
    conversion: usize,
    high: i64,
    low: i64,
    scale: i64,
    shift: u32,
    divisor: i64,
    flag: i64,
}

fn masked(v: &Value) -> Option<i64> {
    let Binary(Op::BitAnd, x, mask) = v else {
        return None;
    };
    let Lit(m) = **mask else { return None };
    (**x == Slot(3)).then_some(m)
}

pub(super) fn inspect(other: &Value, output: usize, forwarded: &Value) -> Option<Gate> {
    let Branch(Compare::Eq, test, yes, no) = other else {
        return None;
    };
    let [Binary(Op::Rem, sum, divisor), Lit(0)] = &**test else {
        return None;
    };
    let Lit(divisor) = **divisor else { return None };
    let Binary(Op::Add, upper, lower) = &**sum else {
        return None;
    };
    let Binary(Op::Mul, register, scale) = &**upper else {
        return None;
    };
    let Lit(scale) = **scale else { return None };
    let Branch(Compare::Eq, second, pass, flagged) = &**yes else {
        return None;
    };
    let [field, Lit(0)] = &**second else {
        return None;
    };
    let Apply(deferred, args) = &**pass else {
        return None;
    };
    let [Slot(4), Apply(conversion, ws)] = args.as_slice() else {
        return None;
    };
    let high = masked(forwarded)?;
    let low = masked(lower)?;
    let flag = masked(field)?;
    if **register != Slot(2)
        || ws != &[Slot(2)]
        || divisor <= 0
        || scale <= 1
        || !(scale as u64).is_power_of_two()
        || !(0..scale).contains(&low)
        || !(0..scale).contains(&flag)
        || high < 0
        || high.checked_mul(scale).is_none()
    {
        return None;
    }
    Some(Gate {
        deferred: *deferred,
        invalid: terminal(no, output)?,
        flagged: terminal(flagged, output)?,
        conversion: *conversion,
        high,
        low,
        scale,
        shift: scale.trailing_zeros(),
        divisor,
        flag,
    })
}

impl Gate {
    // Enumerate at most a byte in the conversion proof. A missing
    // linked target leaves the earlier source-only alternative intact.
    pub(super) fn target<'a>(
        &self,
        ir: &'a Program,
        bytes: &[u8],
        empty: usize,
        output: usize,
        terminal_tag: usize,
    ) -> Option<&'a str> {
        let callee = &ir.functions[self.deferred];
        let Equations::Cases(arms) = callee.equations.as_ref().ok()? else {
            return None;
        };
        (self.high <= 255
            && terminal(arms.get(empty)?, output)? == terminal_tag
            && candidate(bytes, &callee.name))
        .then_some(callee.name.as_str())
    }

    pub(super) fn emit(
        &self,
        plans: &mut Vec<String>,
        i: usize,
        input: usize,
        words: &str,
        tags: (usize, usize, usize, usize),
        phase: &str,
        test: &str,
        linked: bool,
    ) -> String {
        let (empty, tag, bad, end) = tags;
        let Self {
            deferred,
            invalid,
            flagged,
            conversion,
            high,
            low,
            scale,
            shift,
            divisor,
            flag,
        } = self;
        let read = format!("Preparation.second artifactBytes Selector.entry symbol {phase} {tag}");
        let slot = plans.len();
        plans.push(read.clone());
        let d = format!("(x3 &&& ({}#64))", high);
        let rem =
            format!("BitVec.srem ({d} * ({scale}#64) + (y &&& ({low}#64))) ({divisor}#64) = 0#64");
        let clear = format!("y &&& ({flag}#64) = 0#64");
        let split = replay::reaches(&[
            spine::Reach::Next(Slot(4)),
            spine::Reach::Next(Apply(*conversion, vec![Slot(2)])),
        ]);
        let reduce = |slot: usize| {
            format!("  have hs := congrArg (fun ps : List Plan => ps[{slot}]?.getD .reject) knownStages0
  generalize hm : artifactBytes = b at hs ⊢
  clear hm
  as_aux_lemma =>
    simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some] at hs
    rw [hs]
    clear hs
    simp (config := {{decide := true, ground := true}}) only [act, Plan.eval, HaleTrace.Test.holds,
      HaleTrace.Rel.test, HaleTrace.Term.eval, environment, HaleTrace.mask, BitVec.and_assoc,
      List.length_cons, List.length_nil, List.cons_append, List.nil_append, List.getElem?_cons_succ,
      List.getElem?_cons_zero, Option.getD_some, beq_iff_eq, List.map_nil, and_self, ite_true]
    have packed := Preparation.packedRem x3 y ({high}#64) ({low}#64) ({divisor}#64) {shift}
      (by decide) (by decide) (by decide)
    change ((y &&& ({low}#64)) ||| ({d} * ({scale}#64))).umod ({divisor}#64) =
      ({d} * ({scale}#64) + (y &&& ({low}#64))).srem ({divisor}#64) at packed
    have full (v : BitVec 64) : v &&& (18446744073709551615#64) = v := BitVec.and_allOnes
    rw [packed, full]")
        };
        let mut link = String::new();
        let mut call = String::new();
        let mut reached = String::new();
        let mut short = String::new();
        if linked {
            for (name, reply, copy) in [
                ("send", String::new(), "none".to_string()),
                (
                    "reply",
                    format!(" (some {end})"),
                    format!("(some ⟨{end},[]⟩)"),
                ),
            ] {
                let read = format!(
                    "Preparation.toward artifactBytes Selector.entry symbol callee {phase} {tag}{reply}"
                );
                let proof = reduce(plans.len());
                plans.push(read.clone());
                writeln!(
                    link,
                    "set_option maxRecDepth 32768 in
theorem {name} (x3 y : BitVec 64) (r : {rem}) (c : {clear}) :
    act [y,{d}] ({read}) = some (.resume [f{conversion} {d}] {copy}) := by
{proof}
    simp (config := {{decide := true, ground := true}}) only [r, c, ite_true, List.map_cons,
      List.map_nil, Option.map_some, Option.map_none, HaleTrace.Term.eval, environment,
      List.getElem?_cons_zero, List.getElem?_cons_succ, Option.getD_some]
    obtain ⟨b, hb⟩ := Preparation.finiteField x3 {high}
    rw [hb]
    clear hb
    revert b
    decide +kernel"
                )
                .unwrap();
            }
            short = format!(
                "by_cases e : t = .c{empty}
          · subst t
            left
            simp only [f{i}, h, r, c, f{deferred}, ↓reduceIte]
            refine .copy ⟨{tag},[some x3,none]⟩ (Pair.Input.image (.c{tag} y .c{empty})) {phase} {d}
              {end} rfl rfl ?_ (.payload callee {tag} {empty} y (f{conversion} {d}) {end} rfl rfl
                (reply x3 y r c) (by decide +kernel))
            exact (copy{tag} x3).trans (ite_eq_left h)
          have more : ∀ j, Pair.Input.image t ≠ .node j [] := by
            intro j eq
            cases t with
            | c{empty} => exact e rfl
            | c{tag} _ _ => cases eq
          "
            );
            call = format!(
                "Preparation.Launches artifactBytes Selector.entry symbol callee {words}
      (Pair.Input.image x0) (Pair.Input.image t) n ∧
      "
            );
            reached = format!(
                "\n            Preparation.Launches.tail {tag} x3 y {phase} {d} (Pair.Input.image t) _ more rfl
              ((step{tag} x3).trans (ite_eq_left h)) (send x3 y r c), "
            );
        }
        let second = reduce(slot);
        format!("{link}theorem secondWord (x3 y : BitVec 64) (stop : ¬ ({rem} ∧ {clear})) :
    act [y,{d}] ({read}) =
      if {rem} then some (.stop ⟨{flagged},[]⟩) else some (.stop ⟨{invalid},[]⟩) := by
{second}
    by_cases r : {rem}
    · have h : ¬ ({clear}) := fun a => stop ⟨r,a⟩
      simp only [r, h, ite_true, ite_false]
    · simp only [r, ite_false]

open HaleIR.Structural in
theorem checked (x0 : D{input}) :
    Preparation.Returns artifactBytes Selector.entry symbol {words} (Pair.Input.image x0)
      (Delivery.image (f{i} x0 {words})) ∨
    ∃ t n, {call}Makes source (.call (.r{i} x0 {words})) ⟨_,Request.r{deferred} t n⟩ ∧
      f{i} x0 {words} = f{deferred} t n := by
  cases x0 with
  | c{empty} => exact .inl (onEnd _ trivial)
  | c{tag} x3 xs =>
    by_cases h : {test}
    case neg =>
      left
      simp only [f{i}, h, ite_false, ↓reduceIte]
      refine .stop ⟨{tag},[some x3,none]⟩ (Pair.Input.image xs) {bad} rfl ?_
      exact (step{tag} x3).trans (ite_eq_right h)
    cases xs with
    | c{empty} => exact .inl (onEnd _ trivial)
    | c{tag} y t =>
      by_cases r : {rem}
      · by_cases c : {clear}
        · {short}refine .inr ⟨t, f{conversion} {d}, {reached}?_, ?_⟩
          · refine .inside (.next (.ret _) (.next (.ret _) (.yes rfl
              (.next (.bind (.ret _) (.bind (.ret _) (.ret _))) (.next (.ret _) (.yes h ?_))))))
            refine .next (.ret _) (.next (.ret _) (.next (.bind (.ret _) (.bind (.ret _) (.ret _))) ?_))
            refine .inside (.next (.ret _) (.next (.ret _) (.no (by decide) ?_)))
            refine .next ?_ (.next (.ret _) (.yes r
              (.next (.bind (.ret _) (.bind (.ret _) (.ret _))) (.next (.ret _) (.yes c {split})))))
            exact .bind (.bind (.bind (.ret _) (.bind (.ret _) (.ret _)))
              (.bind (.bind (.ret _) (.bind (.ret _) (.ret _))) (.ret _)))
              (.bind (.ret _) (.ret _))
          · simp (config := {{decide := true}}) only [f{i}, h, r, c, ↓reduceIte]
        · left
          simp only [f{i}, h, r, c, ↓reduceIte]
          refine .copy ⟨{tag},[some x3,none]⟩ (Pair.Input.image (.c{tag} y t)) {phase} {d}
            {flagged} rfl rfl ?_ (.checked {tag} y (Pair.Input.image t) {flagged} rfl ?_)
          · exact (flagged{tag} x3).trans (ite_eq_left h)
          · exact (secondWord x3 y (fun a => c a.2)).trans (ite_eq_left r)
      · left
        simp only [f{i}, h, r, ↓reduceIte]
        refine .copy ⟨{tag},[some x3,none]⟩ (Pair.Input.image (.c{tag} y t)) {phase} {d}
          {invalid} rfl rfl ?_ (.checked {tag} y (Pair.Input.image t) {invalid} rfl ?_)
        · exact (invalid{tag} x3).trans (ite_eq_left h)
        · exact (secondWord x3 y (fun a => r a.1)).trans (ite_eq_right r)")
    }
}
