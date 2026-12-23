namespace HaleWasm.Heap
open HaleCommand
open Trace (Storage inside reserve)
open HaleWord (W)

-- The wrapper is reserved before the recursive call and initialized
-- afterwards. A child therefore needs a frame on both sides.
def Keeps (lo hi : Nat) (s t : Storage) : Prop :=
  ∀ p k v, lo ≤ p → p+k ≤ hi → getField s p k = some v → getField t p k = some v

variable {s t u : Storage} {lo hi : Nat}

theorem Keeps.trans (a : Keeps lo hi s t) (b : Keeps lo hi t u) :
    Keeps lo hi s u :=
  fun p k v l r h => b p k v l r (a p k v l r h)

theorem Keeps.narrow {l r : Nat} (h : Keeps lo hi s t) (left : lo ≤ l) (right : r ≤ hi) :
    Keeps l r s t :=
  fun p k v a b => h p k v (Nat.le_trans left a) (Nat.le_trans b right)

theorem disjoint (s : Storage) (p n v : Nat) (away : p+n ≤ lo ∨ hi ≤ p) :
    Keeps lo hi s {s with world := s.world.write p n v} := by
  intro a k w l r h
  have apart : a+k ≤ p ∨ p+n ≤ a := by omega
  have skip : HaleCommand.load a k (s.world.write p n v).memory =
      HaleCommand.load a k s.world.memory := by
    rcases apart with h|h <;> simp [World.write,HaleCommand.load,h]
  unfold getField at *
  rw [skip]
  exact h

theorem allocated {arena n align : Nat} {q : W} (h : reserve s arena n align = some (q,t)) :
    Keeps lo hi s t ∧ q.toNat = s.next ∧ s.next+n ≤ t.next ∧ t.next ≤ 2^32 ∧
      t.live = s.live ∧ t.caller = s.caller := by
  simp [reserve,guard] at h
  split at h <;> simp_all [failure]
  split at h <;> simp_all
  obtain ⟨rfl,rfl⟩ := h
  refine ⟨?_,?_,?_,by assumption,rfl,rfl⟩
  · intro p k v a b read
    have mem : inside s p k = true := by
      by_cases h : inside s p k = true
      · exact h
      simp [getField,guard,failure,h] at read
    simp only [getField,mem] at read
    unfold inside at mem
    simp only [getField,inside,List.any_cons,mem,Bool.or_true]
    exact read
  · rw [BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]
  · dsimp
    omega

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

variable {fuel p k v : Nat} {x : Image}

theorem Field.keep (r : Field s lo hi p k v) (h : Keeps lo hi s t) :
    Field t lo hi p k v :=
  ⟨r.1,r.2.1,h p k v r.1 r.2.1 r.2.2⟩

theorem Stored.keep (r : Stored s lo hi fuel x p) (h : Keeps lo hi s t) :
    Stored t lo hi fuel x p := by
  induction r with
  | word a => exact .word (a.keep h)
  | ref a _ ih => exact .ref (a.keep h) ih
  | node a b _ ih => exact .node (a.keep h) (b.keep h) ih

theorem Stored.word_read {w : W} (r : Stored s lo hi fuel (.word w) p) :
    getField s p 8 = some w.toNat := by
  cases r with
  | word f => exact f.2.2

theorem Stored.pointer (r : Stored s lo hi fuel (.ref x) p) :
    ∃ q, getField s p 4 = some q ∧ Stored s lo hi fuel x q := by
  cases r with
  | ref a b => exact ⟨_,a.2.2,b⟩

end HaleWasm.Heap

namespace HaleWasm.Heap
open Trace (Storage reserve)
open HaleWord (W)

-- A helper may reserve space or backpatch its own wrapper after
-- constructing the payload. This relation includes neither deallocation
-- nor a store anywhere in the protected input interval.
inductive Outside (lo hi : Nat) : Storage → Storage → Prop
  | same {s} : Outside lo hi s s
  | alloc {s t u a n k q} : Outside lo hi s t → reserve t a n k = some (q,u) →
      Outside lo hi s u
  | write {s t p n v} : Outside lo hi s t → (p+n ≤ lo ∨ hi ≤ p) →
      Outside lo hi s {t with world := t.world.write p n v}

theorem Outside.keeps {lo hi : Nat} {s t : Storage} (h : Outside lo hi s t) :
    Keeps lo hi s t := by
  induction h with
  | same => exact fun _ _ _ _ _ read => read
  | alloc _ alloc ih => exact ih.trans (allocated alloc).1
  | write _ away ih => exact ih.trans (disjoint _ _ _ _ away)

end HaleWasm.Heap
