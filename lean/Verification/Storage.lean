/- External views of a receiver share one little-endian byte heap.
   Offsets are in source order and can have gaps or run backwards. -/
namespace HaleMemory

def octets (x : Nat) : Bytes
  | 0 => BitVec.ofNat 8 x
  | i+1 => octets (x/256) i

theorem readBytes {m : Bytes} {p n x : Nat}
    (contents : ∀ i < n, m (p+i) = octets x i) : readLE m p n = x % 256^n := by
  induction n generalizing p x with
  | zero => simp [readLE,Nat.mod_one]
  | succ n ih =>
    have first : m p = BitVec.ofNat 8 x := contents 0 (by omega)
    have tail : ∀ i < n, m (p+1+i) = octets (x/256) i := by
      intro i hi
      rw [show p+1+i = p+(i+1) by omega]
      exact contents (i+1) (by omega)
    rw [readLE,first,ih tail,Nat.pow_succ',Nat.mod_mul]
    rfl

theorem readWritten (m : Bytes) (p n x : Nat) :
    readLE (replace m ⟨p,n⟩ (octets x)) p n = x % 256^n := by
  apply readBytes
  intro i hi
  have h : (Span.mk p n).contains (p+i) := by
    simp only [Span.contains,Span.stop]; omega
  simp [replace,h]

def cell (base off : Nat) : Span := ⟨base+off,8⟩

def distinct (offs : List Nat) : Prop :=
  offs.Pairwise fun a b => a+8 ≤ b ∨ b+8 ≤ a

instance (offs : List Nat) : Decidable (distinct offs) := by
  unfold distinct
  infer_instance

def apart (base : Nat) (offs : List Nat) (b : Span) :=
  ∀ o ∈ offs, b.disjoint (cell base o)

def gather (m : Bytes) (base : Nat) (offs : List Nat) : List (BitVec 64) :=
  offs.map fun o => BitVec.ofNat 64 (readLE m (base+o) 8)

/-- Commit the final values after forwarding intermediate stores in the
    decoder. Every byte outside these spans keeps its previous value. -/
def scatter (m : Bytes) (base : Nat) : List Nat → List (BitVec 64) → Bytes
  | o :: os, w :: ws => replace (scatter m base os ws) (cell base o) (octets w.toNat)
  | _,_ => m

theorem gather_frame {base offs b} (h : apart base offs b) (m v : Bytes) :
    gather (replace m b v) base offs = gather m base offs := by
  apply List.map_congr_left
  intro o mem
  have d := (h o mem).symm
  exact congrArg (BitVec.ofNat 64) (readFrame d m v)

theorem gather_scatter {base offs ws} (layout : distinct offs) (n : ws.length = offs.length)
    (m : Bytes) : gather (scatter m base offs ws) base offs = ws := by
  induction offs generalizing ws with
  | nil => simp at n; subst ws; rfl
  | cons o os ih =>
    cases ws with
    | nil => contradiction
    | cons w ws =>
      have ⟨disj,rest⟩ := List.pairwise_cons.mp layout
      have free : apart base os (cell base o) := by
        intro j hj
        have d := disj j hj
        simp only [cell,Span.disjoint,Span.stop]
        omega
      rw [scatter]
      change BitVec.ofNat 64 (readLE (replace _ ⟨base+o,8⟩ _) (base+o) 8) :: gather _ _ _ = _
      rw [readWritten,gather_frame free,ih rest (by simpa using n)]
      have small : w.toNat < 256^8 := w.isLt
      rw [Nat.mod_eq_of_lt small, BitVec.ofNat_toNat, BitVec.setWidth_eq]

theorem read_scatter {base offs b} (h : apart base offs b) (m : Bytes) (ws : List (BitVec 64)) :
    readLE (scatter m base offs ws) b.start b.size = readLE m b.start b.size := by
  induction offs generalizing ws with
  | nil => rfl
  | cons o os ih =>
    cases ws with
    | nil => rfl
    | cons w ws =>
      rw [scatter,readFrame (h o (by simp))]
      exact ih (fun j hj => h j (by simp [hj])) ws

theorem scatter_frame {base offs b} (h : apart base offs b) (m v : Bytes) (ws : List (BitVec 64)) :
    scatter (replace m b v) base offs ws = replace (scatter m base offs ws) b v := by
  induction offs generalizing ws with
  | nil => rfl
  | cons o os ih =>
    cases ws with
    | nil => rfl
    | cons w ws =>
      rw [scatter,scatter,ih (fun j hj => h j (by simp [hj])),commute (h o (by simp))]

/-- Two commits can use different layouts and bases. The premise is
    separation of the actual field spans, not distinct object identities. -/
def separate (base : Nat) (offs : List Nat) (other : Nat) (fields : List Nat) :=
  ∀ o ∈ fields, apart base offs (cell other o)

theorem scatter_commute {base offs other fields} (h : separate base offs other fields)
    (m : Bytes) (ws vs : List (BitVec 64)) :
    scatter (scatter m other fields vs) base offs ws =
      scatter (scatter m base offs ws) other fields vs := by
  induction fields generalizing vs with
  | nil => rfl
  | cons o os ih =>
    cases vs with
    | nil => rfl
    | cons v vs =>
      rw [scatter,scatter_frame (h o (by simp)),ih (fun j hj => h j (by simp [hj])),scatter]

end HaleMemory
