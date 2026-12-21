/- Byte-addressed little-endian memory shared by the target projections.
   A field is a half-open interval. Adjacent fields may have different
   widths, with arbitrary alignment padding and an unmodeled suffix. -/
namespace HaleMemory
abbrev Bytes := Nat → BitVec 8
structure Span where
  start : Nat
  size : Nat
  deriving DecidableEq, Repr

def Span.stop (a : Span) := a.start + a.size
def Span.disjoint (a b : Span) := a.stop ≤ b.start ∨ b.stop ≤ a.start
def Span.inside (a b : Span) := b.start ≤ a.start ∧ a.stop ≤ b.stop
def Span.contains (a : Span) (p : Nat) := a.start ≤ p ∧ p < a.stop
instance (a : Span) (p : Nat) : Decidable (a.contains p) := by
  unfold Span.contains
  infer_instance

def replace (m : Bytes) (a : Span) (v : Bytes) : Bytes :=
  fun p => if a.contains p then v (p - a.start) else m p

theorem outside {a : Span} {p : Nat} (h : ¬a.contains p) (m v : Bytes) :
    replace m a v p = m p := by simp [replace,h]

theorem commute {a b : Span} (d : a.disjoint b) (m v w : Bytes) :
    replace (replace m a v) b w = replace (replace m b w) a v := by
  funext p
  unfold replace
  unfold Span.disjoint Span.stop at d
  unfold Span.contains Span.stop
  grind

def readLE (m : Bytes) (p : Nat) : Nat → Nat
  | 0 => 0
  | k+1 => (m p).toNat + 256 * readLE m (p+1) k

theorem readFrame {a b : Span} (d : a.disjoint b) (m v : Bytes) :
    readLE (replace m b v) a.start a.size = readLE m a.start a.size := by
  obtain ⟨p,n⟩ := a
  induction n generalizing p with
  | zero => rfl
  | succ n ih =>
    change readLE _ p (n+1) = readLE _ p (n+1)
    simp only [readLE]
    simp only [Span.disjoint, Span.stop] at d
    have h : ¬b.contains p := by unfold Span.contains Span.stop; omega
    have tail := ih (p+1) (by simp only [Span.disjoint, Span.stop]; omega)
    rw [outside h]
    exact congrArg (fun r => (m p).toNat + 256*r) tail

/-- This profile decodes one zero-extending field load followed by return.
    The representation invariant ranges over arbitrary heap contents,
    including all states after earlier stores. -/
def readField (code : Option Span) (m : Bytes) (base : Nat) : Option Nat := do
  let a ← code
  return (BitVec.ofNat (8*a.size) (readLE m (base+a.start) a.size)).toNat

def valid (bits header off size : Nat) : Bool :=
  (bits == 32 || bits == 64) && header == bits/8 && [1,2,4,8].contains size &&
    off ≥ header && off%size == 0 && off+size ≤ 2^bits

def range (bits off size : Nat) (minimum : Int) (code : Option Span) : Prop :=
  code = some ⟨off,size⟩ ∧ valid bits (bits/8) off size = true ∧
  ∀ (m : Bytes) (base capacity : Nat), base ≠ 0 → base%8 = 0 →
    off+size ≤ capacity → base+capacity ≤ 2^bits →
    ∃ value : BitVec (8*size), readField code m base = some value.toNat ∧
      minimum ≤ (value.toNat : Int) ∧
      ∀ (b : Span) (v : Bytes), (Span.mk (base+off) size).disjoint b →
        readField code (replace m b v) base = some value.toNat

theorem checked {bits off size : Nat} {minimum : Int} {code : Option Span}
    (dec : code = some ⟨off,size⟩) (ok : valid bits (bits/8) off size = true)
    (bound : ∀ value : BitVec (8*size), minimum ≤ (value.toNat : Int)) :
    range bits off size minimum code := by
  subst code
  refine ⟨rfl,ok,?_⟩
  intro m base capacity _ _ _ _
  refine ⟨BitVec.ofNat (8*size) (readLE m (base+off) size), rfl, bound _, ?_⟩
  intro b v d
  have h := readFrame d m v
  change readLE (replace m b v) (base+off) size = readLE m (base+off) size at h
  simp [readField,h]
end HaleMemory

namespace HaleMemory
/-- AAPCS64 unsigned immediate scaled load from X0 to X0 or W0. -/
def armField : List Nat → Option Span
  | a::b::c::d::0xc0::0x03::0x5f::0xd6::_ => do
    let w := a + 256*b + 65536*c + 16777216*d
    guard (w &&& 0x3fc003ff == 0x39400000)
    let n := 2 ^ (w >>> 30)
    return ⟨((w >>> 10) % 4096)*n,n⟩
  | _ => none

private def displacement (size : Nat) : List Nat → Option Span
  | 0x47::d::0xc3::_ => do
    guard (d < 128)
    return ⟨d,size⟩
  | 0x87::a::b::c::d::0xc3::_ => do
    guard (d < 128)
    return ⟨a+256*b+65536*c+16777216*d,size⟩
  | _ => none

/-- System V load through RDI into RAX, including the zero extension
    of a write to the 32-bit destination. -/
def sysField : List Nat → Option Span
  | 0x48::0x8b::xs => displacement 8 xs
  | 0x8b::xs => displacement 4 xs
  | 0x0f::0xb7::xs => displacement 2 xs
  | 0x0f::0xb6::xs => displacement 1 xs
  | _ => none
end HaleMemory
