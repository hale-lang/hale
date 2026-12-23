namespace HaleWasm
open HaleCommand

-- Observation of a completed signed printf on a fresh instance. The
-- host renders the signed argument in decimal with the checked newline.
-- Missing, malformed and non-word results cannot signal success here.
def wordOutput : Option Result → Option (BitVec 64 × Nat)
  | some ⟨.signed n,_,_,exit⟩ =>
    if n < 2^64 then some (BitVec.ofNat 64 n,exit) else none
  | _ => none

def stdout (run : Option Result) : String :=
  match wordOutput run with
  | some (w,_) => toString w.toInt ++ "\n"
  | none => ""

def status (run : Option Result) : Option Int :=
  (wordOutput run).map fun result => Int.ofNat result.2

/-- Transport the signed output of a closed command to the shared
    observation. The reference word and source result are independent
    of the linked module. Exit status is checked separately. -/
theorem prints {src : Result} {run : Option Result} (word : BitVec 64)
    (checked : agrees src run) (output : src.output = .signed word.toNat)
    (exit : src.exitCode = 0) :
    HaleIR.PrintsWord stdout status (fun _ : Unit => True) (fun _ => run) (fun _ => word) := by
  intro _ _
  have observed : wordOutput run = some (word,0) := by
    rw [show run = some src from checked]
    rcases src with ⟨out,fs,commits,code⟩
    change out = _ at output
    change code = _ at exit
    subst out code
    simp [wordOutput, word.isLt]
  simp [stdout,status,observed]

end HaleWasm
