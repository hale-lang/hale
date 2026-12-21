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
end HaleMemory
