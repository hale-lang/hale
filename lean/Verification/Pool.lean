/- The serial specification uses natural-number division, cumulative
   byte accounting and a list of live chunks, newest first. During an
   allocation epoch only the head's used cursor can change. -/
namespace HaleArena
open HaleMemory

structure Pool where
  policy : Policy
  chunks : List Chunk

def extent (l : Layout) (c : Chunk) : Span := ⟨c.address,l.header+c.capacity⟩

/-- A live allocation either precedes the current cursor or lives in a
    previous chunk, separate from every newer chunk including its header. -/
inductive Resident (l : Layout) (b : Span) : List Chunk → Prop where
  | head {c cs} : c.used ≤ c.capacity → b.inside ⟨l.base c,c.used⟩ → Resident l b (c::cs)
  | tail {c cs} : b.disjoint (extent l c) → Resident l b cs → Resident l b (c::cs)

theorem Resident.covered {l b cs} (live : Resident l b cs) :
    ∃ block ∈ cs.map (extent l), b.inside block := by
  induction live with
  | @head c cs cap h =>
    refine ⟨extent l c,by simp,?_⟩
    simp only [Span.inside,Span.stop,extent,Layout.base] at h ⊢
    omega
  | tail _ _ ih =>
    obtain ⟨block,mem,h⟩ := ih
    exact ⟨block,List.mem_cons_of_mem _ mem,h⟩

theorem Resident.protected {l b cs fresh size} (live : Resident l b cs)
    (provider : Provided l fresh size (cs.map (extent l))) :
    b.disjoint (extent l fresh) := by
  obtain ⟨block,mem,h⟩ := live.covered
  have sep := provider.separate block mem
  simp only [Span.disjoint,Span.inside,Span.stop,extent] at h sep ⊢
  omega

structure Grant where
  worker : Nat
  size : Nat
  align : Nat
  pointer : Nat

def Grant.span (r : Grant) : Span := ⟨r.pointer,nonzero r.size⟩
def spent (l : Layout) (c : Chunk) (n a : Nat) :=
  (reserve l c n a).stop - l.base c

def exhausted (l : Layout) (cs : List Chunk) (n a : Nat) : Prop :=
  ∀ c t, cs = c::t → l.base c + c.capacity < (reserve l c n a).stop

inductive Step (l : Layout) : Pool → Grant → Pool → Prop where
  | bump {policy cs c w n a} : Valid l c n a →
      (reserve l c n a).stop ≤ l.base c + c.capacity →
      Step l ⟨policy,c::cs⟩ ⟨w,n,a,(reserve l c n a).start⟩
        ⟨policy,{c with used := spent l c n a}::cs⟩
  | grow {s fresh w n a size} : exhausted l s.chunks n a →
      decision s.policy n a = .request size →
      Provided l fresh size (s.chunks.map (extent l)) →
      Valid l fresh n a → (reserve l fresh n a).stop ≤ l.base fresh + fresh.capacity →
      Step l s ⟨w,n,a,(reserve l fresh n a).start⟩
        ⟨{s.policy with total := s.policy.total+fresh.capacity},
          {fresh with used := spent l fresh n a}::s.chunks⟩

private theorem advance {l c n a cs} (ok : Valid l c n a)
    (fit : (reserve l c n a).stop ≤ l.base c + c.capacity) :
    let next := {c with used := spent l c n a}::cs
    Resident l (reserve l c n a) next ∧
    ∀ b, Resident l b (c::cs) → b.disjoint (reserve l c n a) ∧ Resident l b next := by
  have geo := geometry ok
  have cap : spent l c n a ≤ c.capacity := by unfold spent; omega
  have cursor : c.used ≤ spent l c n a := by
    unfold spent Span.stop; omega
  refine ⟨.head cap ?_,?_⟩
  · change l.base c ≤ _ ∧ _ ≤ l.base c + spent l c n a
    unfold spent; omega
  · intro b live
    cases live with
    | head _ inside =>
      change l.base c ≤ b.start ∧ b.stop ≤ l.base c + c.used at inside
      exact ⟨.inl (by omega),.head cap ⟨inside.1,by change b.stop ≤ l.base c + spent l c n a; omega⟩⟩
    | tail d prior =>
      refine ⟨?_,.tail d prior⟩
      simp only [extent,Span.disjoint,Span.stop,Layout.base] at d geo fit ⊢
      omega

theorem Step.keeps {l s r t} (move : Step l s r t) :
    Resident l r.span t.chunks ∧ r.pointer % alignment r.align = 0 ∧
    ∀ b, Resident l b s.chunks → b.disjoint r.span ∧ Resident l b t.chunks := by
  cases move with
  | @bump _ cs _ _ _ _ ok fit =>
    have ⟨new,keep⟩ := advance (cs := cs) ok fit
    exact ⟨new,(geometry ok).2.2.1,keep⟩
  | @grow s _ _ _ _ _ _ _ supplied ok fit =>
    have ⟨new,keep⟩ := advance (cs := s.chunks) ok fit
    exact ⟨new,(geometry ok).2.2.1,fun b h => keep b (.tail (h.protected supplied) h)⟩

inductive Serial (l : Layout) : Pool → List Grant → Pool → Prop where
  | nil {s} : Serial l s [] s
  | cons {s t r rs last} : Step l s r t → Serial l t rs last → Serial l s (r::rs) last

theorem Serial.frame {l s rs last} (trace : Serial l s rs last) (b : Span)
    (live : Resident l b s.chunks) :
    Resident l b last.chunks ∧ ∀ r ∈ rs, b.disjoint r.span := by
  induction trace with
  | nil => exact ⟨live,by simp⟩
  | cons move _ ih =>
    obtain ⟨sep,h⟩ := move.keeps.2.2 b live
    exact ⟨(ih h).1, List.forall_mem_cons.mpr ⟨sep,(ih h).2⟩⟩

theorem Serial.safe {l s rs last} (trace : Serial l s rs last) :
    rs.Pairwise (fun a b => a.span.disjoint b.span) ∧
    ∀ r ∈ rs, Resident l r.span last.chunks ∧ r.pointer % alignment r.align = 0 := by
  induction trace with
  | nil => simp
  | cons move rest ih =>
    have ⟨live,aligned,_⟩ := move.keeps
    have ⟨kept,apart⟩ := rest.frame _ live
    exact ⟨List.pairwise_cons.mpr ⟨apart,ih.1⟩,
      List.forall_mem_cons.mpr ⟨⟨kept,aligned⟩,ih.2⟩⟩

/-- Accounting covers payload capacities. The header is nevertheless
    part of each live block when checking non-overlap. -/
def Pool.sound (l : Layout) (s : Pool) : Prop :=
  s.policy.total = (s.chunks.map Chunk.capacity).sum ∧
  (s.policy.limit = 0 ∨ s.policy.total ≤ s.policy.limit) ∧
  (s.chunks.map (extent l)).Pairwise Span.disjoint ∧
  ∀ c ∈ s.chunks, 0 < c.address ∧ c.used ≤ c.capacity ∧ l.base c + c.capacity ≤ 2^l.bits

theorem empty_sound (l : Layout) (fixed : Bool) (standard limit : Nat) :
    Pool.sound l ⟨⟨fixed,standard,0,limit⟩,[]⟩ := by simp [Pool.sound]

theorem Step.preserves {l s r t} (move : Step l s r t) (healthy : Pool.sound l s) :
    Pool.sound l t := by
  obtain ⟨total,limit,apart,mapped⟩ := healthy
  cases move with
  | bump ok fit =>
    simp only [List.forall_mem_cons] at mapped
    exact ⟨total,limit,apart,List.forall_mem_cons.mpr
      ⟨⟨ok.live,by simp only [spent]; omega,ok.mapped⟩,mapped.2⟩⟩
  | @grow s fresh w n a size _ req supplied ok fit =>
    have allowed : s.policy.limit = 0 ∨ s.policy.total + fresh.capacity ≤ s.policy.limit := by
      simp only [decision] at req
      split at req
      · contradiction
      split at req
      · contradiction
      have exactSize := supplied.exactSize.trans (Decision.request.inj req).symm
      omega
    refine ⟨?_,allowed,List.pairwise_cons.mpr ⟨?_,apart⟩,List.forall_mem_cons.mpr
      ⟨⟨ok.live,by simp only [spent]; omega,ok.mapped⟩,mapped⟩⟩
    · simp only [List.map_cons,List.sum_cons]
      omega
    · intro b mem
      exact Or.symm (supplied.separate b mem)

theorem Serial.preserves {l s xs t} (run : Serial l s xs t) (healthy : Pool.sound l s) :
    Pool.sound l t := by
  induction run with
  | nil => exact healthy
  | cons move _ ih => exact ih (move.preserves healthy)

end HaleArena
