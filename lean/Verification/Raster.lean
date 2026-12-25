/- What a linked command that renders by sampling is compared with, for
   any target. A reader gives an `Execution`: the header lines, the
   bound and the number of the draws of a cell, the cell's summands,
   the registers at each cell and the exit code. Each summand is
   compared with the source on the complete support of its one draw, at
   every cell, and the comparison is lifted through the order in which
   the code adds. Nothing here samples tapes or assumes a probability
   law. Statistical guarantees remain conditional on the source
   theorem's separate host hypotheses. This is the comparison of the
   Wasm32 reader, stated on an execution that names no target. -/
namespace HaleRaster
open HaleWord HaleIR.Sampling

/-- One summand of a cell's total: the draw it reads, and its value
    over the draws followed by the registers at the cell. -/
structure Term where
  draw : Nat
  value : Expr

structure Execution where
  header : List String
  bound : Nat
  draws : Nat
  terms : List Term
  frames : List (List W)
  exitCode : Nat

variable {k : Nat} {d : Sweep k} {spec : HaleIR.Body k}

-- Each term has exactly one distinct draw input. Replicating the answer
-- aliases all uses of that draw without changing any loop register.
def Term.run (e : Term) (n : Nat) (frame : List W) (r : Nat) : Option W :=
  e.value.eval (List.replicate n (BitVec.ofNat 64 r) ++ frame)

def Execution.pixel (m : Execution) (frame : List W) (xs : List Nat) : Int :=
  (m.terms.map fun (e : Term) =>
    (e.run m.draws frame (xs.getD e.draw 0)).getD 0).sum.toInt

def Execution.events (m : Execution) (points : List Position) (t : Tape) : List Host.Event :=
  m.header.map Host.Event.line ++ (points.zip m.frames).flatMap fun (p,frame) =>
    (t p).map (Host.Event.draw m.bound) ++ [.line (toString (m.pixel frame (t p)))]

def agrees (d : Sweep k) (spec : HaleIR.Body k) (m : Execution) : Bool :=
  m.exitCode == 0 && m.header == d.prefixLines && m.bound == d.domain &&
  m.draws == d.draws && m.frames.length == d.rows.length &&
  decide ((m.terms.map Term.draw).Perm (List.range m.draws)) &&
  (d.rows.zip m.frames).all fun (p,frame) =>
    (List.range m.bound).all fun i => m.terms.all fun e =>
      e.run m.draws frame i == some (d.source spec p i)

private theorem sum_perm {a b : List W} (h : a.Perm b) : a.sum = b.sum := by
  induction h with
  | nil => rfl
  | cons _ _ ih => simp only [List.sum_cons, ih]
  | swap x y l => simp only [List.sum_cons, ← BitVec.add_assoc, BitVec.add_comm x y]
  | trans _ _ h g => exact h.trans g

private theorem sum_source (f : Nat → W) (xs : List Nat) :
    (xs.map f).sum = BitVec.ofInt 64 (amount f xs) := by
  induction xs with
  | nil => rfl
  | cons _ _ ih =>
    simp only [List.map_cons, List.sum_cons, amount, BitVec.ofInt_add, BitVec.ofInt_toInt, ih]

private theorem indices (xs : List Nat) :
    ((List.range xs.length).map fun i => xs.getD i 0) = xs := by
  apply List.ext_getElem (by simp)
  intro i h hi
  simp [List.getD, List.getElem?_eq_getElem hi]

private theorem correct (model : Rendered d spec) (m : Execution)
    (checked : agrees d spec m = true) (t : Tape) (ok : d.valid t) :
    m.exitCode = 0 ∧ m.events d.rows t = Host.schedule d t := by
  simp only [agrees, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, List.all_eq_true,
    List.mem_range] at checked
  obtain ⟨⟨⟨⟨⟨⟨exit,header⟩,bound⟩,count⟩,len⟩,perm⟩,cells⟩ := checked
  have pixel (p frame) (mem : (p,frame) ∈ d.rows.zip m.frames) :
      m.pixel frame (t p) = d.pixel p (t p) := by
    obtain ⟨size,valid⟩ := ok p (List.of_mem_zip mem).1
    have h := perm
    rw [count, ← size] at h
    let f := d.source spec p
    have equal : (m.terms.map fun (e : Term) =>
        (e.run m.draws frame ((t p).getD e.draw 0)).getD 0) =
        (m.terms.map Term.draw).map (fun i => f ((t p).getD i 0)) := by
      rw [List.map_map]
      apply List.map_congr_left
      intro e he
      have lt := List.mem_range.mp (h.mem_iff.mp (List.mem_map_of_mem (f := Term.draw) he))
      have hr : (t p).getD e.draw 0 ∈ t p := by
        simp only [List.getD, List.getElem?_eq_getElem lt, Option.getD_some]
        exact List.getElem_mem _
      have verified := cells (p,frame) mem _ (bound.symm ▸ valid _ hr) e he
      rw [verified]
      rfl
    unfold Execution.pixel
    rw [equal, sum_perm (h.map (fun i => f ((t p).getD i 0)))]
    have source := congrArg (List.map f) (indices (t p))
    rw [List.map_map] at source
    rw [show (List.range (t p).length).map (fun i => f ((t p).getD i 0)) = _ from source,
        sum_source]
    change (BitVec.ofInt 64 (amount (d.source spec p) (t p))).toInt = _
    rw [← model.pixel p _ size, Sweep.pixel, BitVec.ofInt_toInt]
  refine ⟨exit, ?_⟩
  unfold Execution.events Host.schedule
  rw [header,bound]
  congr 1
  let part := fun p => (t p).map (Host.Event.draw d.domain) ++
    [Host.Event.line (toString (d.pixel p (t p)))]
  have points : (d.rows.zip m.frames).map Prod.fst = d.rows := List.map_fst_zip (Nat.le_of_eq len.symm)
  calc
    _ = (d.rows.zip m.frames).flatMap (fun pair => part pair.1) := by
      rw [List.flatMap_def,List.flatMap_def]
      apply congrArg List.flatten
      apply List.map_congr_left
      intro pair mem
      simp only [part, pixel _ _ mem]
    _ = d.rows.flatMap part := by
      simpa only [List.flatMap_map, Function.comp_def] using congrArg (List.flatMap part) points

def Preserves (src : Command.Source k) (d : Sweep k) (spec : HaleIR.Body k)
    (machine : Option Execution) : Prop :=
  ∃ m, machine = some m ∧ m.exitCode = 0 ∧ ∀ t, d.valid t →
    Command.events src t = some (m.events d.rows t) ∧
    m.events d.rows t = Host.plan d spec t ∧
    d.matchesOutput spec t (some ((m.events d.rows t).filterMap Host.Event.written))

/-- Infer exactly the reference of the checked source output. -/
def Corresponds (src : Command.Source k) (d : Sweep k) {spec : HaleIR.Body k}
    (_ : Rendered d spec) (machine : Option Execution) := Preserves src d spec machine

theorem certified {src : Command.Source k} (source : Command.Projects src d spec)
    (model : Rendered d spec) (trace : Host.Certified d spec) (machine : Option Execution)
    (checked : machine.any (agrees d spec) = true) : Preserves src d spec machine := by
  cases machine with
  | none => contradiction
  | some m =>
    change agrees d spec m = true at checked
    have exit : m.exitCode = 0 := by simp [agrees] at checked; exact checked.1.1.1.1.1.1
    refine ⟨m,rfl,exit,?_⟩
    intro t ok
    rw [(correct model m checked t ok).2, trace.lines]
    exact ⟨source.ordered t ok, trace.aligned t ok, model.output t ok⟩

end HaleRaster
