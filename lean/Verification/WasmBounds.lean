/- Bounds for the storage seen by each recorded application call.
   Allocation moves the frontier forward. A release may discard
   blocks, and a test or diagnostic must preserve the same bound. -/

namespace HaleWasm.Heap
open HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

structure Grows (s t : Storage) : Prop where
  next : s.next ≤ t.next
  cap : s.next ≤ 2^32 → t.next ≤ 2^32
  bound : Bounded s → Bounded t

variable {s t u : Storage} {q : W}

theorem Grows.refl (s : Storage) : Grows s s := ⟨Nat.le_refl _,id,id⟩

theorem Grows.trans (a : Grows s t) (b : Grows t u) : Grows s u :=
  ⟨Nat.le_trans a.next b.next,b.cap ∘ a.cap,b.bound ∘ a.bound⟩

theorem reserved {a n k : Nat} (h : reserve s a n k = some (q,t)) : Grows s t := by
  have size := (allocated (lo := 0) (hi := 0) h).2.2
  simp [reserve,guard] at h
  split at h <;> simp_all [failure]
  split at h <;> simp_all
  obtain ⟨rfl,rfl⟩ := h
  refine ⟨Nat.le_add_right _ _,fun _ => size.2.1,?_⟩
  intro ok b mem
  rcases List.mem_cons.mp mem with rfl|old
  · exact size.1
  · exact Nat.le_trans (ok _ old) (Nat.le_add_right _ _)

theorem served {role : Role} {xs : List W} (h : serve s role xs = some (q,t)) : Grows s t := by
  unfold serve at h
  split at h
  · exact reserved h
  · simp [guard] at h
    split at h <;> simp_all [failure]
    obtain ⟨_,rfl⟩ := h
    exact ⟨Nat.le_add_right _ _,fun _ => by dsimp; omega,
      fun ok b mem => Nat.le_trans (ok b mem) (Nat.le_add_right _ _)⟩
  · simp [guard] at h
    split at h <;> simp_all [failure]
    obtain ⟨_,rfl⟩ := h
    exact ⟨Nat.le_refl _,id,id⟩
  · simp [guard] at h
    split at h <;> simp_all [failure]
    obtain ⟨_,rfl⟩ := h
    exact ⟨Nat.le_refl _,id,id⟩
  · contradiction

def Growing (invoke : Trace.Invoke) : Prop :=
  ∀ f xs s q t, invoke f xs s = some (q,t) → Grows s t

theorem effected {invoke : Trace.Invoke} (calls : Growing invoke) {d : Did}
    (h : effect invoke s d = some (q,t)) : Grows s t := by
  cases d with
  | call f xs vs r => cases vs with
    | nil => exact calls _ _ _ _ _ h
    | cons => contradiction
  | load =>
    simp [effect,guard] at h
    split at h <;> simp_all [failure]
    obtain ⟨_,_,eq⟩ := Option.bind_eq_some_iff.mp h
    cases eq
    exact .refl _
  | store =>
    simp [effect,guard] at h
    split at h <;> simp_all [failure]
    obtain ⟨_,rfl⟩ := h
    exact ⟨Nat.le_refl _,id,id⟩

theorem driven {invoke : Trace.Invoke} (calls : Growing invoke)
    {tree : Tree} {env : Env} {i : Nat} {width : Nat → Nat} {holes : List Nat}
    (h : drive invoke tree env i width s holes = some (q,t)) : Grows s t := by
  induction tree generalizing env i width s holes with
  | halt | stuck => contradiction
  | ret v =>
    simp [drive,guard] at h
    split at h <;> simp_all [failure]
    obtain ⟨_,rfl⟩ := h
    exact .refl _
  | branch c yes no left right =>
    simp only [drive,bind,Option.bind_eq_some_iff] at h
    obtain ⟨_,_,h⟩ := h
    split at h
    · exact left h
    · exact right h
  | step ev tail ih =>
    simp only [drive,bind,Option.bind_eq_some_iff] at h
    obtain ⟨_,_,h⟩ := h
    split at h
    · rename_i y v u eq
      exact (effected calls eq).trans (ih h)
    · split at h
      · obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
        exact ih h
      · contradiction

theorem executed (b : Bytes) (services : List (Int × Role)) (depth : Nat) :
    Growing (Trace.execute b services depth) := by
  induction depth with
  | zero => intro f xs s q t h; contradiction
  | succ depth ih =>
    intro f xs s q t h
    rw [Trace.execute] at h
    split at h
    · simpa using (show Grows s t from served (by simpa using h))
    · simp only [bind,Option.bind_eq_some_iff] at h
      obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,⟨w,u⟩,run,_,_,_,_,eq⟩ := h
      cases eq
      exact driven ih run

end HaleWasm.Heap

namespace HaleWasm.Heap
open HaleCommand
open Trace (Storage Role)
open HaleWord (W)
variable {d : Driver} {rt : List (Int × Role)} {note : Option Nat}
  {f g : Frame} {s t : Storage} {a op : Nat}

theorem extra {id : Nat} (h : extraCall d rt note f s id = some (g,t)) : Grows s t := by
  unfold extraCall at h
  split at h
  · simp only [bind,Option.bind_eq_some_iff] at h
    obtain ⟨_,_,eq⟩ := h
    cases eq
    exact .refl _
  split at h
  · repeat' first | split at h | (simp only [bind,Option.bind_eq_some_iff] at h; rcases h with ⟨_,_,h⟩)
    all_goals repeat' rcases h with ⟨_,_,h⟩
    all_goals exact .refl _
  simp only [bind,Option.bind_eq_some_iff] at h
  obtain ⟨_,_,sig,_,_,_,h⟩ := h
  split at h
  · simp only [Option.bind_eq_some_iff] at h
    obtain ⟨_,_,h⟩ := h
    split at h
    · split at h
      · split at h
        · simp only [Option.bind_eq_some_iff] at h
          obtain ⟨⟨v,u⟩,call,_,_,eq⟩ := h
          cases eq
          exact reserved call
        · contradiction
      · contradiction
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨_,_,⟨v,u⟩,run,_,_,eq⟩ := h
      cases eq
      exact executed _ _ _ _ _ _ _ _ run
  · contradiction
set_option maxHeartbeats 1200000 in
theorem advanced (h : advance d rt note f s op a = some (g,t)) : Grows s t := by
  unfold advance at h
  repeat' first
    | exact extra h
    | contradiction
    | (cases h; exact ⟨Nat.le_refl _,id,id⟩)
    | (rcases h with ⟨_,_,h⟩)
    | (split at h)
    | (simp only [bind,Option.bind_eq_some_iff] at h)

end HaleWasm.Heap

namespace HaleWasm.Heap
open HaleCommand
open Trace (Storage Role)
open HaleWord (W)
variable {d : Driver} {rt : List (Int × Role)} {note : Option Nat}
  {f g : Frame} {s t : Storage} {a op : Nat}
theorem tested {test : TestCalls} {start finish : TestState}
    (h : testStep d rt test f s a start = some (g,t,finish)) : Grows s t := by
  unfold testStep at h
  obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
  split at h
  · simp only [bind,Option.bind_eq_some_iff] at h
    obtain ⟨_,_,⟨u,v⟩,step,eq⟩ := h
    cases eq
    exact extra step
  split at h
  · simp only [bind,Option.bind_eq_some_iff] at h
    obtain ⟨_,_,_,_,eq⟩ := h
    cases eq
    exact .refl _
  split at h
  · obtain ⟨_,_,eq⟩ := Option.bind_eq_some_iff.mp h
    cases eq
    exact .refl _
  split at h
  · rename_i _ _ role _ _
    have fallback : ∀ u v, extraCall d rt test.passed f s a = some (u,v) → Grows s v :=
      fun _ _ h => extra h
    generalize hx : extraCall d rt test.passed f s a = c at h
    have hc : ∀ u v, c = some (u,v) → Grows s v := hx ▸ fallback
    clear fallback hx
    by_cases ht : (role == .test) = true
    · simp [ht] at h
      split at h
      · cases h
        exact .refl _
      · obtain ⟨u,_,h⟩ := Option.bind_eq_some_iff.mp h
        split at h
        · cases h
          exact .refl _
        · contradiction
    by_cases sub : (role == .subregion && f.world.active) = true
    · simp [ht,sub] at h
      split at h
      · obtain ⟨_,_,e⟩ := Option.bind_eq_some_iff.mp h
        cases e
        exact .refl _
      · contradiction
    by_cases dst : (role == .destroy && start.nested) = true
    · simp [ht,sub,dst] at h
      split at h
      · obtain ⟨_,_,e⟩ := Option.bind_eq_some_iff.mp h
        cases e
        exact .refl _
      · contradiction
    simp only [ht,sub,dst,Bool.false_eq_true,ite_false] at h
    have finishCall : (c.bind fun x => some (x.1,x.2,start)) = some (g,t,finish) → Grows s t := by
      intro call
      obtain ⟨⟨u,v⟩,step,eq⟩ := Option.bind_eq_some_iff.mp call
      cases eq
      exact hc u v step
    split at h
    case' isTrue => obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
    all_goals
      by_cases active : f.world.active = true <;> simp [active] at h
      · split at h
        · obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
          split at h
          · obtain ⟨_,_,eq⟩ := Option.bind_eq_some_iff.mp h
            cases eq
            exact .refl _
          · contradiction
        · exact finishCall h
      · split at h
        · split at h
          · obtain ⟨_,_,call⟩ := Option.bind_eq_some_iff.mp h
            exact finishCall call
          · contradiction
        · exact finishCall h
  · simp only [bind,Option.bind_eq_some_iff] at h
    obtain ⟨⟨u,v⟩,step,eq⟩ := h
    cases eq
    exact extra step
end HaleWasm.Heap

namespace HaleWasm.Heap
open HaleCommand
open Trace (Storage Role)
open HaleWord (W)

def Within (floor : Nat) (s : Storage) : Prop :=
  floor ≤ s.next ∧ s.next ≤ 2^32 ∧ Bounded s

def Logged (floor : Nat) (log : List Mark) : Prop :=
  ∀ c, Mark.call c ∈ log → Within floor c.before

variable {d : Driver} {rt : List (Int × Role)} {note : Option Nat}
  {f g : Frame} {s t : Storage} {a op floor : Nat}
  {log next : List Mark}

theorem Grows.within (g : Grows s t) (h : Within floor s) : Within floor t :=
  ⟨Nat.le_trans h.1 g.next,g.cap h.2.1,g.bound h.2.2⟩

theorem recorded (safe : Within floor s) (earlier : Logged floor log)
    (h : record d rt note f g s op a log = some next) : Logged floor next := by
  unfold record at h
  split at h
  · cases h; exact earlier
  split at h
  · cases h; simpa [Logged] using earlier
  split at h
  · split at h <;> cases h <;> simpa [Logged] using earlier
  split at h
  · cases h; exact earlier
  obtain ⟨_,_,h⟩ := Option.bind_eq_some_iff.mp h
  split at h
  · split at h
    · cases h
      intro c mem
      rcases List.mem_cons.mp mem with eq | old
      · cases eq
        exact safe
      · exact earlier _ old
    · contradiction
  · contradiction

def TraceWithin (floor : Nat) : Completion → Prop
  | .stopped r => Logged floor r.calls
  | .printed r => Logged floor r.calls

theorem recorded_run {test : TestCalls} {p stop fuel : Nat} {state : TestState}
    {r : Completion} (safe : Within floor s) (earlier : Logged floor log)
    (run : runHeap d rt test p stop f s state log fuel = some r) : TraceWithin floor r := by
  induction fuel generalizing f s p state log with
  | zero => contradiction
  | succ fuel ih =>
    rw [runHeap] at run
    obtain ⟨_,_,run⟩ := Option.bind_eq_some_iff.mp run
    split at run
    · obtain ⟨_,_,run⟩ := Option.bind_eq_some_iff.mp run
      split at run
      · split at run
        · simp only [bind,Option.bind_eq_some_iff] at run
          obtain ⟨_,_,_,_,eq⟩ := run
          cases eq
          simpa [TraceWithin,Logged] using earlier
        · simp only [bind,Option.bind_eq_some_iff] at run
          obtain ⟨_,_,_,_,eq⟩ := run
          cases eq
          simpa [TraceWithin,Logged] using earlier
      · contradiction
    obtain ⟨⟨arg,q⟩,_,run⟩ := Option.bind_eq_some_iff.mp run
    dsimp only at run
    split at run
    · obtain ⟨⟨u,h,y⟩,tick,run⟩ := Option.bind_eq_some_iff.mp run
      have good := (tested tick).within safe
      split at run
      · exact ih good earlier run
      · obtain ⟨more,save,run⟩ := Option.bind_eq_some_iff.mp run
        exact ih good (recorded safe earlier save) run
    · obtain ⟨⟨u,h⟩,step,run⟩ := Option.bind_eq_some_iff.mp run
      have good := (advanced step).within safe
      obtain ⟨⟨v,j,l⟩,eq,run⟩ := Option.bind_eq_some_iff.mp run
      cases eq
      split at run
      · exact ih good earlier run
      · obtain ⟨more,save,run⟩ := Option.bind_eq_some_iff.mp run
        exact ih good (recorded safe earlier save) run
end HaleWasm.Heap

namespace HaleWasm
open HaleCommand
namespace Heap

theorem execution_range {b : Bytes} {names : List (List Nat × Service)} {r : Completion}
    (run : execution b names = some r) : ∃ floor, 16 < floor ∧ TraceWithin floor r := by
  unfold execution at run
  simp only [bind,Option.bind_eq_some_iff] at run
  obtain ⟨⟨d,p,stop,initial⟩,_,rt,_,test,_,_,check,run⟩ := run
  simp [guard] at check
  obtain ⟨lo,hi⟩ := (show 16 < d.top ∧ d.top ≤ 2^32 from by
    by_cases ok : 16 < d.top ∧ d.top ≤ 2^32
    · exact ok
    · simp [ok] at check)
  refine ⟨d.top,lo,recorded_run ?_ ?_ run⟩
  · simp [Within,Bounded]
    omega
  · simp [Logged]

def callsOf : Completion → List Mark
  | .printed r => r.calls
  | .stopped r => r.calls

theorem call_range {b : Bytes} {names : List (List Nat × Service)} {r : Completion}
    (run : execution b names = some r) {c : WordCall} (m : Mark.call c ∈ callsOf r) :
    16 < c.before.next ∧ c.before.next ≤ 2^32 ∧ Bounded c.before := by
  obtain ⟨lo,gt,range⟩ := execution_range run
  have h : Within lo c.before := by
    cases r <;> exact range c m
  exact ⟨Nat.lt_of_lt_of_le gt h.1,h.2⟩

end Heap
end HaleWasm
