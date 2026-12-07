namespace HaleCore

/-- The `ANALYSIS_SEMANTICS_VERSION` of the compiler whose results this
model's denotation describes (`crates/hale-types/src/evidence.rs`). The
emitter refuses to write a package when the compiler's constant differs:
a verdict the judgment moved is not one this denotation was written for.
When `ANALYSIS_SEMANTICS_VERSION` moves, this moves in the same change
and the denotation is re-read against the new results. -/
def analysisSemanticsVersion : Nat := 9

/-- The schema of the generated package (`MANIFEST.json` `schema`): the
module names, the shape of `Model`, `Claim` and `Cert`, the theorem
naming. A reader of a package compares this before anything else. -/
def packageSchema : Nat := 1

end HaleCore
