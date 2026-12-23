import Artifact

open HaleWasm.Trace.Keyed
open HaleWord (W)

-- A copy of the correct word elsewhere in the frame, or an older
-- word at the right address, cannot repair a changed dispatch.
example (l : Layout) (x : Input) (p changed : W) (diff : changed ≠ x.id) :
    ¬Published {l with reply := [.field l.keyOffset]} x [0,0,p]
      [(p,8,changed),(p,8,x.id)] := by
  simp [Published,readRow,indexAt,Input.resolve,Input.atOffset,diff]

example (l : Layout) (x : Input) (p : W) :
    Published {l with reply := [.field l.keyOffset]} x [0,0,p] [(p,8,x.id)] := by
  simp [Published,readRow,indexAt,Input.resolve,Input.atOffset]
