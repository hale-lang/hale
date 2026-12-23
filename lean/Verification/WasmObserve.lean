/- A projection of the shared byte replay to one live word. Prefix
   loads and the last store are independent facts. In particular, a
   receipt allocation need only be protected after it is initialized. -/
namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

def Preserves (keep : Mem → Mem → Prop) (p : W) : Prop :=
  ∀ m n, keep m n → n.word p = m.word p

def Away (p : W) : List Did → Prop
  | [] => True
  | .store a k _ :: ds => k = 8 ∧ apartW a p ∧ Away p ds
  | _ :: ds => Away p ds

theorem untouched {keep : Mem → Mem → Prop} {m n : Mem} {p : W} {ds : List Did}
    (run : Replay keep m ds n) (frame : Preserves keep p) (away : Away p ds) :
    n.word p = m.word p := by
  induction run with
  | done => rfl
  | load _ _ ih => exact ih away
  | call kept _ ih => exact (ih away).trans (frame _ _ kept)
  | store rest ih =>
    simp only [Away] at away
    obtain ⟨rfl,sep,tail⟩ := away
    exact (ih tail).trans (Mem.word_write_apart _ _ sep)

/-- If a caller-owned output word is initialized, the remaining
    runtime calls preserve that word. The original replay models all
    stores, including writes by the method after initialization. -/
def AfterWrite (p : W) (ds : List Did) (n : Mem) : Prop :=
  ∀ xs v ys, ds = xs ++ .store p 8 v :: ys →
    ∃ m, Replay (fun a b => b.word p = a.word p) m (.store p 8 v :: ys) n

-- The local sequence of values seen at one word, leaving all other
-- loads and call results unconstrained.
def Flow (p v : W) : List Did → W → Prop
  | [], out => out = v
  | .load q k x :: ds, out =>
    (q = p → x = v &&& mask k) ∧ Flow p v ds out
  | .call .. :: ds, out => Flow p v ds out
  | .store q _ x :: ds, out => Flow p (if q = p then x else v) ds out

def Whole (p : W) : List Did → Prop
  | [] => True
  | .store q k _ :: ds => k = 8 ∧ (q = p ∨ apartW q p) ∧ Whole p ds
  | _ :: ds => Whole p ds

theorem flow {keep : Mem → Mem → Prop} {m n : Mem} {p : W} {ds : List Did}
    (run : Replay keep m ds n) (frame : Preserves keep p) (whole : Whole p ds) :
    Flow p (m.word p) ds (n.word p) := by
  induction run with
  | done => rfl
  | load read _ ih =>
    rw [Flow]
    exact ⟨fun same => by subst same; exact read, ih whole⟩
  | call kept _ ih =>
    rw [Flow, ← frame _ _ kept]
    exact ih whole
  | @store m _ a k v _ _ ih =>
    simp only [Whole] at whole
    obtain ⟨rfl,sep,tail⟩ := whole
    have h := ih tail
    rw [Flow]
    split
    · rename_i eq
      subst eq
      rwa [Mem.word_write] at h
    · rename_i ne
      rwa [Mem.word_write_apart _ _ (sep.resolve_left ne)] at h

/-- Once a complete word has been initialized, subsequent reads and
    any returned value follow from stores and the runtime frame. -/
theorem output_flow {p v : W} {n : Mem} {ds xs ys : List Did}
    (frame : AfterWrite p ds n) (start : ds = xs ++ .store p 8 v :: ys)
    (whole : Whole p ys) : Flow p v ys (n.word p) := by
  obtain ⟨m,post⟩ := frame xs v ys start
  cases post with
  | store rest =>
    have h := flow rest (fun _ _ h => h) whole
    rwa [Mem.word_write] at h

-- Pointer and argument reads before any stores are independently
-- observable, including a four-byte slot adjacent to another field.
def Before (p : W) (width : Nat) (v : W) : List Did → Prop
  | [] => True
  | .store .. :: _ => True
  | .call .. :: ds => Before p width v ds
  | .load q k x :: ds => (q = p → k = width → x = v) ∧ Before p width v ds

theorem before {keep : Mem → Mem → Prop} {m n : Mem} {p : W} {width : Nat} {ds : List Did}
    (run : Replay keep m ds n)
    (frame : ∀ x y, keep x y → y.word p &&& mask width = x.word p &&& mask width) :
    Before p width (m.word p &&& mask width) ds := by
  induction run with
  | done | store => trivial
  | call kept _ ih => rw [Before, ← frame _ _ kept]; exact ih
  | load read _ ih => exact ⟨by intro a b; subst a; subst b; exact read,ih⟩

def Written (p : W) (out : W) : List Did → Prop
  | [] => False
  | .store q k v :: ds =>
    if q = p then k = 8 ∧ Flow p v ds out else Written p out ds
  | _ :: ds => Written p out ds

theorem written {p : W} {n : Mem} {ds : List Did}
    (frame : AfterWrite p ds n) (whole : Whole p ds)
    (some_write : ∃ x, Did.store p 8 x ∈ ds) : Written p (n.word p) ds := by
  induction ds with
  | nil => simp at some_write
  | cons d ds ih =>
    have tail : AfterWrite p ds n :=
      fun xs v ys h => frame (d :: xs) v ys (by simp [h])
    cases d with
    | load | call =>
      apply ih tail whole
      simpa using some_write
    | store q k v =>
      simp only [Whole] at whole
      rw [Written]
      split
      · rename_i eq
        subst q
        obtain ⟨rfl,_,fit⟩ := whole
        exact ⟨rfl,output_flow frame (xs := []) rfl fit⟩
      · rename_i ne
        apply ih tail whole.2.2
        simpa [Ne.symm ne] using some_write


-- A pointer slot occupies four bytes. Even if the following four
-- bytes change, the pointer still denotes the same child.
abbrev misses (a p : W) : Prop := apartP .four a p

theorem unchanged {keep : Mem → Mem → Prop} {m n : Mem} {p : W} {ds : List Did}
    (run : Replay keep m ds n)
    (frame : ∀ a b, keep a b → b.word p &&& mask 4 = a.word p &&& mask 4)
    (sep : ∀ q k v, Did.store q k v ∈ ds → k = 8 ∧ misses q p) :
    n.word p &&& mask 4 = m.word p &&& mask 4 := by
  induction run with
  | done => rfl
  | load _ _ ih => exact ih fun q k v h => sep q k v (List.mem_cons_of_mem _ h)
  | call kept _ ih =>
    exact (ih fun q k v h => sep q k v (List.mem_cons_of_mem _ h)).trans (frame _ _ kept)
  | @store m _ a k v _ _ ih =>
    obtain ⟨rfl,d⟩ := sep a k v List.mem_cons_self
    exact (ih fun q k x h => sep q k x (List.mem_cons_of_mem _ h)).trans (Mem.pointer_write_apart m .four v d)
end HaleWasm.Trace

namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

-- Give each runtime call its frame on the very memory it receives.
-- No restriction is imposed on the initial contents of a fresh reply.
def protect (keep : Mem → Mem → Prop) (written : List W) (a b : Mem) : Prop :=
  keep a b ∧ ∀ p ∈ written, b.word p = a.word p

def touch (written : List W) : Did → List W
  | .store p 8 _ => p :: written
  | _ => written

inductive Steps (keep : Mem → Mem → Prop) : List W → Mem → List Did → Mem → Prop
  | done (ps : List W) (m : Mem) : Steps keep ps m [] m
  | next {ps : List W} {m mid n : Mem} {d : Did} {ds : List Did} :
      Replay (protect keep ps) m [d] mid →
      Steps keep (touch ps d) mid ds n → Steps keep ps m (d :: ds) n

variable {keep : Mem → Mem → Prop} {m n : Mem} {ds : List Did} {ps : List W}

theorem chain {k f : Mem → Mem → Prop} {mid : Mem} {d : Did}
    (h : Replay k m [d] mid) (weaken : ∀ a b, k a b → f a b)
    (tail : Replay f mid ds n) : Replay f m (d :: ds) n := by
  cases h with
  | load read r => cases r; exact .load read tail
  | store r => cases r; exact .store tail
  | call ok r => cases r; exact .call (weaken _ _ ok) tail

theorem Steps.replay (steps : Steps keep ps m ds n) : Replay keep m ds n := by
  induction steps with
  | done => exact .done _
  | next h _ ih => exact chain h (fun _ _ a => a.1) ih

theorem Steps.kept {p : W} (steps : Steps keep ps m ds n) (mem : p ∈ ps) :
    Replay (fun a b => b.word p = a.word p) m ds n := by
  induction steps with
  | done => exact .done _
  | @next ps m mid n d ds h _ ih =>
    apply chain h (fun _ _ a => a.2 p mem)
    apply ih
    unfold touch
    split
    · exact List.mem_cons_of_mem _ mem
    · exact mem

theorem Steps.initialized (steps : Steps keep ps m ds n) (p : W) : AfterWrite p ds n := by
  intro xs v ys eq
  subst ds
  induction xs generalizing m ps with
  | nil =>
    cases steps with
    | next first rest =>
      refine ⟨m, ?_⟩
      cases first with
      | store r =>
        cases r
        exact .store (rest.kept List.mem_cons_self)
  | cons d xs ih =>
    cases steps with
    | next _ rest => exact ih rest

end HaleWasm.Trace
