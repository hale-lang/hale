/- Successful shared reservations. Keep the load, provider call, commit
   and release separate so that another worker can attempt acquisition
   in each interval. The single-agent model has no competing workers. -/
namespace HaleArena
open HaleMemory

inductive Gate where
  | mutex (offset : Nat)
  | singleAgent
  deriving DecidableEq

inductive Phase where
  | idle
  | entered (worker : Nat)
  | pending (worker : Nat) (snapshot : Pool) (size align : Nat)
  | supplied (worker : Nat) (snapshot : Pool) (size align : Nat) (fresh : Chunk)
  | stored (worker : Nat)

inductive Access where
  | enter (worker : Nat)
  | blocked (worker : Nat)
  | read (worker size align : Nat)
  | provide (worker capacity address : Nat)
  | store (worker pointer : Nat)
  | leave (worker : Nat)

def allowed (g : Gate) (w : Nat) : Prop :=
  match g with
  | .mutex _ => True
  | .singleAgent => w = 0

def miss (l : Layout) (cs : List Chunk) (n a : Nat) : Prop :=
  match cs with
  | [] => True
  | c::_ => Valid l c n a ∧ bump l c n a = none

structure Supply (l : Layout) (s : Pool) (n a : Nat) (fresh : Chunk) : Prop where
  needed : miss l s.chunks n a
  fits : s.policy.total + capacity s.policy n a < 2^l.bits
  power : ∃ k, alignment a = 2^k
  request : decideGrowth l s.policy n a = .request fresh.capacity
  provider : Provided l fresh fresh.capacity (s.chunks.map (extent l))

def consistent (l : Layout) (s : Pool) (phase : Phase) : Prop :=
  match phase with
  | .pending _ snapshot _ _ => snapshot = s
  | .supplied _ snapshot n a fresh => snapshot = s ∧ Supply l snapshot n a fresh
  | _ => True

def publish (s : Pool) (fresh : Chunk) (u total : Nat) :=
  Pool.mk {s.policy with total} ({fresh with used := u}::s.chunks)

-- The store uses the worker's snapshot. Consistency with the live
-- chain and its byte budget is a conclusion of serialization.
inductive Schedule (l : Layout) (g : Gate) : Pool → Phase → List Access → List Grant → Pool → Phase → Prop where
  | stop {s phase} : Schedule l g s phase [] [] s phase
  | enter {s w actions xs last finish} : allowed g w →
      Schedule l g s (.entered w) actions xs last finish →
      Schedule l g s .idle (.enter w :: actions) xs last finish
  | blocked {s phase actions xs last finish off w} : g = .mutex off → phase ≠ .idle →
      Schedule l g s phase actions xs last finish →
      Schedule l g s phase (.blocked w :: actions) xs last finish
  | read {s w n a actions xs last finish} :
      Schedule l g s (.pending w s n a) actions xs last finish →
      Schedule l g s (.entered w) (.read w n a :: actions) xs last finish
  | store {policy c cs w n a old snapshot tail p u actions xs last finish} :
      Valid l snapshot n a → bump l snapshot n a = some (p,u) →
      Schedule l g ⟨policy,{c with used := u}::cs⟩ (.stored w) actions xs last finish →
      Schedule l g ⟨policy,c::cs⟩ (.pending w ⟨old,snapshot::tail⟩ n a)
        (.store w p :: actions) (⟨w,n,a,p⟩ :: xs) last finish
  | provide {s snapshot w n a fresh actions xs last finish} : Supply l snapshot n a fresh →
      Schedule l g s (.supplied w snapshot n a fresh) actions xs last finish →
      Schedule l g s (.pending w snapshot n a)
        (.provide w fresh.capacity fresh.address :: actions) xs last finish
  | installHead {s snapshot w n a fresh p u total actions xs last finish} :
      install l snapshot.policy fresh n a = (p,u,total) →
      Schedule l g (publish s fresh u total) (.stored w) actions xs last finish →
      Schedule l g s (.supplied w snapshot n a fresh)
        (.store w p :: actions) (⟨w,n,a,p⟩ :: xs) last finish
  | leave {s w actions xs last finish} : Schedule l g s .idle actions xs last finish →
      Schedule l g s (.stored w) (.leave w :: actions) xs last finish

private theorem bumpRefines {l c n a p u} (ok : Valid l c n a) (step : bump l c n a = some (p,u)) :
    (reserve l c n a).stop ≤ l.base c + c.capacity ∧
    p = (reserve l c n a).start ∧ u = spent l c n a := by
  rw [simulates ok] at step
  split at step
  · rename_i h
    exact ⟨h, Prod.mk.inj (Option.some.inj step.symm)⟩
  · contradiction

theorem Supply.commit {l s n a fresh p u total} (ready : Supply l s n a fresh)
    (step : install l s.policy fresh n a = (p,u,total)) (w : Nat) :
    Step l s ⟨w,n,a,p⟩ (publish s fresh u total) := by
  have h := acquired ready.fits ready.power ready.request ready.provider
  rw [step] at h
  obtain ⟨ok,fit,b,accounted,_⟩ := h
  obtain ⟨_,hp,hu⟩ := bumpRefines ok b
  change p = _ at hp
  change u = _ at hu
  change total = _ at accounted
  subst p u total
  have exhaustedHead : exhausted l s.chunks n a := by
    intro c t hc
    have m := ready.needed
    rw [hc] at m
    exact (safe m.1).1.mp m.2
  have req := ready.request
  rw [budget ready.fits] at req
  exact .grow exhaustedHead req ready.provider ok fit

theorem serialize {l g s phase actions xs last finish} (run : Schedule l g s phase actions xs last finish)
    (valid : consistent l s phase) : Serial l s xs last ∧ consistent l last finish := by
  induction run with
  | stop => exact ⟨.nil,valid⟩
  | enter _ _ ih => exact ih trivial
  | blocked _ _ _ ih => exact ih valid
  | read _ ih => exact ih rfl
  | store ok step _ ih =>
    simp only [consistent,Pool.mk.injEq,List.cons.injEq] at valid
    obtain ⟨rfl,rfl,rfl⟩ := valid
    obtain ⟨fit,rfl,rfl⟩ := bumpRefines ok step
    exact ⟨.cons (.bump ok fit) (ih trivial).1,(ih trivial).2⟩
  | provide ready _ ih => exact ih ⟨valid,ready⟩
  | installHead step _ ih =>
    simp only [consistent] at valid
    obtain ⟨rfl,ready⟩ := valid
    exact ⟨.cons (ready.commit step _) (ih trivial).1,(ih trivial).2⟩
  | leave _ ih => exact ih trivial

/-- A reader acquiring a new head between its publication and the
    first cursor store observes exactly the post-store payload list. -/
theorem publish_view (l : Layout) (s : Pool) (fresh : Chunk) (u total : Nat) :
    (publish s fresh u total).view l = payload l fresh :: s.view l := rfl

/-- Split a run at acquisition, even inside a critical section.
    The continuation must resume from that same phase and snapshot. -/
def readers (l : Layout) (g : Gate) (s : Pool) (phase : Phase) : Prop :=
  ∀ actions xs last finish, Schedule l g s phase actions xs last finish →
    ReaderSafe l s xs last

theorem readers_checked {l g s phase} (valid : consistent l s phase) :
    readers l g s phase := by
  intro actions xs last finish run
  exact (serialize run valid).1.reader

def serialized (code : Option (Layout × Gate)) (l : Layout) (g : Gate) : Prop :=
  code = some (l,g) ∧ ∀ s actions xs last finish, Schedule l g s .idle actions xs last finish →
    Serial l s xs last ∧ consistent l last finish ∧ readers l g last finish ∧
    (Pool.sound l s → Pool.sound l last) ∧
    xs.Pairwise (fun a b => a.span.disjoint b.span) ∧
    (∀ r ∈ xs, Resident l r.span last.chunks ∧ r.pointer % alignment r.align = 0) ∧
    ∀ b, Resident l b s.chunks → Resident l b last.chunks ∧
      ∀ r ∈ xs, ∀ m x y, replace (replace m b x) r.span y = replace (replace m r.span y) b x

theorem serialized_checked {code : Option (Layout × Gate)} {l : Layout} {g : Gate}
    (decoded : code = some (l,g)) : serialized code l g := by
  refine ⟨decoded,?_⟩
  intro s actions xs last finish schedule
  obtain ⟨trace,valid⟩ := serialize schedule trivial
  refine ⟨trace,valid,readers_checked valid,trace.preserves,trace.safe.1,trace.safe.2,?_⟩
  intro b live
  have ⟨kept,apart⟩ := trace.frame b live
  exact ⟨kept,fun r hr => commute (apart r hr)⟩

end HaleArena
