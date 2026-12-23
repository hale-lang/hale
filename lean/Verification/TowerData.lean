import Tower

/-! Direct-call towers encoded by source and target identities and layer deltas.

The compiler replay must compare the complete canonical encoding against the
source. In particular it checks every call, owner, group, layer and seal, the
absence of horizon and trust labels, and the absence of non-call channels.
These theorems establish the architectural laws of the encoded graph. They
do not identify a string with a source program. -/
namespace HaleTower
open HaleCore

/-- ASCII blocks end at a row boundary. Each unsigned integer uses the
Base64URL alphabet with five payload bits per digit, least significant
first. Bit 5 requests another digit. No fixed width or degree bound. -/
structure Data where
  layers : Nat
  main : Nat
  headline : Nat
  loci : List String
  members : List String
  sites : List String

private def digit (c : Char) : Nat :=
  let n := c.toNat
  if 65 ≤ n && n ≤ 90 then n - 65
  else if 97 ≤ n && n ≤ 122 then n - 97 + 26
  else if 48 ≤ n && n ≤ 57 then n - 48 + 52
  else if c == '-' then 62 else 63

private def numbers (s : String) : List Nat :=
  s.toList.foldr (fun c tail =>
    let n := digit c
    if n < 32 then n :: tail
    else match tail with
      | [] => [n - 32]
      | x :: xs => (n - 32 + 32 * x) :: xs) []

/-- Blocks are total data. Even a partial final record has a row here
(missing fields read as zero). The independent byte comparison rejects
any noncanonical encoding, including partial records. -/
private def rows {α : Type} (rest : Nat) (f : Nat → List Nat → α) : List Nat → List α
  | [] => []
  | x :: xs => f x xs :: rows rest f (xs.drop rest)
termination_by xs => xs.length
decreasing_by simp; omega

/-- Use a distinct function number for each (ordinal, layer) pair.
The odd factor is twice the ordinal plus one. -/
def key (ordinal : Nat) : Nat → Nat
  | 0 => 2 * ordinal + 1
  | k+1 => 2 * key ordinal k

def height (f : Nat) : Nat :=
  if h : f ≠ 0 ∧ f % 2 = 0 then height (f / 2) + 1 else 0
termination_by f
decreasing_by omega

private theorem key_pos (i k : Nat) : 0 < key i k := by
  induction k with
  | zero => simp [key]
  | succ k ih => rw [key]; omega

theorem height_key (i k : Nat) : height (key i k) = k := by
  induction k with
  | zero => rw [key, height]; split <;> omega
  | succ k ih =>
    have pos := key_pos i k
    rw [key, height, dite_eq_left (by omega), Nat.mul_div_cancel_left _ (by decide), ih]

theorem key_injective {i j k l : Nat} (h : key i k = key j l) : i = j ∧ k = l := by
  have levels : k = l := by rw [← height_key i k, h, height_key]
  subst l
  refine ⟨?_, rfl⟩
  induction k with
  | zero => simp [key] at h; omega
  | succ k ih => rw [key, key] at h; exact ih (by omega)

namespace Data

/-- Every encoded call site is mapped once, with endpoints in the same
global function space even when caller and callee reside in different blocks. -/
def rawSites (d : Data) : List (Nat × Nat × Nat × Nat) :=
  d.sites.flatMap fun block =>
    rows 3 (fun a xs => (a, xs.getD 0 0, xs.getD 1 0, xs.getD 2 0)) (numbers block)

def call (r : Nat × Nat × Nat × Nat) : CallSite :=
  let (a, b, k, delta) := r
  ⟨key a (k + delta), key b k⟩

def calls (d : Data) : List CallSite := d.rawSites.map call

def owners (d : Data) : List (Fn × Locus) :=
  d.members.flatMap fun block =>
    rows 2 (fun i xs => (key i (xs.getD 1 0), xs.getD 0 0)) (numbers block)

def levels (d : Data) : List (Locus × Nat) :=
  d.loci.flatMap fun block => rows 1 (fun l xs => (l, xs.getD 0 0)) (numbers block)

def seals (d : Data) : List Locus := d.levels.map Prod.fst

def lower (d : Data) := HaleTower.lower d.calls d.owners

def labels (d : Data) : List LabelRow := [⟨key d.main (d.layers + 1), [0]⟩]

private def selectLayer (j k : Nat) : Bool :=
  if j % 2 = 0 then k == j / 2 else decide (j / 2 < k)

/-- Group 0 is the headline, 1 the empty horizon, 2 all theory loci.
For each k below the maximum, 3+2k is layer k and 4+2k is the upper group. -/
def group (d : Data) (g : Group) : GroupRow :=
  if g = 0 then ⟨g, [key d.headline (d.layers + 1)], []⟩
  else if g = 1 then ⟨g, [], []⟩
  else if g = 2 then ⟨g, d.owners.map Prod.fst, d.seals⟩
  else
    let keep := selectLayer (g - 3)
    ⟨g, (d.owners.map Prod.fst).filter (fun f => keep (height f)),
        (d.levels.filter (fun r => keep r.2)).map Prod.fst⟩

def groups (d : Data) := (List.range (3 + 2 * d.layers)).map d.group

def model (d : Data) := full d.calls d.groups d.seals d.labels

theorem derived (d : Data) : derivationOk d.lower d.model = true := derivation_checked

theorem all_sites (d : Data) (e : Edge) :
    e ∈ d.model.edges ↔ ∃ r ∈ d.rawSites,
      (⟨.calls, (call r).owner, (call r).callee, none⟩ : Edge) = e := by
  rw [model, edge_iff]
  constructor
  · rintro ⟨c, hc, he⟩
    obtain ⟨r, hr, rfl⟩ := List.mem_map.mp hc
    exact ⟨r, hr, he⟩
  · rintro ⟨r, hr, he⟩
    exact ⟨call r, List.mem_map.mpr ⟨r, hr, rfl⟩, he⟩

private theorem group_id (d : Data) (i : Group) : (d.group i).group = i := by
  unfold group
  split
  · rfl
  split
  · rfl
  split <;> rfl

private theorem lookup (d : Data) (i : Nat) (inRange : i < 3 + 2 * d.layers) :
    d.model.groupFns i = (d.group i).fns ∧ d.model.groupLoci i = (d.group i).loci := by
  have hit : (d.groups.find? (fun r => r.group == i)) = some (d.group i) := by
    cases h : d.groups.find? (fun r => r.group == i) with
    | none =>
      have member : d.group i ∈ d.groups := List.mem_map.mpr ⟨i, List.mem_range.mpr inRange, rfl⟩
      exact ((List.find?_eq_none.mp h) _ member (by simp [group_id])).elim
    | some r =>
      have tag := List.find?_some h
      obtain ⟨j, _, rfl⟩ := List.mem_map.mp (List.mem_of_find?_eq_some h)
      simp [group_id] at tag
      rw [tag]
  unfold Model.groupFns Model.groupLoci
  change d.model.groups.find? _ = _ at hit
  rw [hit]
  exact ⟨rfl, rfl⟩

private theorem selected (d : Data) (j : Nat) (hj : j < 2 * d.layers) :
    d.model.groupFns (3 + j) =
      (d.owners.map Prod.fst).filter (fun f => selectLayer j (height f)) := by
  rw [(d.lookup (3+j) (by omega)).1]
  simp only [group, ite_eq_right (show 3 + j ≠ 0 by omega), ite_eq_right (show 3 + j ≠ 1 by omega),
    ite_eq_right (show 3 + j ≠ 2 by omega), show (3 + j) - 3 = j by omega]

theorem ascending_free (d : Data) : ∀ s ∈ d.calls, height s.callee ≤ height s.owner := by
  intro s hs
  obtain ⟨⟨a,b,k,delta⟩, _, rfl⟩ := List.mem_map.mp hs
  simp [call, height_key]

/-- The maximum layer is the number of proper upward exclusions. -/
def upward (_d : Data) (k : Nat) : Claim :=
  .forbidReaches (3 + 2*k) (4 + 2*k) ⟨true,true⟩ [] none

theorem layer (d : Data) (k : Nat) (hk : k < d.layers) : (d.upward k).holds d.model := by
  apply layer_no_upward (k := k) d.ascending_free
  · change ∀ f ∈ d.model.groupFns (3 + 2*k), height f = k
    rw [d.selected (2*k) (by omega)]
    intro f hf
    have test := (List.mem_filter.mp hf).2
    simpa [selectLayer, show 2*k % 2 = 0 by omega, show 2*k / 2 = k by omega] using test
  · change ∀ f ∈ d.model.groupFns (4 + 2*k), k < height f
    rw [show 4 + 2*k = 3 + (2*k+1) by omega, d.selected (2*k+1) (by omega)]
    intro f hf
    have test := (List.mem_filter.mp hf).2
    simpa [selectLayer, show (2*k+1) % 2 ≠ 0 by omega, show (2*k+1) / 2 = k by omega] using test

theorem sealed (d : Data) : (Claim.requireSealed 2).holds d.model := by
  apply theories_are_sealed
  rw [(d.lookup 2 (by omega)).2]
  exact fun _ member => member

def exclude (_d : Data) (atom : Atom) : Claim :=
  .forbidReachesEffects 0 [atom] ⟨true,true⟩ [] none

/-- Atom zero is allocation in main. The five trust atoms have IDs 1–5. -/
theorem quiet (d : Data) (atom : Atom) (h : atom ≠ 0) : (d.exclude atom).holds d.model := by
  apply no_effect
  intro r hr
  obtain rfl := List.mem_singleton.mp hr
  simpa using h

def quarantine (d : Data) : Claim :=
  .forbidReachesEffects 0 [2] ⟨true,true⟩ (d.model.groupFns 1) none

theorem isolated (d : Data) : d.quarantine.holds d.model := by
  apply horizon_is_quarantined
  intro r hr hit
  obtain rfl := List.mem_singleton.mp hr
  simp at hit

/-- The same laws hold for every instance arrangement and hook table
whose entire lower relation is the one in the supplied program. -/
def effectRun (d : Data) (atom : Atom) (mask : List Fn) : Prop :=
  ∀ p : Prog, p.lower = d.lower → ∀ c, Exec p c →
    ∀ fr ∈ c.running, ∀ a ∈ d.model.roots 0 none, InScope ⟨true,true⟩ mask a fr →
      d.model.carriesAny fr.fn [atom] = false

def layerRun (d : Data) (k : Nat) : Prop :=
  ∀ p : Prog, p.lower = d.lower → ∀ c, Exec p c →
    ∀ fr ∈ c.running, fr.fn ∈ d.model.groupFns (4 + 2*k) →
      ∀ a ∈ d.model.roots (3 + 2*k) none, ¬ InScope ⟨true,true⟩ [] a fr

theorem quiet_runs (d : Data) (atom : Atom) (h : atom ≠ 0) :
    d.effectRun atom [] := by
  intro p link c exec
  exact effect_runs link (d.quiet atom h) exec

theorem isolated_runs (d : Data) : d.effectRun 2 (d.model.groupFns 1) := by
  intro p link c exec
  exact effect_runs link d.isolated exec

theorem layer_runs (d : Data) (k : Nat) (hk : k < d.layers) : d.layerRun k := by
  intro p link c exec
  exact HaleTower.layer_runs link (d.layer k hk) exec

end Data
end HaleTower
