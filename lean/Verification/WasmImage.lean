namespace HaleWasm.Heap
open HaleCommand
open Trace (Storage inside)
open HaleWord (W)

-- The proof uses the source family's constructor index and list of
-- field images. Only the selected fields of its payload are readable.
inductive Image where
  | word (v : W)
  | ref (value : Image)
  | node (tag : Nat) (fields : List Image)

def Field (s : Storage) (lo hi p k v : Nat) : Prop :=
  lo ≤ p ∧ p+k ≤ hi ∧ getField s p k = some v

inductive Stored (s : Storage) (lo hi : Nat) : Nat → Image → Nat → Prop
  | word {fuel v p} : Field s lo hi p 8 v.toNat → Stored s lo hi fuel (.word v) p
  | ref {fuel x p q} : Field s lo hi p 4 q → Stored s lo hi fuel x q →
      Stored s lo hi fuel (.ref x) p
  | node {fuel p q tag fields} : Field s lo hi p 4 q → Field s lo hi q 4 tag →
      (∀ j child, fields[j]? = some child → Stored s lo hi fuel child (q+4+8*j)) →
      Stored s lo hi (fuel+1) (.node tag fields) p

variable {s : Storage} {lo hi : Nat} {fuel p k v : Nat} {x : Image}

theorem Stored.word_read {w : W} (r : Stored s lo hi fuel (.word w) p) :
    getField s p 8 = some w.toNat := by
  cases r with
  | word f => exact f.2.2

theorem Stored.pointer (r : Stored s lo hi fuel (.ref x) p) :
    ∃ q, getField s p 4 = some q ∧ Stored s lo hi fuel x q := by
  cases r with
  | ref a b => exact ⟨_,a.2.2,b⟩

theorem field_of_read {s : Storage} {p k v : Nat}
    (read : getField s p k = some v) : Field s 0 s.next p k v := by
  have h : p+k ≤ s.next := by
    by_cases yes : p+k ≤ s.next
    · exact yes
    simp [getField,guard,failure,yes] at read
  exact ⟨Nat.zero_le _,h,read⟩

theorem value_of_read {s : Storage} {p v : Nat} (read : getField s p 8 = some v) :
    (BitVec.ofNat 64 v).toNat = v := by
  unfold getField at read
  simp [guard] at read
  split at read <;> simp_all [failure]
  cases h : HaleCommand.load p 8 s.world.memory with
  | none => simp [h] at read
  | some w =>
    rw [h] at read
    simp only [Option.bind_some] at read
    split at read <;> simp_all
end HaleWasm.Heap
