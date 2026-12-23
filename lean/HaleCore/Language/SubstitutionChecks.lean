import Language.Substitution

/-! Boundary tests for composition. All checks operate on ordinary
HaleCore claims and certificates. -/
namespace HaleCore.Composition.Tests

private def base : Model := {
  groups := [⟨0, [0], []⟩, ⟨1, [9], []⟩]
  edges := [⟨.calls, 0, 1, none⟩] }
private def both : Via := ⟨true, true⟩
private def exclusion := Claim.forbidReaches 0 1 both [] none
private def effects := Claim.forbidReachesEffects 0 [7] both [] none
private def caller : Part := ⟨base, exclusion, .closure [1], id⟩
private def provider : Part := ⟨base, effects, .closure [1], fun i => i + 1⟩
private def parts := [caller, provider]
private def joined : Model := { base with
  edges := base.edges ++ [⟨.calls, 1, 2, none⟩, ⟨.bus, 2, 0, some 7⟩] }
private def merged := Cert.closure [0, 1, 1, 2]

-- The hole is reachable before binding. Qualification places the
-- provider there. Its callback re-enters the caller via the bus.
example : Reach base both [] 0 1 :=
  .step (.refl _) ⟨⟨.calls, 0, 1, none⟩, by decide, rfl, rfl, rfl, by decide⟩
example : compose? [caller] joined exclusion = none := by decide +kernel
example : compose? parts joined exclusion = some merged := by decide +kernel
example : compose? parts joined effects = some merged := by decide +kernel
example : check exclusion joined merged = true :=
  compose_checked (parts := parts) (by decide +kernel)
example : (compose? [⟨joined, exclusion, merged, id⟩] joined effects).isSome := by decide +kernel

-- Reject a missing local edge, an unsupported claim family, a new
-- selected root and a qualified endpoint landing outside the boundary.
example : compose? [{caller with cert := .closure []}, provider] joined exclusion = none :=
  by decide +kernel
example : check (.causes 0 []) base (.closure [1]) = true := by decide +kernel
example : compose? [caller, {provider with claim := .causes 0 []}] joined exclusion = none :=
  by decide +kernel
example : compose? parts joined (.onlyEdges 0 1 []) = none := by decide +kernel
example : compose? [caller, {provider with qualify := id}] joined exclusion = none :=
  by decide +kernel
private def moreRoots : Model := { joined with
  groups := [⟨0, [0, 2], []⟩, ⟨1, [9], []⟩], phaseOf := [⟨0, 3⟩] }
example : compose? parts moreRoots exclusion = none := by decide +kernel
example : compose? parts moreRoots (.forbidReaches 0 1 both [] (some 3)) = some merged :=
  by decide +kernel

-- An additional selected route escapes. Masking its destination or
-- restricting the claim to calls preserves the narrower guarantees.
private def extra : Model := { joined with edges := ⟨.bus, 2, 9, some 7⟩ :: joined.edges }
example : compose? parts extra exclusion = none := by decide +kernel
example : ¬ exclusion.holds extra := by
  intro safe
  apply safe 0 (by decide +kernel) 9 (by decide +kernel)
  have a : Step extra both [] 0 1 :=
    ⟨⟨.calls, 0, 1, none⟩, by decide, rfl, rfl, rfl, by decide⟩
  have b : Step extra both [] 1 2 :=
    ⟨⟨.calls, 1, 2, none⟩, by decide, rfl, rfl, rfl, by decide⟩
  exact .step (.step (.step (.refl _) a) b)
    ⟨⟨.bus, 2, 9, some 7⟩, by decide, rfl, rfl, rfl, by decide⟩
example : compose? parts extra (.forbidReaches 0 1 both [9] none) = some merged :=
  by decide +kernel
example : compose? parts extra (.forbidReaches 0 1 ⟨true, false⟩ [] none) = some merged :=
  by decide +kernel

-- The direct contracted edge remains observable even where a masked
-- detail would otherwise block a path. Unrelated changes are allowed.
private def avoiding := Claim.forbidReaches 0 1 both [1] none
private def shortcut : Model := { edges := [⟨.calls, 0, 9, none⟩] }
example : compose? parts joined avoiding = some merged := by decide +kernel
example : compose? parts (Execution.combined shortcut joined) avoiding = none :=
  by decide +kernel
example : compose? parts {joined with edges := ⟨.bus, 77, 9, some 7⟩ :: joined.edges}
    exclusion = some merged := by decide +kernel

-- Observations include zero-step overlap and a new direct effect
-- anywhere in the qualified region. Independent claims still check.
private def overlap : Model := { joined with groups := [⟨0, [0], []⟩, ⟨1, [0], []⟩] }
example : compose? parts overlap exclusion = none := by decide +kernel
example : ¬ exclusion.holds overlap :=
  fun h => h 0 (by decide +kernel) 0 (by decide +kernel) (.refl _)
private def changed : Model := { joined with directEffects := [⟨2, [7]⟩] }
example : compose? parts changed effects = none := by decide +kernel
example : compose? parts changed exclusion = some merged := by decide +kernel

open Fleet

private def prior : List Fleet.End := [⟨1, true, true⟩, ⟨2, false, false⟩]
private def after : List Fleet.End := [⟨2, false, true⟩, ⟨1, true, true⟩]
private def decideCount (rows : List Fleet.End) (cmp : Cmp) (n : Nat) :=
  judge cmp n (count rows Fleet.End.known) (count rows possible)

example : narrows prior after = true := by decide
example : decideCount prior .eq 1 = none ∧ decideCount after .eq 1 = some true := by decide
example : decideCount after .le 0 = some false :=
  count_stable (old := prior) (by decide) (by decide)
example : decideCount after .ge 1 = some true :=
  count_stable (old := prior) (by decide) (by decide)
example : narrows after prior = false := by decide
example : narrows prior [⟨1, false, true⟩, ⟨2, true, true⟩] = false := by decide
example : narrows prior (⟨1, true, true⟩ :: after) = false := by decide
example : narrows prior (⟨3, true, true⟩ :: after) = false := by decide
example : narrows prior [⟨1, true, true⟩] = false := by decide

end HaleCore.Composition.Tests
