/- A status-returning foreign invocation and a guarded, ordinary
   fallback. A host event contains the actual argument values and
   both heaps. No purity, totality or successful outcome is assumed. -/
namespace HaleIR.Buffer.Scatter
open HaleCore HaleCore.Ownership LittleEndian

structure Dispatch where
  owner : Fn
  external : Fn
  fallback : Fn
  handle : Nat
  reads : List Access
  success : W

abbrev Host := Fn → List W → HaleMemory.Bytes → W → HaleMemory.Bytes → Prop

def Dispatch.called (d : Dispatch) (host : Host) (v : View)
    (m : HaleMemory.Bytes) (status : W) (post : HaleMemory.Bytes) : Prop :=
  host d.external (v.scalar d.handle :: d.reads.map ((view v).load (memory m))) m status post

variable {s : Shape}

/-- The result of the recovery operation is discarded. The caller
returns the original status even after executing the fallback. -/
def Dispatch.resume (d : Dispatch) (r : Source.Routine s) (v : View)
    (status : W) (post : HaleMemory.Bytes) : Option (W × Memory) :=
  if status = d.success then some (status, memory post)
  else (r.run (view v) (codec v) (memory post)).map (fun t => (status, t.2))

def Dispatch.run (d : Dispatch) (r : Source.Routine s) (host : Host) (v : View)
    (m : HaleMemory.Bytes) (out : Option (W × Memory)) : Prop :=
  ∃ status post, d.called host v m status post ∧ d.resume r v status post = out

def Dispatch.result (d : Dispatch) (p : Program s) (v : View) (status : W)
    (post : HaleMemory.Bytes) : HaleMemory.Bytes :=
  if status = d.success then post else p.update v post

/-- The handle, allocation and device write contract must agree for
every outcome, including a failure after only some bytes were touched. -/
def Dispatch.framed (d : Dispatch) (p : Program s) (host : Host)
    (v : View) (m : HaleMemory.Bytes) : Prop :=
  ∀ status post, d.called host v m status post →
    p.writes (view v) (memory m) (memory post)

def Dispatch.accurate (d : Dispatch) (p : Program s) (reports : List (Comparison p))
    (host : Host) (v : View) (m : HaleMemory.Bytes) (extra : Comparison p → Int × Int) : Prop :=
  ∀ post, d.called host v m d.success post → ∀ t ∈ reports,
    Error (p.observed t.field v m) ((Call.mk none post).word v t.field)
      (extra t).1 (extra t).2

/-- Keep independent facts available when the host contract is partial.
The error interval on failure concerns the recovered destination,
never the failed device's untrusted intermediate value. -/
structure Dispatched (l : Lower) (model : Model) (d : Dispatch)
    (r : Source.Routine s) (p : Program s) (expanded : Expr s.reads.length .word)
    (reports : List (Comparison p)) (complete : Bool) : Prop where
  source : Trajectory r p expanded reports complete
  handle : d.handle = s.widths.length
  ordered : d.reads = s.reads
  distinct : d.owner ≠ d.external ∧ d.owner ≠ d.fallback ∧ d.external ≠ d.fallback
  selected : Selected l model d.owner d.external ∧ Selected l model d.owner d.fallback ∧
    r.body.Calls (Selected l model) d.fallback
  derived : ∀ other, derivationOk l other = true →
    CallStep other d.owner d.external ∧ CallStep other d.owner d.fallback ∧
    r.body.Calls (CallStep other) d.fallback
  loads : ∀ port j, (port, some j) ∈ d.reads →
    ∃ n, s.widths[port]? = some (some n) ∧ j < n ∧
      ∀ v m, Fits s v → (view v).load (memory m) (port, some j) =
        BitVec.ofNat 64 (HaleMemory.readLE m ((v.base port).toNat + 8*j) 8)
  execution : ∀ host v m out, Fits s v → (d.run r host v m out ↔
    ∃ status post, d.called host v m status post ∧
      some (status, memory (d.result p v status post)) = out)
  frame : ∀ host v m, Fits s v → d.framed p host v m →
    ∀ status post, d.called host v m status post →
      let after := d.result p v status post
      p.writes (view v) (memory m) (memory after) ∧
      ∀ a ∈ p.stores, ∀ P c heap loans i, a.Placement (view v) P c heap loans i →
        Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
        Preserved a.inputShape (view v) (memory m) (memory after)
  device : ∀ host v m extra, Fits s v → d.accurate p reports host v m extra →
    ∀ post, d.called host v m d.success post → ∀ t ∈ reports,
      let x : W := eval (inputs s (view v) (memory m)) t.reference
      let y := BitVec.ofNat 64 (HaleMemory.readLE (d.result p v d.success post)
        (destination t.field v) 8)
      t.lo + (extra t).1 ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ t.hi + (extra t).2
  recovery : ∀ host v m, Fits s v → d.framed p host v m →
    ∀ status post, d.called host v m status post → status ≠ d.success →
    ∀ t ∈ reports, ∀ P c heap loans i, t.field.Placement (view v) P c heap loans i →
      let x : W := eval (inputs s (view v) (memory m)) t.reference
      let y := BitVec.ofNat 64 (HaleMemory.readLE (d.result p v status post)
        (destination t.field v) 8)
      t.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ t.hi

theorem dispatched {l : Lower} {model : Model} {d : Dispatch} {p : Program s}
    {r : Source.Routine s} {expanded : Expr s.reads.length .word}
    {reports : List (Comparison p)} {complete : Bool} {sites : List CallSite}
    (source : Trajectory r p expanded reports complete)
    (fallback : Source.Bound l model d.fallback sites r (fun _ codec m => p.run codec m)
      expanded p.update)
    (handle : d.handle = s.widths.length) (ordered : d.reads = s.reads)
    (distinct : d.owner ≠ d.external ∧ d.owner ≠ d.fallback ∧ d.external ≠ d.fallback)
    (invoke : Selected l model d.owner d.external)
    (retry : Selected l model d.owner d.fallback) :
    Dispatched l model d r p expanded reports complete := by
  refine ⟨source, handle, ordered, distinct, ⟨invoke, retry, fallback.selected⟩, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro other ok
    have edge : ∀ a b, Selected l model a b → CallStep other a b := by
      intro a b hit
      exact step_of_edge ((derivationOk_edges ok _).mp
        (call_edge_derived (List.mem_append_left _ hit.1))) rfl (by simp)
    exact ⟨edge _ _ invoke, edge _ _ retry, fallback.derived other ok⟩
  · intro port j hit
    rw [ordered] at hit
    obtain ⟨n, width, lt⟩ := inRange source.transfer.source.shape.1 hit
    exact ⟨n, width, lt, fun _ m fits => read m fits width lt⟩
  · intro host v m out fits
    have done : ∀ status post, d.resume r v status post =
        some (status, memory (d.result p v status post)) := by
      intro status post
      unfold Dispatch.resume Dispatch.result
      split
      · rfl
      · rw [source.execution.bytes v post fits]
        rfl
    simp only [Dispatch.run, done]
  · intro host v m fits contract status post call
    have writes : p.writes (view v) (memory m) (memory (d.result p v status post)) := by
      have first := contract status post call
      unfold Dispatch.result
      split
      · exact first
      have second := source.transfer.source.footprint _ (codec v) (memory post)
      rw [source.transfer.projection.after v post fits] at second
      intro x changed
      by_cases eq : memory post x = memory m x
      · exact second x (fun e => changed (e.trans eq))
      · exact first x eq
    refine ⟨writes, ?_⟩
    intro a member P c heap loans i place
    have bound := source.transfer.source.externalFrame _ _ _ writes a member P c heap loans i place
    have layout := Assignment.input_layout a place.1
    obtain ⟨live, owner, _, _⟩ :=
      source.transfer.source.preserved _ (codec v) (memory m) a member P c heap loans i place
    exact ⟨live, owner, layout.keeps bound⟩
  · intro host v m extra fits contract post call t hit
    have valid := source.transfer.device v m ⟨none, post⟩ extra fits (contract post call) t hit
    simp only [Dispatch.result, ite_true]
    exact valid _ rfl
  · intro host v m fits contract status post call failed t hit P c heap loans i place
    have bound := source.transfer.source.externalFrame _ _ _ (contract status post call)
      t.field (List.get_mem p.stores t.slot) P c heap loans i place
    have layout := Assignment.input_layout t.field place.1
    simp only [Dispatch.result, ite_eq_right failed]
    exact (source.transfer.outcome t hit v m fits).2.2.2.2 P c heap loans i post layout bound

end HaleIR.Buffer.Scatter
