/- The shared branch of lotus_ptr_in_arena acquires the head once.
   Each published next link and capacity is immutable for this epoch.
   The reader never loads used, even on the just-published head. -/
namespace HaleArena
open HaleMemory

def payload (l : Layout) (c : Chunk) : Span := ⟨l.base c,c.capacity⟩

def Pool.view (l : Layout) (s : Pool) := s.chunks.map (payload l)

/-- The shared fallback continues from the ninth chunk without using
    the private arena's index. The arena itself is assumed live. -/
def sharedContains (view : List Span) (p : Nat) : Bool :=
  let hit := fun b : Span => decide (b.contains p)
  p != 0 && ((view.take 8).any hit || (view.drop 8).any hit)

theorem sharedContains_iff {view p} :
    sharedContains view p = true ↔ p ≠ 0 ∧ ∃ b ∈ view, b.contains p := by
  unfold sharedContains
  simp only [← List.any_append, List.take_append_drop, Bool.and_eq_true,
    bne_iff_ne, List.any_eq_true, decide_eq_true_eq]

theorem Resident.inPayload {l b cs} (live : Resident l b cs) :
    ∃ a ∈ cs.map (payload l), b.inside a := by
  induction live with
  | @head c cs cap h =>
    refine ⟨payload l c,by simp,?_⟩
    simp only [Span.inside,Span.stop,payload] at h ⊢
    omega
  | tail _ _ ih =>
    obtain ⟨a,mem,h⟩ := ih
    exact ⟨a,List.mem_cons_of_mem _ mem,h⟩

/-- Growth prepends one payload containing the grant. Bumps do not
    change any part of the list observable through the acquired head. -/
theorem Serial.published {l s xs t} (trace : Serial l s xs t) :
    ∃ added, t.view l = added ++ s.view l ∧
      ∀ b ∈ added, ∃ r ∈ xs, r.span.inside b := by
  induction trace with
  | nil => exact ⟨[],rfl,by simp⟩
  | cons move _ ih =>
    obtain ⟨added,eq,new⟩ := ih
    cases move with
    | bump _ _ =>
      refine ⟨added,eq,?_⟩
      intro b hb
      obtain ⟨r,hr,h⟩ := new b hb
      exact ⟨r,List.mem_cons_of_mem _ hr,h⟩
    | @grow s fresh w n a size _ _ _ ok fit =>
      refine ⟨added ++ [payload l fresh],?_,?_⟩
      · rw [List.append_assoc]; exact eq
      intro b hb
      rcases List.mem_append.mp hb with h|h
      · obtain ⟨r,hr,inside⟩ := new b h
        exact ⟨r,List.mem_cons_of_mem _ hr,inside⟩
      · obtain rfl := List.mem_singleton.mp h
        exact ⟨_,List.mem_cons_self .., Nat.le_trans (Nat.le_add_right _ _) (geometry ok).1,fit⟩

/-- A walk can pause after any number of links. A stale miss can turn
    into a hit only in a chunk added by a later growing reservation. -/
structure ReaderSafe (l : Layout) (s : Pool) (xs : List Grant) (t : Pool) : Prop where
  suffix : ∀ k, (s.view l).drop k <:+ t.view l
  found : ∀ b, Resident l b s.chunks → ∀ p, p ≠ 0 → b.contains p →
    sharedContains (s.view l) p = true
  stable : ∀ p, sharedContains (s.view l) p = true → sharedContains (t.view l) p = true
  changed : ∀ p, sharedContains (s.view l) p = false → sharedContains (t.view l) p = true →
    ∃ b ∈ t.view l, b ∉ s.view l ∧ b.contains p ∧ ∃ r ∈ xs, r.span.inside b

theorem Serial.reader {l s xs t} (trace : Serial l s xs t) : ReaderSafe l s xs t := by
  obtain ⟨added,eq,new⟩ := trace.published
  have tail : s.view l <:+ t.view l := ⟨added,eq.symm⟩
  refine ⟨fun k => (List.drop_suffix k _).trans tail,?_,?_,?_⟩
  · intro b live p nz hp
    obtain ⟨a,mem,h⟩ := live.inPayload
    exact sharedContains_iff.mpr ⟨nz,a,mem,Nat.le_trans h.1 hp.1,Nat.lt_of_lt_of_le hp.2 h.2⟩
  · intro p hit
    obtain ⟨nz,b,mem,h⟩ := sharedContains_iff.mp hit
    exact sharedContains_iff.mpr ⟨nz,b,tail.mem mem,h⟩
  · intro p miss hit
    obtain ⟨nz,b,mem,h⟩ := sharedContains_iff.mp hit
    have absent : b ∉ s.view l := by
      intro hb
      have yes := sharedContains_iff.mpr ⟨nz,b,hb,h⟩
      rw [miss] at yes
      contradiction
    refine ⟨b,mem,absent,h,new b ?_⟩
    rw [eq] at mem
    exact (List.mem_append.mp mem).resolve_right absent

end HaleArena
