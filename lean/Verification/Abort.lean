namespace HaleTrace

/-- A dispatch consumes an unset marker. It cannot be replaced by a
second read. The only transition to panic follows a failed dispatch. -/
def Mon.ValidStop (m : Mon) : Prop :=
  (m.sent.isSome = true → m.unset = true) ∧
  (m.panicked = true → m.aborted = true)

theorem Mon.step_stop {c : Spec} {m n : Mon} {d : Did}
    (ok : m.ValidStop) (step : m.step c d = some n) : n.ValidStop := by
  unfold Mon.step at step
  split at step
  · cases step
  · rename_i calm
    cases d with
    | load a b v =>
      simp only at step
      split at step
      · cases step; exact ok
      · split at step
        · rename_i marker
          cases step
          refine ⟨fun sent => ?_, fun h => False.elim (calm h)⟩
          simp only [Bool.and_eq_true, Option.isNone_iff_eq_none] at marker
          have empty := marker.2
          have old := ok.1 sent
          simp [Mon.unset, empty] at old
        · cases step; exact ok
    | store a b v =>
      simp only at step
      split at step
      · cases step; exact ⟨ok.1, fun h => False.elim (calm h)⟩
      · cases step
    | call t args passed r =>
      simp only at step
      split at step
      · split at step
        · rename_i dispatch
          cases step
          simp only [Bool.and_eq_true] at dispatch
          exact ⟨fun _ => dispatch.1.2,
            fun h => False.elim (calm h)⟩
        · cases step
      · split at step
        · split at step
          · rename_i abort; cases step; exact ⟨ok.1, fun _ => abort⟩
          · cases step
        · split at step
          · cases step; exact ok
          · cases step

theorem accepts_abort {c : Spec} {ds : List Did} {m : Mon}
    (ok : m.ValidStop) (acc : accepts c ds .halt m = true) :
    ∃ n, follow c ds m = some n ∧ n.ValidStop ∧ n.panicked = true := by
  induction ds generalizing m with
  | nil => exact ⟨m, rfl, ok, acc⟩
  | cons d ds ih =>
    simp only [accepts] at acc
    cases hs : m.step c d with
    | none => simp [hs] at acc
    | some n =>
      rw [hs] at acc
      obtain ⟨last, run, valid, panic⟩ := ih (Mon.step_stop ok hs) acc
      exact ⟨last, by simpa [follow, hs] using run, valid, panic⟩

/-- An accepted halt made exactly one well-formed failed attempt, called
the root panic and never stored a marker. The payload is the handler's
when the dispatch specification carries that payload. -/
def Stops (h : HaleSession.Handler) (c : Spec) (ds : List Did) : Prop :=
  c.payload = h.payload ∧ accepts c ds .ret {} ≠ true ∧
  ∃ m r, follow c ds {} = some m ∧ m.panicked = true ∧
    m.sent = some r ∧ low 4 r = 0 ∧ m.stored = false ∧ m.unset = true ∧
    (publications c ds).length = 1 ∧ (∀ p ∈ publications c ds, c.good p.1 p.2 = true) ∧
    ∀ (s : HaleSession.Machine) (w : Nat), s.phase = .held w →
      s.seen = (m.mv == some 1) →
      ∀ (contract : W → List W → Prop) (delivered : List W), contract h.payload delivered →
      (publications c ds).map (fun _ => c.payload) = (HaleSession.failed h s delivered).attempts ∧
      HaleSession.Aborts h s w contract (HaleSession.failed h s delivered)

theorem run_aborts (h : HaleSession.Handler) {c : Spec} {ds : List Did}
    (payload : c.payload = h.payload) (acc : accepts c ds .halt {} = true) : Stops h c ds := by
  obtain ⟨m, hf, ok, panic⟩ := accepts_abort (by simp [Mon.ValidStop]) acc
  have abort := ok.2 panic
  obtain ⟨count, good⟩ := follow_sent hf
  unfold Mon.aborted at abort
  cases sent : m.sent with
  | none => simp [sent] at abort
  | some r =>
    have unset := ok.1 (by simp [sent])
    simp only [sent, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at abort
    have one : (publications c ds).length = 1 := by
      rcases count with ⟨_, impossible⟩ | ⟨_, _, one⟩
      · rw [sent] at impossible; cases impossible
      · exact one
    refine ⟨payload, ?_, m, r, hf, panic, sent, abort.1, abort.2, unset, one, good, ?_⟩
    · intro returns
      obtain ⟨n, same, calm, _⟩ := accepts_follow returns
      rw [hf] at same
      cases same
      simp [panic] at calm
    · intro s w held agree contract delivered event
      refine ⟨?_, held, ?_, delivered, event, rfl⟩
      · obtain ⟨p, hp⟩ := List.length_eq_one_iff.mp one
        simp [hp, payload, HaleSession.failed]
      rw [agree]
      unfold Mon.unset at unset
      cases mv : m.mv with
      | none => rfl
      | some v =>
        have ne : v ≠ 1 := by simpa [mv] using unset
        simpa using ne

end HaleTrace
