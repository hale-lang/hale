namespace HaleWasm.Heap
open HaleCommand
open Trace (Storage inside reserve)
open HaleWord (W)

-- The wrapper is reserved before the recursive call and initialized
-- afterwards. A child therefore needs a frame on both sides.
def Keeps (lo hi : Nat) (s t : Storage) : Prop :=
  ∀ p k v, 0 < k → lo ≤ p → p+k ≤ hi → getField s p k = some v → getField t p k = some v

variable {s t u : Storage} {lo hi : Nat}

theorem Keeps.trans (a : Keeps lo hi s t) (b : Keeps lo hi t u) :
    Keeps lo hi s u :=
  fun p k v n l r h => b p k v n l r (a p k v n l r h)

theorem Keeps.narrow {l r : Nat} (h : Keeps lo hi s t) (left : lo ≤ l) (right : r ≤ hi) :
    Keeps l r s t :=
  fun p k v n a b => h p k v n (Nat.le_trans left a) (Nat.le_trans b right)

theorem disjoint (s : Storage) (p n v : Nat) (away : p+n ≤ lo ∨ hi ≤ p) :
    Keeps lo hi s {s with world := s.world.write p n v} := by
  intro a k w _ l r h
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
  · intro p k v _ a b read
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

theorem Field.keep (r : Field s lo hi p k v) (h : Keeps lo hi s t) (positive : 0 < k) :
    Field t lo hi p k v :=
  ⟨r.1,r.2.1,h p k v positive r.1 r.2.1 r.2.2⟩

theorem Stored.keep (r : Stored s lo hi fuel x p) (h : Keeps lo hi s t) :
    Stored t lo hi fuel x p := by
  induction r with
  | word a => exact .word (a.keep h (by decide))
  | ref a _ ih => exact .ref (a.keep h (by decide)) ih
  | node a b _ ih => exact .node (a.keep h (by decide)) (b.keep h (by decide)) ih

theorem Stored.word_read {w : W} (r : Stored s lo hi fuel (.word w) p) :
    getField s p 8 = some w.toNat := by
  cases r with
  | word f => exact f.2.2

theorem Stored.pointer (r : Stored s lo hi fuel (.ref x) p) :
    ∃ q, getField s p 4 = some q ∧ Stored s lo hi fuel x q := by
  cases r with
  | ref a b => exact ⟨_,a.2.2,b⟩

theorem Field.written (a : lo ≤ p) (b : p+k ≤ hi) (n : 0 < k)
    (mem : inside s p k) (bound : v < 2^(8*k)) :
    Field {s with world := s.world.write p k v} lo hi p k v := by
  refine ⟨a,b,?_⟩
  have no : ¬ p+k ≤ p := by omega
  have ok : inside {s with world := s.world.write p k v} p k = true := mem
  simp only [getField,ok]
  simp [World.write,HaleCommand.load,no,bound,guard]

theorem Field.widen {a b : Nat} (r : Field s lo hi p k v) (l : a ≤ lo) (u : hi ≤ b) :
    Field s a b p k v :=
  ⟨Nat.le_trans l r.1,Nat.le_trans r.2.1 u,r.2.2⟩

theorem Stored.widen {a b : Nat} (r : Stored s lo hi fuel x p) (l : a ≤ lo) (u : hi ≤ b) :
    Stored s a b fuel x p := by
  induction r with
  | word f => exact .word (f.widen l u)
  | ref f _ ih => exact .ref (f.widen l u) ih
  | node f g _ ih => exact .node (f.widen l u) (g.widen l u) ih

-- A pop of the active arena is allowed only when none of its blocks
-- overlaps this interval. This covers a copy into a surviving parent.
def Apart (s : Storage) (lo hi arena : Nat) : Prop :=
  ∀ b ∈ s.blocks, b.arena = arena → b.address+b.size ≤ lo ∨ hi ≤ b.address

theorem released {a q : W} (h : Trace.serve s .release [a] = some (q,t))
    (apart : Apart s lo hi a.toNat) : Keeps lo hi s t := by
  simp [Trace.serve,guard] at h
  split at h <;> simp_all [failure]
  obtain ⟨rfl,rfl⟩ := h
  intro p k v pos l r read
  have mem : inside s p k = true := by
    by_cases yes : inside s p k = true
    · exact yes
    simp [getField,guard,failure,yes] at read
  have kept : inside {s with live := s.live.tail} p k = true := by
    have live := mem
    simp [inside] at live ⊢
    obtain ⟨b,has,⟨ok,left⟩,right⟩ := live
    refine ⟨b,has,⟨?_,left⟩,right⟩
    have other : b.arena ≠ a.toNat := by
      intro eq
      have miss := apart b has eq
      omega
    cases hl : s.live with
    | nil => simp [hl] at ok
    | cons z zs => simp_all
  simp only [getField,mem,kept] at read ⊢
  exact read

end HaleWasm.Heap

namespace HaleWasm.Heap
open Trace (Storage reserve)

-- A helper may reserve space, fill in its wrapper after constructing
-- a child or dispose of a separate scratch arena.
inductive Outside (lo hi : Nat) : Storage → Storage → Prop
  | same {s} : Outside lo hi s s
  | alloc {s t u a n k q} : Outside lo hi s t → reserve t a n k = some (q,u) →
      Outside lo hi s u
  | release {s t u a q} : Outside lo hi s t → Trace.serve t .release [a] = some (q,u) →
      Apart t lo hi a.toNat → Outside lo hi s u
  | write {s t p n v} : Outside lo hi s t → (p+n ≤ lo ∨ hi ≤ p) →
      Outside lo hi s {t with world := t.world.write p n v}

theorem Outside.keeps {lo hi : Nat} {s t : Storage} (h : Outside lo hi s t) :
    Keeps lo hi s t := by
  induction h with
  | same => exact fun _ _ _ _ _ _ read => read
  | alloc _ alloc ih => exact ih.trans (allocated alloc).1
  | release _ ok sep ih => exact ih.trans (released ok sep)
  | write _ away ih => exact ih.trans (disjoint _ _ _ _ away)

end HaleWasm.Heap

namespace HaleWasm.Heap
open Trace (Storage inside)

def Bounded (s : Storage) : Prop := ∀ b ∈ s.blocks, b.address + b.size ≤ s.next

theorem field_of_read {s : Storage} (bound : Bounded s) {p k v : Nat}
    (read : getField s p k = some v) : Field s 0 s.next p k v := by
  have ok : inside s p k = true := by
    by_cases yes : inside s p k = true
    · exact yes
    simp [getField,guard,failure,yes] at read
  simp [inside] at ok
  obtain ⟨b,has,_,end_⟩ := ok
  exact ⟨Nat.zero_le _,Nat.le_trans end_ (bound b has),read⟩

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
