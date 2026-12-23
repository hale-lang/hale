/- A typed store is either a change at a visible boundary or a private
   assignment. The observation can keep the old receiver on rejection.
   Each matching table update must preserve the same reachable states. -/
namespace HaleIR

variable {n : Nat} {S : Type}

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

end HaleIR
