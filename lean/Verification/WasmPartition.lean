
namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)
open HaleCore.Retry

-- A serialized service is one receiver. Each row carries its own
-- request, even if a later attempt supersedes an earlier write.
def serial {E : Type} (step : Action Caller (W × Unit) (Option W) E) :
    Partition.Schedule Caller Unit (W × Unit) (Option W) E :=
  fun s _ t r es => step s r.input t r.notice es

def internal {E : Type} (gap : Internal Caller (W × Unit) E) : Internal Caller Unit E :=
  fun s _ t es => gap s (0,()) t es

theorem serviceSession {S R E : Type} {project : Caller → S}
    {step : Action Caller (W × Unit) (Option W) E} {gap : Internal Caller (W × Unit) E}
    {p : Partition.Projection S (W × Unit) R} {encode : R → Option W}
    {emit stopped : S → W × Unit → List E}
    (checked : Partition.Checked p)
    (runs : Simulates project step (allowedWith (Partition.reply p encode) emit stopped))
    (faithful : ∀ a b, encode a = encode b → a = b)
    (hidden : Silent project gap) :
    Partition.Session p encode emit stopped (fun t _ => project t) (serial step) (internal gap) := by
  apply Partition.bind (read := fun t _ => t) (project := project) checked runs faithful
  refine ⟨fun _ _ _ _ h => h, ?_, ?_⟩
  · intro s t r e _ k hk
    exact (hk (Subsingleton.elim _ _)).elim
  · intro s _ t e h
    obtain ⟨same,quiet⟩ := hidden s (0,()) t e h
    exact ⟨funext fun _ => same, quiet⟩

end HaleWasm.Trace
