import HaleCore.Claim

namespace HaleCore

/-! # Certificates and the checker

The compiler emits one certificate per certified law row; `check`
accepts or refuses it against the model, and `check_sound` is the one
theorem a generated package relies on: `check c m k = true → c.holds m`.
A generated `Proofs.lean` proves `check c m k = true` by `decide`, so the
kernel evaluates `check` on the stated rows and nothing else is trusted
about the program. -/

/-- The certificate of a claim. -/
inductive Cert where
  /-- `forbidReaches`: a set of functions containing every function one
  step from the source and closed under steps, disjoint from the
  destination. -/
  | closure (s : List Fn)
  /-- `requireEndpoint`: the locus of the group at that end. -/
  | witness (locus : Locus)
  /-- `count`: the enumerated loci at that end. -/
  | rows (loci : List Locus)
  /-- `coverKeys`: the one recipient instance of every key. -/
  | recipients (xs : List (Nat × Instance))
  /-- `onlyEdges`, `noSilentLoss`: the stated rows are the certificate. -/
  | none
deriving DecidableEq, Repr

/-- The functions one selected, non-avoided step from `a`. -/
def stepTargets (m : Model) (v : Via) (avoid : List Fn) (a : Fn) : List Fn :=
  (m.edges.filter (fun e => v.selects e.kind && e.src == a && !avoid.contains e.dst)).map (·.dst)

/-- The checker. -/
def check (c : Claim) (m : Model) (k : Cert) : Bool :=
  match c, k with
  | .forbidReaches s d v av, .closure S =>
      (m.groupFns s).all (fun a => (stepTargets m v av a).all (fun b => S.contains b))
      && S.all (fun a => (stepTargets m v av a).all (fun b => S.contains b))
      && (m.groupFns d).all (fun b => !S.contains b)
  | .onlyEdges s d grants, .none =>
      m.edges.all (fun e =>
        !((m.groupFns s).contains e.src && (m.groupFns d).contains e.dst)
        || grants.contains ⟨e.kind, e.topic⟩)
  | .requireEndpoint p g t, .witness l =>
      (m.groupLoci g).contains l && (m.endpointLoci p t).contains l
  | .count p t c n, .rows loci =>
      (loci == m.endpointLoci p t) && c.decide loci.length n
  | .coverKeys t lo hi g, .recipients xs =>
      (keysIn lo hi).all (fun k => match m.recipients t g k with
        | [r] => xs.contains (k, r.inst)
        | _ => false)
  | .noSilentLoss t, .none =>
      m.routes.all (fun r => r.topic != t
        || (!r.swallow && r.shedding.isEmpty && r.discarding.isEmpty))
  | _, _ => false

/-! ## Soundness -/

theorem mem_stepTargets {m : Model} {v : Via} {avoid : List Fn} {a b : Fn} :
    b ∈ stepTargets m v avoid a ↔ Step m v avoid a b := by
  simp [stepTargets, Step]
  grind

/-- A set closed under steps holds everything reachable from its members. -/
theorem reach_in_closure {m : Model} {v : Via} {avoid : List Fn} {S : List Fn}
    (closed : ∀ a ∈ S, ∀ b, Step m v avoid a b → b ∈ S) :
    ∀ {c b : Fn}, Reach m v avoid c b → c ∈ S → b ∈ S := by
  intro c b h
  induction h with
  | refl => exact id
  | step _ hstep ih => intro hc; exact closed _ (ih hc) _ hstep

theorem Cmp.decide_sound {c : Cmp} {a b : Nat} (h : c.decide a b = true) : c.holds a b := by
  cases c <;> simp [Cmp.decide, Cmp.holds] at h ⊢ <;> omega

/-- The theorem a generated package stands on. -/
theorem check_sound (c : Claim) (m : Model) (k : Cert) (h : check c m k = true) : c.holds m := by
  cases c with
  | forbidReaches s d v av =>
    cases k with
    | closure S =>
      simp only [check, Bool.and_eq_true, List.all_eq_true] at h
      obtain ⟨⟨hsrc, hclosed⟩, hdst⟩ := h
      have closed : ∀ a ∈ S, ∀ b, Step m v av a b → b ∈ S := by
        intro a ha b hb
        have := hclosed a ha b (mem_stepTargets.mpr hb)
        simpa using this
      intro a ha b hb ⟨c, hac, hcb⟩
      have hc : c ∈ S := by simpa using hsrc a ha c (mem_stepTargets.mpr hac)
      have hbS : b ∈ S := reach_in_closure closed hcb hc
      have hbn : b ∉ S := by simpa using hdst b hb
      exact hbn hbS
    | _ => simp [check] at h
  | onlyEdges s d grants =>
    cases k with
    | none =>
      simp only [check, List.all_eq_true] at h
      intro e he hs hd
      have hh := h e he
      simp at hh
      grind
    | _ => simp [check] at h
  | requireEndpoint p g t =>
    cases k with
    | witness l =>
      simp only [check, Bool.and_eq_true] at h
      exact ⟨l, by simpa using h.1, by simpa using h.2⟩
    | _ => simp [check] at h
  | count p t c n =>
    cases k with
    | rows loci =>
      simp only [check, Bool.and_eq_true, beq_iff_eq] at h
      obtain ⟨hl, hc⟩ := h
      subst hl
      exact Cmp.decide_sound hc
    | _ => simp [check] at h
  | coverKeys t lo hi g =>
    cases k with
    | recipients xs =>
      simp only [check, List.all_eq_true] at h
      intro key hk
      have hh := h key hk
      generalize m.recipients t g key = rs at hh ⊢
      match rs with
      | [] => simp at hh
      | [_] => rfl
      | _ :: _ :: _ => simp at hh
    | _ => simp [check] at h
  | noSilentLoss t =>
    cases k with
    | none =>
      simp only [check, List.all_eq_true] at h
      intro r hr ht
      have hh := h r hr
      simp [ht] at hh
      grind
    | _ => simp [check] at h

end HaleCore
