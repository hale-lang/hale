import HaleCore.Semantics

namespace HaleCore.Execution

/- A publication can outlive its sender. The queue can also contain
several copies of the same sender and concrete subject. Record reports
on removal, separately from delivery, which leaves the queue intact. -/
abbrev Message := Frame × List String

inductive Report where
  | completed
  | failed
deriving DecidableEq

/-- A finite prefix of the existing operational semantics. A report,
when present, concerns the publication removed in this step. -/
inductive Journal (P : Prog) : Config → Type where
  | start : Journal P {}
  | step {a b : Config} (prior : Journal P a) (event : Trans P a b)
      (report : Option Report) : Journal P b

variable {P : Prog} {a b c : Config} {m : Model}

theorem Journal.reachable (j : Journal P c) : Exec P c := by
  induction j with
  | start => exact .init
  | step _ event _ ih => exact .step ih event

/-- No execution is excluded by adding an observation channel. -/
theorem recorded (run : Exec P c) : Nonempty (Journal P c) := by
  induction run with
  | init => exact ⟨.start⟩
  | step _ e ih => obtain ⟨j⟩ := ih; exact ⟨.step j e none⟩

def pending (x : Message) (c : Config) := c.queue.count x

private theorem change (x : Message) (e : Trans P a b) :
    pending x b ≤ pending x a + 1 ∧ pending x a ≤ pending x b + 1 := by
  cases e <;> simp only [pending, List.count_cons, List.count_erase] <;> (try split) <;> omega

def Journal.posted (x : Message) : {c : Config} → Journal P c → Nat
  | _, .start => 0
  | b, .step (a := a) j _ _ =>
    j.posted x + if pending x a < pending x b then 1 else 0

def Journal.reports (x : Message) (outcome : Report) : {c : Config} → Journal P c → Nat
  | _, .start => 0
  | b, .step (a := a) j _ r =>
    j.reports x outcome + if pending x b < pending x a ∧ r = some outcome then 1 else 0

/-- The three declared causes of an unreported loss. A sending site must
use the exact subject id. A subscriber may have a wildcard pattern. -/
def Permits (L : Lower) (t : TopicRow) (x : Message) : Prop :=
  t.swallow = true ∨
  (∃ s ∈ L.sends, s.owner = x.1.fn ∧ s.subject = t.subject ∧ s.discard = true) ∨
  (∃ q ∈ L.subs, (L.pattern q.subject).matches x.2 = true ∧ q.shed = true)

/-- A runtime contract, independent of any particular claim. It allows
silent loss where the declared policy permits it. -/
def Journal.honors (t : TopicRow) (x : Message) : {c : Config} → Journal P c → Prop
  | _, .start => True
  | b, .step (a := a) j _ r =>
    j.honors t x ∧ (pending x b < pending x a → r = none → Permits P.lower t x)

def Balanced (x : Message) (j : Journal P c) : Prop :=
  j.posted x = pending x c + j.reports x .completed + j.reports x .failed

theorem account {t : TopicRow} {x : Message} {j : Journal P c}
    (safe : ¬ Permits P.lower t x) (policy : j.honors t x) : Balanced x j := by
  induction j with
  | start => rfl
  | @step a b prev event report ih =>
    obtain ⟨ok, removed⟩ := policy
    have prior := ih ok
    have bounds := change x event
    unfold Balanced at *
    simp only [Journal.posted, Journal.reports]
    by_cases lower : pending x b < pending x a
    · have sent : ¬ pending x a < pending x b := by omega
      cases report with
      | none => exact False.elim (safe (removed lower rfl))
      | some r => cases r <;> simp [lower, sent] <;> omega
    · simp only [lower, false_and, ite_false]
      split <;> omega

def uniqueTopics (L : Lower) : Bool :=
  L.topics.all fun s => L.topics.all fun t => s.topic != t.topic || s == t

/-- Absence of all three loss permissions on this wire is unconditional.
Balance of the observed counts also needs an honest runtime. -/
def Accounts (P : Prog) (id : Topic) : Prop :=
  (∃ t ∈ P.lower.topics, t.topic = id) ∧
  ∀ t ∈ P.lower.topics, t.topic = id → ∀ x : Message,
    (P.lower.pattern t.subject).matches x.2 = true →
      ¬ Permits P.lower t x ∧ ∀ {c : Config} (j : Journal P c), j.honors t x → Balanced x j

private theorem route {id : Topic}
    (hd : derivationOk P.lower m = true) (one : uniqueTopics P.lower = true)
    (row : ∃ r ∈ m.routes, r.topic = id ∧ r.lossless = true) :
    Accounts P id := by
  obtain ⟨r,hr,ht,ok⟩ := row
  rw [derivationOk_routes hd] at hr
  obtain ⟨t,member,eq⟩ := List.mem_map.mp hr
  subst r
  change t.topic = id at ht
  refine ⟨⟨t,member,ht⟩, ?_⟩
  intro u hu uid x hx
  have same := List.all_eq_true.mp (List.all_eq_true.mp one t member) u hu
  have eq : t = u := by simpa [ht,uid] using same
  subst u
  suffices safe : ¬ Permits P.lower t x from ⟨safe,fun _ h => account safe h⟩
  simp only [Route.lossless, Bool.and_eq_true, Bool.not_eq_true', List.isEmpty_iff] at ok
  rintro (swallow | ⟨s,hs,_,wire,discard⟩ | ⟨q,hq,matchq,shed⟩)
  · exact Bool.false_ne_true (ok.1.1.symm.trans swallow)
  · have absent := ok.2
    have site : s.owner ∈ canon ((P.lower.sends.filter (fun s =>
        s.subject == t.subject && s.discard)).map (·.owner)) := by
      simp only [canon, mem_dedupAdj, mem_sortBy]
      exact List.mem_map.mpr ⟨s,List.mem_filter.mpr ⟨hs, by simp [wire,discard]⟩,rfl⟩
    rw [absent] at site
    contradiction
  · have overlap := Pattern.overlaps_of_matches matchq hx
    have absent := ok.1.2
    have site : q.handler ∈ canon ((P.lower.subs.filter (fun q =>
        (P.lower.pattern q.subject).overlaps (P.lower.pattern t.subject) && q.shed)).map
        (·.handler)) := by
      simp only [canon, mem_dedupAdj, mem_sortBy]
      exact List.mem_map.mpr ⟨q,List.mem_filter.mpr ⟨hq, by simp [overlap,shed]⟩,rfl⟩
    rw [absent] at site
    contradiction

def Delivery (P : Prog) (m : Model) : Claim → Prop
  | .noSilentLoss t => Accounts P t
  | .noSilentLossGroup g => m.routesOf g ≠ [] ∧ ∀ t ∈ m.routesOf g, Accounts P t
  | _ => False

theorem topic_accounting {t : Topic}
    (hd : derivationOk P.lower m = true) (one : uniqueTopics P.lower = true)
    (law : Claim.holds m (.noSilentLoss t)) :
    Delivery P m (.noSilentLoss t) := route hd one law

theorem group_accounting {g : Group}
    (hd : derivationOk P.lower m = true) (one : uniqueTopics P.lower = true)
    (law : Claim.holds m (.noSilentLossGroup g)) :
    Delivery P m (.noSilentLossGroup g) :=
  ⟨law.1,fun t h => route hd one (law.2 t h)⟩

end HaleCore.Execution
