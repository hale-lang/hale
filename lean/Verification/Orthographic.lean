/- Finite orthographic images. A candidate describes a regular subpixel
   grid and a list of solids. Its geometry and target intensities have no
   dependency on the implementation or the projected reference. -/
namespace HaleIR.Sampling.Visibility

deriving instance DecidableEq for Layer
deriving instance DecidableEq for Choices

namespace Orthographic

structure Ball where
  center : List Int
  squaredRadius : Nat
  closed : Bool
  value : Int

structure Camera where
  axes : List Nat
  steps : List Nat
  objects : List Ball
  background : Int
  halfWidth : Nat

def Camera.offsets (c : Camera) := positions c.steps

def Camera.origin (c : Camera) (p : Position) (r : Nat) : List Int :=
  (List.zipWith (· + ·) (List.zipWith (· * ·) p c.steps) (c.offsets.getD r [])).map Int.ofNat

def squaredDistance (x y : List Int) : Int :=
  (List.zipWith (fun a b => (a - b) * (a - b)) x y).sum

def Ball.crossSection (b : Ball) (x : List Int) : Layer :=
  ⟨(b.squaredRadius : Int) - squaredDistance x b.center, b.closed, b.value⟩

def Camera.ray (c : Camera) (p : Position) (r : Nat) : Choices :=
  ⟨c.objects.map (fun b => b.crossSection (c.origin p r)), c.background⟩

def Camera.signal (c : Camera) (p : Position) (r : Nat) : Rat :=
  (c.ray p r).result

def Camera.target (c : Camera) (p : Position) : Rat :=
  average (c.signal p) (List.range c.offsets.length)

/-- Every image has a spatial axis and a positive extent on each axis.
    A universal obligation over an empty grid cannot certify an image. -/
abbrev Camera.Spatial (c : Camera) : Prop :=
  c.axes ≠ [] ∧ ∀ n ∈ c.axes, 0 < n

theorem origin_mem {axes : List Nat} (positive : ∀ n ∈ axes, 0 < n) :
    List.replicate axes.length 0 ∈ positions axes := by
  induction axes with
  | nil => simp [positions]
  | cons x xs ih =>
    rw [positions, List.length_cons, List.replicate_succ, List.mem_flatMap]
    exact ⟨0, List.mem_range.mpr (positive x (by simp)),
      List.mem_map.mpr ⟨_, ih (fun n h => positive n (by simp [h])), rfl⟩⟩

def Camera.matches (c : Camera) (header : List String) (t : Tape)
    (out : Option (List String)) : Prop :=
  c.Spatial ∧ out = some (header ++ (positions c.axes).map fun p =>
    toString (((t p).map fun r => (c.ray p r).result).sum))

def Camera.AtFront (c : Camera) (p : Position) (r : Nat) : Prop :=
  let a := c.ray p r
  Depth.Front a.layers (Depth.centers c.halfWidth) a.visible

variable {k : Nat} {d : Sweep k} {spec : Body k} {c : Camera} {cap : Nat}

abbrev Layout (c : Camera) (d : Sweep k) (cap : Nat) : Prop :=
  c.axes = d.axes ∧ c.steps.length = c.axes.length ∧ (∀ n ∈ c.steps, 0 < n) ∧
    c.offsets.length = d.domain ∧ cap ≤ c.halfWidth * c.halfWidth ∧
    (∀ b ∈ c.objects, b.center.length = c.axes.length ∧
      b.squaredRadius ≤ c.halfWidth * c.halfWidth) ∧ c.Spatial

theorem spatial (layout : Layout c d cap) : c.Spatial := layout.2.2.2.2.2.2

/-- All layers and the background must agree, including occluded layers. -/
def check (c : Camera) (d : Sweep k) (spec : Body k) : Bool :=
  d.rows.all fun p => d.population.values.all fun r =>
    decide (scene d spec p r = some (c.ray p r))

def Rays (c : Camera) (d : Sweep k) (spec : Body k) : Prop :=
  ∀ p ∈ d.rows, ∀ r ∈ d.population.values, c.AtFront p r ∧
    scene d spec p r = some (c.ray p r) ∧ (c.ray p r).result = (d.source spec p r).toInt

theorem rays (depth : Depth.Traced d spec cap) (layout : Layout c d cap)
    (tested : check c d spec = true) : Rays c d spec := by
  intro p hp r hr
  have agree : scene d spec p r = some (c.ray p r) :=
    of_decide_eq_true (List.all_eq_true.mp (List.all_eq_true.mp tested p hp) r hr)
  have enough : (cap : Rat) ≤ (c.halfWidth : Rat) * c.halfWidth := by
    rw [← Rat.natCast_mul]
    exact Rat.natCast_le_natCast.mpr layout.2.2.2.2.1
  obtain ⟨a, eq, front, result⟩ := depth.equalSpacing
    (Rat.natCast_nonneg (a := c.halfWidth)) enough p hp r hr
  rw [agree] at eq
  cases eq
  exact ⟨front, agree, result⟩

theorem total_eq {α : Type} (xs : List α) {s t : α → Rat}
    (h : ∀ x ∈ xs, s x = t x) : total s xs = total t xs :=
  Rat.le_antisymm (total_mono fun x hx => by rw [h x hx]; exact Rat.le_refl)
    (total_mono fun x hx => by rw [h x hx]; exact Rat.le_refl)

theorem target_eq (ok : Rays c d spec) (layout : Layout c d cap)
    {p : Position} (hp : p ∈ d.rows) : c.target p = mean d.population (d.target spec p) := by
  unfold Camera.target average mean
  rw [layout.2.2.2.1]
  change total (c.signal p) d.population.values / _ = _
  rw [total_eq d.population.values (s := c.signal p) (t := d.target spec p)
    (fun r hr => by unfold Camera.signal; rw [(ok p hp r hr).2.2]; rfl)]
  rfl

theorem commands (ok : Rays c d spec) (layout : Layout c d cap) (run : Rendered d spec)
    {t : Tape} (valid : d.valid t) : c.matches d.prefixLines t (some (d.output t)) := by
  refine ⟨spatial layout, ?_⟩
  rw [layout.1]
  unfold Sweep.output Sweep.lines
  congr 2
  apply List.map_congr_left
  intro p hp
  dsimp only
  rw [run.pixel p (t p) (valid p hp).1]
  apply congrArg toString
  have all : ∀ r ∈ t p, r ∈ d.population.values :=
    fun r hr => List.mem_range.mpr ((valid p hp).2 r hr)
  generalize t p = xs at all ⊢
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [amount, List.map_cons, List.sum_cons, (ok p hp x (all x (by simp))).2.2,
      ih (fun r hr => all r (by simp [hr]))]

/-- The population describes the random input law. The target uses
    the inferred geometry alone, including unseen background rays. -/
def Camera.absolute (c : Camera) (base : Population Nat) (n : Nat)
    (view : Position → List Nat → Rat) : Rat :=
  total (fun p => iid base n (fun xs => (view p xs - c.target p).abs)) (positions c.axes)

def Camera.squared (c : Camera) (base : Population Nat) (n : Nat)
    (view : Position → List Nat → Rat) : Rat :=
  total (fun p => iid base n (fun xs =>
    (view p xs - c.target p) * (view p xs - c.target p))) (positions c.axes)

def Camera.Allowed (c : Camera) (base : Population Nat) (n : Nat)
    (view : Position → List Nat → Option Rat) (δ : Rat) : Prop :=
  c.Spatial ∧ WithinImage (positions c.axes) base (fun p => average (c.signal p)) view n δ

theorem allowed (ok : Rays c d spec) (layout : Layout c d cap) {n : Nat}
    {view : Position → List Nat → Option Rat} {δ : Rat} :
    c.Allowed d.population n view δ ↔
    WithinImage d.rows d.population (fun p => average (d.target spec p)) view n δ := by
  rw [Camera.Allowed, and_iff_right (spatial layout), layout.1]
  have close (p) (hp : p ∈ d.rows) (xs) (mem : ∀ r ∈ xs, r ∈ d.population.values) :
      average (c.signal p) xs = average (d.target spec p) xs := by
    unfold average
    rw [total_eq xs (s := c.signal p) (t := d.target spec p) (fun r hr => by
      unfold Camera.signal
      rw [(ok p hp r (mem r hr)).2.2]
      rfl)]
  constructor <;> intro h <;> refine ⟨h.1, ?_⟩ <;> intro p hp <;> refine ⟨h.1, ?_⟩ <;>
    intro i xs len mem <;>
    obtain ⟨y, out, err⟩ := (h.2 p hp).2 i xs len mem <;>
    exact ⟨y, out, by simpa only [close p hp xs mem] using err⟩

theorem absolute_eq (ok : Rays c d spec) (layout : Layout c d cap)
    (n : Nat) (view : Position → List Nat → Rat) :
    c.absolute d.population n view =
      total (fun p => iid d.population n (fun xs =>
        (view p xs - mean d.population (d.target spec p)).abs)) d.rows := by
  unfold Camera.absolute
  rw [layout.1]
  apply total_eq
  intro p hp
  rw [target_eq ok layout hp]

def Consistent (c : Camera) (d : Sweep k) : Prop :=
  ∀ {view : Frames} {tolerance : Nat → Rat},
    (∀ f, 0 < f → c.Allowed d.population (f * d.draws) (view f) (tolerance f)) →
    Vanishes tolerance →
    Vanishes fun f => c.absolute d.population (f * d.draws) (fun p xs => (view f p xs).getD 0)

structure Certified (c : Camera) (d : Sweep k) (spec : Body k) (cap : Nat) : Prop where
  layout : Layout c d cap
  intersections : Rays c d spec
  output : ∀ t, d.valid t → c.matches d.prefixLines t (some (d.output t))
  unbiased : ∀ p ∈ d.rows, ∀ f, 0 < f →
    iid d.population (f * d.draws) (d.normalized p f) = c.target p
  error : ∀ f, c.squared d.population (f * d.draws) (fun p => d.normalized p f) =
    d.squared spec f
  converges : Vanishes fun f =>
    c.absolute d.population (f * d.draws) (fun p => d.normalized p f)
  observed : ∀ {n view δ}, c.Allowed d.population n view δ ↔
    WithinImage d.rows d.population (fun p => average (d.target spec p)) view n δ
  approximate : Consistent c d

theorem certify {summary : Counts} (rendered : Rendered d spec)
    (visible : Visibility.Certified d spec summary) (depth : Depth.Traced d spec cap)
    (layout : Layout c d cap) (tested : check c d spec = true) : Certified c d spec cap := by
  have ok := rays depth layout tested
  refine ⟨layout, ok, fun _ h => commands ok layout rendered h, ?_, ?_, ?_,
    allowed ok layout, ?_⟩
  · intro p hp f pos
    rw [target_eq ok layout hp, rendered.unbiased f pos p]
  · intro f
    unfold Camera.squared Sweep.squared
    rw [layout.1]
    apply total_eq
    intro p hp
    dsimp only
    rw [target_eq ok layout hp]
    rfl
  · intro ε pos
    obtain ⟨n, limit⟩ := rendered.converges ε pos
    refine ⟨n, ?_⟩
    intro f hf
    dsimp only
    rw [absolute_eq ok layout]
    exact (limit f hf).2
  · intro view tolerance near tight ε pos
    obtain ⟨n, limit⟩ := visible.converges (view := view)
      (fun f hf => (allowed ok layout).mp (near f hf)) tight ε pos
    refine ⟨n, ?_⟩
    intro f hf
    dsimp only
    rw [absolute_eq ok layout]
    exact limit f hf

end Orthographic
end HaleIR.Sampling.Visibility
