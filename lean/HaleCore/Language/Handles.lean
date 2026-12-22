import HaleCore.Semantics

namespace HaleCore.Ownership

/-! ## Live arena references

The graph semantics permits a frame (or a queued message) to outlive
its receiver. An access requires a live handle. Count
births to distinguish incarnations of the same arranged instance. -/

structure Arena where
  inst : Instance
  generation : Nat
deriving DecidableEq

def current (c : Config) (i : Instance) : Arena := ⟨i, c.used.count i⟩

def Live (c : Config) (r : Arena) : Prop :=
  c.alive r.inst ∧ current c r.inst = r

variable {P : Prog} {c d : Config} {i j : Instance} {r : Arena}

/-- Historical ownership alone is insufficient. At each loan the
issuing owner and the receiving child must both be present. -/
inductive Chain (P : Prog) (c : Config) : Instance → Instance → Prop
  | self {i : Instance} : c.alive i → Chain P c i i
  | child {i j k : Instance} : Chain P c i k → Config.owns P c i j → c.alive j → Chain P c j k

theorem Chain.holder (path : Chain P c i j) : c.alive i := by
  cases path with
  | self a | child _ _ a => exact a

theorem Chain.source (path : Chain P c i j) : c.alive j := by
  induction path with
  | self a => exact a
  | child _ _ _ ih => exact ih

theorem used_of_alive (run : Exec P c) : ∀ i, c.alive i → i ∈ c.used := by
  induction run with
  | init => simp [Config.alive]
  | step _ t ih =>
    rintro i ⟨l, h⟩
    cases t with
    | birth _ _ _ _ _ | spawn _ _ _ _ _ _ =>
      simp only [List.mem_cons] at h ⊢
      rcases h with h | h
      · cases h; exact Or.inl rfl
      · exact Or.inr (ih _ ⟨_, h⟩)
    | teardown _ _ _ _ => exact ih _ ⟨_, List.mem_of_mem_erase h⟩
    | _ => exact ih _ ⟨_, h⟩

/-- Other births cannot change the generation of a live instance. -/
theorem current_step (run : Exec P c) (t : Trans P c d) (a : c.alive i) :
    current d i = current c i := by
  cases t with
  | birth k _ _ fresh _ =>
    have ne : k ≠ i := fun h => fresh (h.symm ▸ a)
    simp [current, ne]
  | spawn _ k _ _ fresh _ =>
    have ne : k ≠ i := fun h => fresh (h.symm ▸ used_of_alive run i a)
    simp [current, ne]
  | _ => rfl

theorem owns_step (t : Trans P c d) (own : Config.owns P c i j) :
    Config.owns P d i j := by
  cases t with
  | spawn _ _ _ _ _ _ =>
    exact own.imp_right (fun h => List.mem_append_right _ h)
  | _ => exact own

/-- The only transition that could remove a live owner is teardown,
and its immediate child is still alive before that step. -/
theorem owner_survives (t : Trans P c d) (own : Config.owns P c i j)
    (a : c.alive i) (b : c.alive j) : d.alive i := by
  obtain ⟨l, hl⟩ := a
  cases t with
  | birth _ _ _ _ _ | spawn _ _ _ _ _ _ => exact ⟨l, List.mem_cons_of_mem _ hl⟩
  | teardown k x _ drained =>
    have ne : (i, l) ≠ (k, x) := by
      rintro h
      cases h
      exact drained _ own b
    exact ⟨l, (List.mem_erase_of_ne ne).mpr hl⟩
  | _ => exact ⟨l, hl⟩

theorem Chain.step (t : Trans P c d) (path : Chain P c i j) (stay : d.alive i) :
    Chain P d i j := by
  induction path with
  | self _ => exact .self stay
  | child p own a ih =>
    exact .child (ih (owner_survives t own p.holder a)) (owns_step t own) stay

/-- `Held P c i r` describes how a reference to arena `r` got to
holder `i`. A fresh allocation or deep copy starts in the holder's
current arena. A raw loan travels down one ownership edge. Retaining
either across a step requires only the holder to survive that step. -/
inductive Held (P : Prog) : Config → Instance → Arena → Prop
  | fresh {c : Config} {i : Instance} : Exec P c → c.alive i → Held P c i (current c i)
  | lend {c : Config} {i j : Instance} {r : Arena} : Held P c i r → Config.owns P c i j → c.alive j → Held P c j r
  | keep {c d : Config} {i : Instance} {r : Arena} : Held P c i r → Trans P c d → d.alive i → Held P d i r

theorem Held.invariant (ref : Held P c i r) :
    Exec P c ∧ Chain P c i r.inst ∧ Live c r := by
  induction ref with
  | fresh run a => exact ⟨run, .self a, a, rfl⟩
  | lend _ own a ih =>
    exact ⟨ih.1, .child ih.2.1 own a, ih.2.2⟩
  | keep _ t stay ih =>
    obtain ⟨run, path, a, eq⟩ := ih
    have next := path.step t stay
    exact ⟨run.step t, next, next.source, (current_step run t a).trans eq⟩

/-- In any execution prefix, dereferencing a handle obtained under
these rules accesses the same live arena generation. -/
theorem arena_lifetime (ref : Held P c i r) : Live c r := ref.invariant.2.2

/-- Copy-on-delivery. The receiver has a current arena for a fresh
copy even if the sender has been torn down since publication. The bus
has to own its queued bytes and actually copy the payload. -/
theorem delivery_copy {fr : Frame} {s : List String} {f : Fn} {l : Locus}
    (run : Exec P c) (queued : (fr, s) ∈ c.queue) (takes : P.takes c s f (some (i, l))) :
    Held P { c with running := .deliver fr s f (some (i, l)) :: c.running } i (current c i) := by
  refine Held.fresh (run.step (Trans.deliver fr s f _ queued takes)) ?_
  rcases takes with ⟨_, _, _, _, _, _, h, alive, _⟩ | ⟨_, _, _, _, _, recv⟩
  · cases h; exact ⟨_, alive⟩
  · unfold Prog.onReceiver at recv
    split at recv
    · obtain ⟨_, h, alive⟩ := recv
      cases h
      exact ⟨_, alive⟩
    · cases recv

end HaleCore.Ownership
