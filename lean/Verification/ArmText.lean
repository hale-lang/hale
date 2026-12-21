/- Reuse the command interpreter's register file, stack checks,
   branch semantics and calling convention for a private entry. -/
namespace HaleText
open HaleCommand

private def armRun (im : Image) (roles : List (Nat × HaleText.Service)) :
    Nat → CPU → Flow → Option (List Op)
  | 0,_,_ => none
  | fuel+1,s,flow => do
    let w ← im.fetch s.pc 4
    if w == 0xd65f03c0 then
      guard (s.get 31 == some stack && Arm.preserved.all fun r => s.get r == some (saved r))
      return ← flow.finish (← s.get 0)
    if w >>> 26 == 37 then
      let address := offset s.pc (4*signed (w%67108864) 26)
      let role ← roles.lookup address
      let sp ← s.get 31
      guard (sp%16 == 0 && stack-65536 ≤ sp && sp ≤ stack)
      let args ← (List.range role.arity).mapM s.get
      let (t,v) ← flow.call role args
      let next := s.clobber Arm.across v
      let world := next.world.forget (stack-65536) sp
      return ← armRun im roles fuel {next with pc := s.pc+4, world} t
    -- No indirect calls or runtime TLS descriptors in this entry.
    guard (w &&& 0xfffffc1f != 0xd63f0000)
    armRun im roles fuel (← Arm.step im s w) flow

def arm (pc n code : Nat) (roles : List (Nat × HaleText.Service)) :=
  let im : Image := ⟨pc,n,code,[],[],[],[],[],0,0,[]⟩
  armRun im roles 256
    {pc,regs := [(0,parent),(1,input),(31,stack)] ++ Arm.preserved.map (fun r => (r,saved r))} {}

end HaleText
