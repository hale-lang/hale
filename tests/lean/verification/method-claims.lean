import Artifact
open HaleTrace

/-! A claim about one invocation, on trees built by hand. The receiver
arrives in register 0 and has one state word, at offset 8. The argument
arrives in register 1. `Upholds` is the obligation a claim leaves on a
linked method: the relation holds between the words every run starts
with, the words it leaves and the reply it delivers. -/

private def scope : List Cell := [.direct 8]

/-- Remember the word, store the argument, return what was there. -/
private def swap : Tree :=
  .step (.load (.plus (.arg 0) 8) 8)
    (.step (.store (.plus (.arg 0) 8) 8 (.arg 1)) (.ret (.read 0)))

/-- The step the analysis reads off `swap`: the state after is the
    argument, and the reply is the state before. -/
private def stored (all : List W) : List W :=
  [Pos.arg 0].map fun q => q.eval (all.take scope.length) (all.drop scope.length)
private def replied (all : List W) : Reply W :=
  (Reply.word (Pos.state 0)).map fun q => q.eval (all.take scope.length) (all.drop scope.length)

private theorem swaps : Answers .eight 0 31 [] scope [1] [] swap stored replied :=
  answers_of_respond (calls := []) 31 (by decide +kernel)

/-- "The reply is the word that was stored, and the word stored after
    is the request": a claim over the old state, the request, the new
    state and the reply. -/
private def exchanged (all post : List W) (r : Reply W) : Prop :=
  match all, post, r with
  | [old, request], [new], .word reply => reply = old ∧ new = request
  | _, _, _ => False

-- The claim is proved of the step alone, and the tree that owes the
-- step upholds it on every run.
example : Upholds .eight 0 31 [] scope [1] [] swap exchanged := by
  refine swaps.upholds ?_
  intro s a hs ha
  rcases s with _ | ⟨old, _ | ⟨_, _⟩⟩ <;> first | (simp [scope] at hs; done) | skip
  rcases a with _ | ⟨request, _ | ⟨_, _⟩⟩ <;> first | (simp at ha; done) | skip
  simp [exchanged, stored, replied, scope, Reply.map, Pos.eval]

-- What the obligation says of one run, with nothing left folded: the
-- run returned the word the receiver held, and holds the request now.
example (e : Env) (m0 m' : Mem) (sep : Sep .eight (e.reg 0) m0 scope)
    (apart : Apart .eight (e.reg 0) m0 scope e [])
    (run : Lives .eight (e.reg 0) m0 scope [] [] (fun b => ∃ g ∈ ([] : List (Nat × Int)), b = givenAt e g)
      m0 (swap.run 31 e 0 fun _ => 8).1 m')
    (h : Upholds .eight 0 31 [] scope [1] [] swap exchanged) :
    swap.value 31 e 0 (fun _ => 8) = some (m0.word (e.reg 0 + 8)) ∧
      m'.word (e.reg 0 + 8) = e.reg 1 := by
  obtain ⟨r, delivered, claim⟩ := h e m0 m' sep apart run
  simp only [state, scope, inputs, List.map_cons, List.map_nil, List.cons_append,
    List.nil_append, exchanged] at claim
  cases r with
  | word v =>
    obtain ⟨reply, stored⟩ := claim
    simp only [Reply.delivered] at delivered
    refine ⟨?_, ?_⟩
    · rw [delivered, reply]; simp [Cell.addr]
    · simpa [Cell.addr] using stored
  | record ws => exact claim.elim
  | other => exact claim.elim

-- A claim the step does not satisfy has no proof by this route: the
-- step replies with the old word, not with the request.
example : ¬ ∀ s a : List W, s.length = scope.length → a.length = 1 →
    (fun all (_ : List W) (r : Reply W) => r = .word (all.getD 1 0))
      (s ++ a) (stored (s ++ a)) (replied (s ++ a)) := by
  intro h
  have := h [0] [1] rfl rfl
  simp [replied, scope, Reply.map, Pos.eval] at this
