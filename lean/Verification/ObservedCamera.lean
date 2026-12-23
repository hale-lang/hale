/- Population-level results for the numbers decoded from successful
   ordered host recordings. No separate numeric observation is assumed. -/
namespace HaleIR.Sampling.Recording

open Host Visibility Visibility.Orthographic Marginal

variable {k cap f : Nat} {d : Sweep k} {spec : Body k} {c : Camera}
variable {β σ ε : Type} {seeds : Population β} {gen : β → Tape} {h : Driver σ ε} {start : β → σ}

def picture (d : Sweep k) (f : Nat) (gen : β → Tape)
    (h : Driver σ ε) (start : β → σ) (s : β) : Position → Option Rat :=
  decode d.prefixLines d.rows d.draws f (record d h (start s) f (gen s))

/-- The entire seed population must finish. This rules out conditioning
    an error estimate on the subset of runs that happened to succeed. -/
def Complete (d : Sweep k) (f : Nat) (seeds : Population β) (gen : β → Tape)
    (h : Driver σ ε) (start : β → σ) : Prop :=
  ∀ s ∈ seeds.values, delivered (record d h (start s) f (gen s))

theorem complete_read (frames : Recording.Certified d)
    (law : Law d f seeds gen) (ok : Complete d f seeds gen h start) (pos : 0 < f)
    {s : β} (hs : s ∈ seeds.values) {p : Position} (hp : p ∈ d.rows) :
    picture d f gen h start s p = some (Marginal.normalized d f gen s p) := by
  have fit : Fits d f (gen s) := by
    intro a ha
    obtain ⟨len, mem⟩ := valid (law a ha) hs
    exact ⟨len, fun r hr => List.mem_range.mp (mem r hr)⟩
  exact frames.exact hp pos fit (ok s hs)

theorem observed_risk (layout : Layout c d cap) (frames : Recording.Certified d)
    (law : Law d f seeds gen) (ok : Complete d f seeds gen h start) (pos : 0 < f)
    (cost : Rat → Rat) :
    risk c seeds (read (picture d f gen h start)) cost =
      risk c seeds (Marginal.normalized d f gen) cost := by
  unfold risk mean
  apply congrArg (· / _)
  apply total_eq
  intro s hs
  apply total_eq
  intro p hp
  rw [layout.1] at hp
  simp only [Marginal.read, complete_read frames law ok pos hs hp, Option.getD_some]

def Converges (c : Camera) (d : Sweep k) : Prop :=
  ∀ {β σ ε : Type} {pop : Nat → Population β} {gen : Nat → β → Tape}
    {driver : Nat → Driver σ ε} {initial : Nat → β → σ},
    (∀ f, 0 < f → Law d f (pop f) (gen f)) →
    (∀ f, 0 < f → Complete d f (pop f) (gen f) (driver f) (initial f)) →
    Vanishes fun f => risk c (pop f)
      (read (picture d f (gen f) (driver f) (initial f))) Rat.abs

/-- An always-accepting model driver witnesses that a full population
    can finish. A concrete host still owes its own delivery argument. -/
def accept : Driver Unit Empty := fun _ _ => .ok (fun _ => ())

theorem finishes : Complete d f seeds gen accept (fun _ => ()) := by
  have success (es : List Event) : (Host.run accept () es).failure = none := by
    induction es with
    | nil => rfl
    | cons e es ih => exact ih
  intro s _
  generalize gen s = t
  induction f generalizing t with
  | zero => rfl
  | succ n ih =>
    simp only [record, success, Option.isSome_none, Bool.false_eq_true, ite_false,
      delivered, List.all_cons, Option.isNone_none, Bool.true_and]
    exact ih _

structure Image (c : Camera) (d : Sweep k) (spec : Body k) : Prop where
  substitute : ∀ {m j} {b : Sweep m} {reference : Body m},
    Orthographic.Certified c b reference j → d.prefixLines = b.prefixLines →
    d.draws = b.draws → Recording.Equivalent d b
  witness : ∀ n, Law d n (shared d n) (fun xs _ => xs) ∧
    Complete d n (shared d n) (fun xs _ => xs) accept (fun _ => ())
  present : ∀ {β σ ε : Type} {seeds : Population β} {gen hstart} {host : Driver σ ε} {n},
    Law d n seeds gen → Complete d n seeds gen host hstart → 0 < n →
    ∀ s ∈ seeds.values, ∀ p ∈ d.rows, picture d n gen host hstart s p =
      some (Marginal.normalized d n gen s p)
  observed : ∀ {β σ ε : Type} {seeds : Population β} {gen hstart} {host : Driver σ ε} {n},
    Law d n seeds gen → Complete d n seeds gen host hstart → 0 < n →
    Reads c seeds gen (picture d n gen host hstart) 0
  unbiased : ∀ {β σ ε : Type} {seeds : Population β} {gen hstart} {host : Driver σ ε} {n},
    Law d n seeds gen → Complete d n seeds gen host hstart → 0 < n →
    ∀ p ∈ d.rows, mean seeds (fun s => read (picture d n gen host hstart) s p) = c.target p
  error : ∀ {β σ ε : Type} {seeds : Population β} {gen hstart} {host : Driver σ ε} {n},
    Law d n seeds gen → Complete d n seeds gen host hstart → 0 < n →
    risk c seeds (read (picture d n gen host hstart)) (fun x => x*x) = d.squared spec n
  converges : Converges c d

theorem image (frames : Recording.Certified d) (cam : Orthographic.Certified c d spec cap)
    (transfer : Marginal.Transfer c d spec) : Image c d spec := by
  constructor
  · intro m j b reference right header count
    have eq := transfer.substitute right header count
    exact frames.substitute header eq.order count eq.domain eq.output
  · exact fun n => ⟨transfer.witness n, finishes⟩
  · intro β σ ε seeds gen start host n law ok pos s hs p hp
    exact complete_read frames law ok pos hs hp
  · intro β σ ε seeds gen start host n law ok pos
    refine ⟨Rat.le_refl, spatial cam.layout, ?_⟩
    intro s hs p hp
    have atRay := transfer.signalAt law hs hp
    rw [cam.layout.1] at hp
    rw [complete_read frames law ok pos hs hp, atRay]
    simp [accepts, Rat.sub_self, Rat.abs_zero]
  · intro β σ ε seeds gen start host n law ok pos p hp
    rw [← transfer.unbiased law pos p hp]
    unfold mean
    apply congrArg (· / _)
    apply total_eq
    intro s hs
    simp only [Marginal.read, complete_read frames law ok pos hs hp, Option.getD_some]
  · intro β σ ε seeds gen start host n law ok pos
    rw [observed_risk cam.layout frames law ok pos]
    exact transfer.error law
  · intro β σ ε pop gen driver initial law ok tolerance positive
    obtain ⟨b, small⟩ := cam.converges tolerance positive
    refine ⟨b + 1, ?_⟩
    intro n hn
    have pos : 0 < n := by omega
    dsimp only
    rw [observed_risk cam.layout frames (law n pos) (ok n pos) pos,
      exact_risk cam.layout (law n pos)]
    exact small n (by omega)

end HaleIR.Sampling.Recording
