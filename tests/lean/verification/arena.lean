import Artifact
open HaleArena

-- Two workers request 8 bytes from the same cursor. Worker 1 is
-- suspended between the other worker's read and store.
private def layout : Layout := ⟨64,40,8,16⟩
private def policy : Policy := ⟨false,64,64,128⟩
private def start : Chunk := ⟨1024,0,64⟩
private def initial : Pool := ⟨policy,[start]⟩

example : Schedule layout (.mutex 88) initial .idle
    [.enter 0,.read 0 8 8,.blocked 1,.store 0 1064,.leave 0,
     .enter 1,.read 1 8 8,.store 1 1072,.leave 1]
    [⟨0,8,8,1064⟩,⟨1,8,8,1072⟩] ⟨policy,[⟨1024,16,64⟩]⟩ .idle := by
  apply Schedule.enter
  · trivial
  apply Schedule.read
  apply Schedule.blocked (off := 88)
  · rfl
  · simp
  apply Schedule.store (u := 8)
  · exact ⟨by decide,by decide,by decide,⟨3,by decide⟩,by decide⟩
  · decide
  apply Schedule.leave
  apply Schedule.enter
  · trivial
  apply Schedule.read
  apply Schedule.store (u := 16)
  · exact ⟨by decide,by decide,by decide,⟨3,by decide⟩,by decide⟩
  · decide
  exact .leave .stop

-- Only the snapshot owner can commit.
example (w : Nat) (h : Schedule layout (.mutex 88) initial (.pending 0 initial 8 8)
    [.store w 1064] [⟨0,8,8,1064⟩] ⟨policy,[⟨1024,8,64⟩]⟩ (.stored 0)) : w = 0 := by
  cases h; rfl

example (last : Pool) (phase : Phase) : ¬ Schedule layout .singleAgent initial .idle
    [.enter 1] [] last phase := by
  intro h
  cases h with
  | enter admitted _ => exact (by simp [allowed] : ¬allowed .singleAgent 1) admitted

-- The second worker cannot reuse the earlier pointer after the cursor
-- has advanced, even if the new request is otherwise identical.
example (u : Nat) : bump layout {start with used := 8} 8 8 ≠ some (1064,u) := by
  rw [show bump layout {start with used := 8} 8 8 = some (1072,16) by decide]
  simp

example : decideGrowth layout ⟨true,64,64,0⟩ 8 8 = .fixed := by decide
example : decideGrowth layout ⟨false,64,64,127⟩ 8 8 = .overLimit := by decide
example : decideGrowth layout ⟨false,64,64,128⟩ 8 8 = .request 64 := by decide
example : decideGrowth layout ⟨false,64,64,0⟩ 72 8 = .request 80 := by decide

-- The old head is full. The new head is at a lower address. The
-- contender attempts entry while the provider result is outstanding.
private def full : Chunk := ⟨1024,64,64⟩
private def fresh : Chunk := ⟨512,0,64⟩
private def before : Pool := ⟨policy,[full]⟩

private theorem supplied : Supply layout before 8 8 fresh := by
  refine ⟨?_,by decide,⟨3,by decide⟩,by decide,?_⟩
  · exact ⟨⟨by decide,by decide,by decide,⟨3,by decide⟩,by decide⟩,by decide⟩
  · refine ⟨by decide,rfl,rfl,by decide,?_⟩
    intro b h
    simp only [before,List.map_cons,List.map_nil,List.mem_singleton] at h
    subst b
    exact .inr (by decide)

example : Schedule layout (.mutex 88) before .idle
    [.enter 0,.read 0 8 8,.provide 0 64 512,.blocked 1,.store 0 552,.leave 0,
     .enter 1,.read 1 8 8,.store 1 560,.leave 1]
    [⟨0,8,8,552⟩,⟨1,8,8,560⟩] ⟨{policy with total := 128},[⟨512,16,64⟩,full]⟩ .idle := by
  apply Schedule.enter
  · trivial
  apply Schedule.read
  apply Schedule.provide supplied
  apply Schedule.blocked (off := 88)
  · rfl
  · simp
  apply Schedule.installHead (u := 8) (total := 128)
  · decide
  apply Schedule.leave
  apply Schedule.enter
  · trivial
  apply Schedule.read
  apply Schedule.store (u := 16)
  · exact ⟨by decide,by decide,by decide,⟨3,by decide⟩,by decide⟩
  · decide
  exact .leave .stop

-- A provider cannot recycle a live chunk, even if the old cursor was
-- empty. The active chain includes headers as well as payload ranges.
example : ¬ Supply layout before 8 8 start := by
  intro h
  have sep := h.provider.separate (extent layout full) (by simp [before])
  simp [HaleMemory.Span.disjoint,HaleMemory.Span.stop,extent,layout,full,start] at sep

example (s : Pool) (phase : Phase) (xs : List Grant) :
    ¬ Schedule layout (.mutex 88) before (.supplied 0 before 8 8 fresh)
      [.store 1 552] xs s phase := by intro h; cases h

-- A lazy 32-bit arena starts without a head. Alignment is on the
-- absolute payload address, so this default request needs four padding
-- bytes after the 20-byte header.
private def small : Layout := ⟨32,20,4,8⟩
private def lazyPool : Pool := ⟨⟨false,64,0,64⟩,[]⟩
private def first : Chunk := ⟨2048,0,64⟩

example : Schedule small .singleAgent lazyPool .idle
    [.enter 0,.read 0 0 0,.provide 0 64 2048,.store 0 2072,.leave 0]
    [⟨0,0,0,2072⟩] ⟨⟨false,64,64,64⟩,[⟨2048,5,64⟩]⟩ .idle := by
  apply Schedule.enter
  · rfl
  apply Schedule.read
  apply Schedule.provide (fresh := first)
  · exact ⟨trivial,by decide,⟨3,by decide⟩,by decide,
      ⟨by decide,rfl,rfl,by decide,by simp [lazyPool]⟩⟩
  apply Schedule.installHead (u := 5) (total := 64)
  · decide
  exact .leave .stop

example (c : Chunk) : ¬ Supply layout ⟨{policy with limit := 127},[full]⟩ 8 8 c := by
  intro h
  have bad := h.request
  rw [show decideGrowth layout {policy with limit := 127} 8 8 = .overLimit by decide] at bad
  contradiction

-- A reader takes its snapshot while worker 0 has a provider response.
-- Another worker blocks and the new head is installed below the old one.
private theorem duringGrowth :
    ReaderSafe layout before [⟨0,8,8,552⟩] (publish before fresh 8 128) := by
  have ready : consistent layout before (.supplied 0 before 8 8 fresh) := ⟨rfl,supplied⟩
  apply readers_checked (g := .mutex 88) ready
    [.blocked 1,.store 0 552,.leave 0] _ _ .idle
  apply Schedule.blocked (off := 88)
  · rfl
  · simp
  exact .installHead (by decide) (.leave .stop)

-- A paused reader can resume from any link in the acquired chain.
example (k : Nat) : (before.view layout).drop k <:+ (publish before fresh 8 128).view layout :=
  duringGrowth.suffix k

-- The last byte of the old payload remains visible. The old view can
-- miss a newly published address, even one in unused capacity.
example : sharedContains (before.view layout) 1127 = true := by
  apply duringGrowth.found ⟨1120,8⟩ (.head (by decide) ⟨by decide,by decide⟩) 1127
  · decide
  · decide

example : sharedContains ((publish before fresh 8 128).view layout) 1127 = true :=
  duringGrowth.stable _ (by decide)

example : ∃ b ∈ (publish before fresh 8 128).view layout, b ∉ before.view layout ∧
    b.contains 615 ∧ ∃ r ∈ [Grant.mk 0 8 8 552], r.span.inside b :=
  duringGrowth.changed 615 (by decide) (by decide)

example (u : Nat) : (publish before fresh u 128).view layout =
    (publish before fresh 0 128).view layout := by rw [publish_view,publish_view]

-- Eight newer chunks force the old payload into the shared fallback.
private def longView := ((List.range 8).map fun i => payload layout ⟨2048+128*i,0,64⟩)
  ++ before.view layout

example : sharedContains longView 1064 = true := by decide
example : sharedContains longView 1063 = false := by decide
example : sharedContains longView 1128 = false := by decide
example : sharedContains longView 0 = false := by decide
