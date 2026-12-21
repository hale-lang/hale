/- The hidden caller arena arrives in RDI and the string in RSI. -/
namespace HaleText
open HaleCommand

private def sysRun (im : Image) (roles : List (Nat × HaleText.Service)) :
    Nat → CPU → Flow → Option (List Op)
  | 0,_,_ => none
  | fuel+1,s,flow => do
    let w ← im.fetch s.pc 1
    if w == 0xc3 then
      guard (s.get 4 == some (stack-8) && Sys.preserved.all fun r => s.get r == some (saved r))
      guard (s.read im (stack-8) 8 == some (saved 16))
      return ← flow.finish (← s.get 0)
    if w == 0xe8 then
      let address := offset (s.pc+5) (signed (← im.fetch (s.pc+1) 4) 32)
      let role ← roles.lookup address
      let sp ← s.get 4
      guard (sp%16 == 0 && stack-65536 ≤ sp && sp ≤ stack-8)
      let args ← ([7,6].take role.arity).mapM s.get
      let (t,v) ← flow.call role args
      let next := s.clobber (4 :: Sys.preserved) v
      -- CALL writes the return address at SP-8 and the callee owns
      -- the rest of the stack below SP.
      let world := next.world.forget (stack-65536) sp
      return ← sysRun im roles fuel {next with pc := s.pc+5, world} t
    guard (w != 0x64)
    sysRun im roles fuel (← Sys.step im s w) flow

def sys (pc n code : Nat) (roles : List (Nat × HaleText.Service)) :=
  let im : Image := ⟨pc,n,code,[],[],[],[],[],0,0,[]⟩
  sysRun im roles 256
    {pc,world := {memory := [⟨stack-8,8,some (saved 16)⟩]},
     regs := [(7,parent),(6,input),(4,stack-8)] ++ Sys.preserved.map (fun r => (r,saved r))} {}

end HaleText
