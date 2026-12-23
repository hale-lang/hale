/- A typed store is either a change at a visible boundary or a private
   assignment. The observation can keep the old receiver on rejection.
   Each matching table update must preserve the same reachable states. -/
namespace HaleIR

variable {n : Nat} {S : Type}

/-- The same right-associated conjunction as the transition portion
    of the induction hypothesis. Positions count writes only. -/
def frameRules {P : Type} : List (P → Prop) → P → Prop
  | [], _ => True
  | [r], p => r p
  | r :: q :: rs, p => r p ∧ frameRules (q :: rs) p

/-- Check a store with only the selected rule in scope. A private step
    is the identity. A completed list batch selects one rule, even when
    the implementation saved and installed many words. -/
def selects {P : Type} (rules : List (P → Prop)) (holds : S → P → Prop) :
    List (Option Nat) → List (S → S) → Prop
  | [], [] => True
  | none :: is, f :: fs => f = id ∧ selects rules holds is fs
  | some i :: is, f :: fs =>
    (∃ r, rules[i]? = some r ∧ ∀ x p, r p → holds x p → holds (f x) p) ∧
      selects rules holds is fs
  | _, _ => False

/-- Keep the row sequence in the theorem type, even for two identical
    updates. Both obligations use the same observed sequence of steps. -/
structure IndexedFrame {P : Type} (rules : List (P → Prop)) (holds : S → P → Prop)
    (rows : List (Option Nat)) (steps : List (S → S)) (coverage : Prop) : Prop where
  covered : coverage
  selected : selects rules holds rows steps

def Covers (reachable : S → Prop) (view : Inputs n → S) :
    List (Put n) → Inputs n → List (S → S) → Prop
  | [], _, [] => True
  | w :: ws, t, f :: fs =>
      view (write w t) = f (view t) ∧
      (∀ x, reachable x → reachable (f x)) ∧
      Covers reachable view ws (write w t) fs
  | _, _, _ => False

theorem Covers.prefix {reachable : S → Prop} {view : Inputs n → S}
    {writes : List (Put n)} {t : Inputs n} {steps : List (S → S)}
    (covered : Covers reachable view writes t steps)
    (start : reachable (view t)) (i : Nat) :
    reachable (view (runWrites (writes.take i) t)) := by
  induction writes generalizing t steps i with
  | nil => cases i <;> exact start
  | cons w ws ih =>
    cases steps with
    | nil => contradiction
    | cons f fs =>
      obtain ⟨eq, closed, rest⟩ := covered
      cases i with
      | zero => exact start
      | succ i =>
        have next : reachable (view (write w t)) := eq.symm ▸ closed _ start
        exact ih rest next i

/-- A list operation captures each changed word before publishing the
    count and elements. A set leaves the count alone. Only private local
    slots and one such interval may be touched inside a private batch. -/
def listBatch (locals : Nat) (lists : List (Nat × Nat)) (ws : List (Put n)) : Bool :=
  let k := ws.length / 2
  let saves := ws.take k
  let puts := ws.drop k
  let matched := (saves.zip puts).zipIdx
  0 < k && ws.length == 2 * k && lists.any fun (base, cap) =>
    (k == cap || k == cap + 1) && base + cap < locals &&
    ws.all (fun w => locals ≤ w.slot.val ||
      (base ≤ w.slot.val && w.slot.val ≤ base + cap)) &&
      matched.all fun ((save, put), i) =>
        locals ≤ save.slot.val && put.slot.val == base + cap + 1 - k + i &&
          match put.rhs with
          | .arg j => j == save.slot
          | _ => false

/-- Every scalar store and local binding is a single instruction. A
    bounded update becomes observable exactly at its final install. -/
def privateBatch (locals : Nat) (lists : List (Nat × Nat)) : List (Put n) → Bool
  | [w] => lists.all fun (base, cap) => w.slot.val < base || base + cap < w.slot.val
  | ws => listBatch locals lists ws

/-- Check the partition against the actual emitted instructions, including
    the final suffix. Closure uses the same transition as the endpoint. -/
def Batches (reachable : S → Prop) (view : Inputs n → S)
    (locals : Nat) (lists : List (Nat × Nat)) :
    List (Put n) → Inputs n → List (Nat × (S → S)) → Prop
  | ws, _, [] => ws = []
  | ws, t, (k, f) :: rest =>
    let block := ws.take k
    let next := runWrites block t
    block.length = k ∧ privateBatch locals lists block = true ∧
    view next = f (view t) ∧ (∀ x, reachable x → reachable (f x)) ∧
    Batches reachable view locals lists (ws.drop k) next rest

/-- Count the instructions in the completed operations of a prefix. -/
def committed : List (Nat × (S → S)) → Nat → Nat
  | [], _ => 0
  | (k, _) :: rest, i => if k ≤ i then k + committed rest (i - k) else 0

variable {reachable : S → Prop} {view : Inputs n → S}
  {locals : Nat} {lists : List (Nat × Nat)} {ws : List (Put n)}
  {t : Inputs n} {steps : List (Nat × (S → S))}

theorem Batches.complete (ok : Batches reachable view locals lists ws t steps) :
    committed steps ws.length = ws.length := by
  induction steps generalizing t ws with
  | nil =>
    change ws = [] at ok
    subst ws
    rfl
  | cons pair rest ih =>
    obtain ⟨k, f⟩ := pair
    obtain ⟨len, _, _, _, covered⟩ := ok
    rw [List.length_take] at len
    have le : k ≤ ws.length := by omega
    have tail := ih covered
    rw [List.length_drop] at tail
    rw [committed, ite_eq_left le, tail]
    omega

theorem Batches.prefix (ok : Batches reachable view locals lists ws t steps)
    (start : reachable (view t)) (i : Nat) :
    reachable (view (runWrites (ws.take (committed steps i)) t)) := by
  induction steps generalizing t ws i with
  | nil => exact start
  | cons pair rest ih =>
    obtain ⟨k, f⟩ := pair
    obtain ⟨_, _, eq, closed, covered⟩ := ok
    rw [committed]
    split
    · rw [List.take_add, runWrites_append]
      exact ih covered (eq.symm ▸ closed _ start) _
    · exact start

/-- Partial instructions can differ from the public state on locals
    and at most one list. Other lists, scalar fields and request words
    keep their actual values at every microstep. -/
def PrivateChange (locals : Nat) (lists : List (Nat × Nat)) (u v : Inputs n) : Prop :=
  u = v ∨ ∃ span ∈ lists, ∀ j : Fin n, j.val < locals →
    (j.val < span.1 ∨ span.1 + span.2 < j.val) → u j = v j

theorem runWrites_outside (j : Fin n) (free : ∀ p ∈ ws, j.val ≠ p.slot.val) :
    runWrites ws t j = t j := by
  induction ws generalizing t with
  | nil => rfl
  | cons p rest ih =>
    rw [runWrites, ih (fun q member => free q (List.mem_cons_of_mem p member))]
    exact ite_eq_right (free p (List.mem_cons_self))

theorem listBatch.privateChange (ok : listBatch locals lists ws = true)
    (i : Nat) : PrivateChange locals lists (runWrites (ws.take i) t) t := by
  unfold listBatch at ok
  simp only [Bool.and_eq_true, List.any_eq_true] at ok
  obtain ⟨_, ⟨base, cap⟩, span, ⟨_, guard⟩, _⟩ := ok
  refine Or.inr ⟨(base, cap), span, ?_⟩
  intro j lt outside
  apply runWrites_outside
  intro p mem
  have hp := List.all_eq_true.mp guard p (List.mem_of_mem_take mem)
  simp only [Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq] at hp
  change j.val < base ∨ base + cap < j.val at outside
  omega

theorem Batches.privateChange (ok : Batches reachable view locals lists ws t steps)
    (i : Nat) : PrivateChange locals lists (runWrites (ws.take i) t)
      (runWrites (ws.take (committed steps i)) t) := by
  induction steps generalizing t ws i with
  | nil =>
    change ws = [] at ok
    subst ws
    exact Or.inl (by simp)
  | cons pair rest ih =>
    obtain ⟨k, f⟩ := pair
    obtain ⟨len, shape, _, _, covered⟩ := ok
    rw [committed]
    split
    next le =>
      have split : ws.take i = ws.take k ++ (ws.drop k).take (i - k) := by
        rw [← List.take_add, Nat.add_sub_of_le le]
      rw [split, List.take_add, runWrites_append, runWrites_append]
      exact ih covered _
    next short =>
      have shortPrefix := Nat.lt_of_not_ge short
      have keep : (ws.take k).take i = ws.take i := by
        rw [List.take_take, Nat.min_eq_left (Nat.le_of_lt shortPrefix)]
      suffices same : PrivateChange locals lists (runWrites ((ws.take k).take i) t) t by
        rw [keep] at same
        exact same
      cases h : ws.take k with
      | nil => exact Or.inl (by simp [runWrites])
      | cons p tail =>
        rw [h] at len shape
        cases tail with
        | nil =>
          have zero : i = 0 := by simp at len; omega
          subst i
          exact Or.inl rfl
        | cons q rest => exact listBatch.privateChange shape i

/-- A total wrapper may adapt the reply. If the two invocations agree
    on the projected receiver, its post-state laws transfer unchanged. -/
theorem sameReceiver {A B : Type} {outer : Option (S × A)} {inner : Option (S × B)}
    {a : S × A} {b : S × B} (run : outer = some a) (called : inner = some b)
    (step : outer.map Prod.fst = inner.map Prod.fst) : a.1 = b.1 := by
  rw [run, called] at step
  exact Option.some.inj step

end HaleIR
