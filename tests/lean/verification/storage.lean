import Artifact
open HaleMemory HaleWord

-- Read the pointer width and field location from the generated invocation.
private def blank : Receiver := ⟨64,513,32,true,fun _ => 0⟩
private def bits := (invoke_l0_m0 blank []).bits
private def off := (invoke_l0_m0 blank []).offs.head!
private def account : Receiver :=
  let m := replace blank.memory ⟨64,bits/8⟩ (octets 513)
  let m := replace m ⟨64+off+10,2⟩ (octets 0x1234)
  {blank with memory := scatter m 64 [off] [5]}

-- The call is inhabited. In particular, the header is in the heap.
example : ∃ t, account.call bits [off] 1 code_l0_m0 [17] = some t ∧
    t.ready bits [off] ∧ t.words [off] = [22] ∧
    readLE t.memory (64+off+10) 2 = 0x1234 := by
  obtain ⟨t,called,ready,words,frame,_⟩ :=
    storage_l0_m0 account 5 17 (by decide +kernel) (by decide +kernel)
  refine ⟨t,called,ready,words,?_⟩
  have same := (frame ⟨64+off+10,2⟩ (by
    intro x hx
    simp only [List.mem_singleton] at hx
    subst x
    right
    decide +kernel)).1
  exact same.trans (by decide +kernel)

example : blank.ready bits [off] = false := by decide +kernel
example : ({account with arena := 514} : Receiver).ready bits [off] = false := by decide +kernel
example : ({account with capacity := off+7} : Receiver).ready bits [off] = false := by decide +kernel
example : ({account with base := 65} : Receiver).ready bits [off] = false := by decide +kernel
example : ¬distinct [8,12] := by decide
example : ¬apart 64 [off] ⟨64+off+7,2⟩ := by
  intro h
  have d := h off (by simp)
  simp only [Span.disjoint,Span.stop,cell] at d
  omega

-- Two views of one arena, with independent inputs and a shared byte heap.
private def other : Receiver := {account with base := 96}

example (m : Bytes) :
    ((invoke_l0_m0 account [17]).run m).bind (invoke_l0_m0 other [19]).run =
    ((invoke_l0_m0 other [19]).run m).bind (invoke_l0_m0 account [17]).run := by
  apply exchange_l0_m0
  simp only [Invocation.independent, separate, apart, invoke_l0_m0,
    List.mem_singleton, forall_eq, Span.disjoint, Span.stop, cell]
  decide +kernel

example : ¬(invoke_l0_m0 account [17]).independent (invoke_l0_m0 account [19]) := by
  intro h
  have bad := h.1 off (by exact List.mem_singleton.mpr rfl) off (by exact List.mem_singleton.mpr rfl)
  simp only [Span.disjoint,Span.stop,cell,invoke_l0_m0] at bad
  omega
