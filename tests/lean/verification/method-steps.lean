import Artifact
open HaleTrace
open HaleWord (W)

/-! What `respond` reads on trees built by hand: a word reply, a reply
chosen by a test, a record the method makes, and what it refuses. The
receiver arrives in register 0 and has one state word, at offset 8.
The argument arrives in register 1. -/

private def scope : List Cell := [.direct 8]

/-- Remember the word, store the argument, return what was there. -/
private def swap : Tree :=
  .step (.load (.plus (.arg 0) 8) 8)
    (.step (.store (.plus (.arg 0) 8) 8 (.arg 1)) (.ret (.read 0)))

example : respond .eight 0 [] [] scope [1] [] swap = some ([.arg 0], .word (.state 0)) := by
  decide +kernel

-- The obligation on that tree, in the analysis's own programs: the
-- state after is the argument and the reply is the state before.
example : Answers .eight 0 31 [] scope [1] [] swap
    (fun all => [Pos.arg 0].map fun q => q.eval (all.take scope.length) (all.drop scope.length))
    (fun all => (Reply.word (Pos.state 0)).map fun q =>
      q.eval (all.take scope.length) (all.drop scope.length)) :=
  answers_of_respond (calls := []) 31 (by decide +kernel)

/-- Store the argument and return nothing the analysis follows. -/
private def set : Tree :=
  .step (.store (.plus (.arg 0) 8) 8 (.arg 1)) (.step (.call 200 [] []) (.ret (.result 1)))

example : respond .eight 0 [200] [] scope [1] [] set = some ([.arg 0], .other) := by decide +kernel

-- A method whose step stores its argument repeats: the second of two
-- runs with the same argument leaves the word as the first left it.
example : Repeats .eight 0 31 [] scope [1] [] set := by
  refine Answers.repeats
    (answers_of_respond (calls := [200]) (st := [.arg 0]) (rp := .other) 31 (by decide +kernel)) ?_
  intro s a hs ha
  rcases s with _ | ⟨x, _ | ⟨_, _⟩⟩ <;> first | (simp [scope] at hs; done) | skip
  rcases a with _ | ⟨y, _ | ⟨_, _⟩⟩ <;> first | (simp at ha; done) | skip
  rfl

/-- Return the larger of the word and the argument. -/
private def larger : Tree :=
  .step (.load (.plus (.arg 0) 8) 8)
    (.branch ⟨8, .read 0, .arg 1, .lt⟩ (.ret (.arg 1)) (.ret (.read 0)))

-- Two outcomes that return different words are a choice by the test.
example : respond .eight 0 [] [] scope [1] [] larger =
    some ([.state 0], .word (.pick .lt (.state 0) (.arg 0) (.arg 0) (.state 0))) := by
  decide +kernel

/-- Store the argument, then return a one-word record that holds the
    old value. The record is made a second time where the first copy
    is not the caller's to keep, as a compiled method does. `100` and
    `101` allocate, and their second argument is the size. `200`
    answers whether the caller can keep a pointer. -/
private def record : Tree :=
  .step (.load (.plus (.arg 0) 8) 8)
    (.step (.store (.plus (.arg 0) 8) 8 (.arg 1))
      (.step (.call 100 [.arg 9, .lit 8, .lit 16] [])
        (.step (.store (.result 2) 8 (.read 0))
          (.step (.call 200 [.arg 9, .result 2] [])
            (.branch ⟨4, .result 4, .lit 0, .eq⟩
              (.step (.call 101 [.arg 9, .lit 8, .lit 16] [])
                (.step (.load (.result 2) 8)
                  (.step (.store (.result 5) 8 (.read 6)) (.ret (.result 5)))))
              (.ret (.result 2)))))))

-- Both outcomes return a fresh record with the same word, whichever
-- object it is in.
example : respond .eight 0 [200] [100, 101] scope [1] [] record =
    some ([.arg 0], .record [.state 0]) := by decide +kernel

-- A record returned before its word is stored is refused.
example : respond .eight 0 [200] [100, 101] scope [1] []
    (.step (.call 100 [.arg 9, .lit 8, .lit 16] []) (.ret (.result 0))) = none := by
  decide +kernel

-- So is a store past the end of the object,
example : respond .eight 0 [200] [100, 101] scope [1] []
    (.step (.call 100 [.arg 9, .lit 8, .lit 16] [])
      (.step (.store (.plus (.result 0) 8) 8 (.arg 1)) (.ret (.result 0)))) = none := by
  decide +kernel

-- a store to a word of the receiver that is not state,
example : respond .eight 0 [] [] scope [1] []
    (.step (.store (.plus (.arg 0) 16) 8 (.arg 1)) (.ret (.lit 0))) = none := by
  decide +kernel

-- a store to a word the caller handed over,
example : respond .eight 0 [] [] scope [] [(1, 0)]
    (.step (.store (.arg 1) 8 (.lit 3)) (.ret (.lit 0))) = none := by
  decide +kernel

-- a call to a routine of neither kind,
example : respond .eight 0 [] [100, 101] scope [1] [] record = none := by decide +kernel

-- and an allocation whose size is not a constant.
example : respond .eight 0 [200] [100, 101] scope [1] []
    (.step (.call 100 [.arg 9, .arg 1, .lit 16] [])
      (.step (.store (.result 0) 8 (.arg 1)) (.ret (.result 0)))) = none := by
  decide +kernel

/-! A request that arrives as a record: its pointer is in register 1,
and the method reads the record's first word. That word is an input
after the argument registers' words, of which there are none here. -/

/-- Store the request's word and return what was there. -/
private def take : Tree :=
  .step (.load (.arg 1) 8)
    (.step (.load (.plus (.arg 0) 8) 8)
      (.step (.store (.plus (.arg 0) 8) 8 (.read 0)) (.ret (.read 1))))

example : respond .eight 0 [] [] scope [] [(1, 0)] take = some ([.arg 0], .word (.state 0)) := by
  decide +kernel

-- A word of the request that was not listed is not followed, so a
-- method that stores it is refused.
example : respond .eight 0 [] [] scope [] [(1, 8)] take = none := by decide +kernel

-- Half of a listed word is not followed either.
example : respond .eight 0 [] [] scope [] [(1, 0)]
    (.step (.load (.arg 1) 4)
      (.step (.store (.plus (.arg 0) 8) 8 (.read 0)) (.ret (.lit 0)))) = none := by
  decide +kernel

/-! A method that can fail does not return its result. It returns
whether it failed and writes the error's number, four bytes, through
a pointer the caller hands it: here the one in register 2. -/

/-- Clear the word, unless it is zero already: then fail with error 3. -/
private def remove : Tree :=
  .step (.load (.plus (.arg 0) 8) 8)
    (.branch ⟨8, .read 0, .lit 0, .eq⟩
      (.step (.store (.arg 2) 4 (.lit 3)) (.ret (.lit 1)))
      (.step (.store (.plus (.arg 0) 8) 8 (.lit 0)) (.ret (.lit 0))))

-- The state, the flag and the slot are each a choice by the test. The
-- slot's word at entry is the input after the arguments, and it is
-- what the slot holds where the method succeeds.
example : dispatch .eight 0 [] [] scope [] [] [(2, .four)] remove =
    some ([.pick .eq (.state 0) (.lit 0) (.state 0) (.lit 0)],
      .word (.pick .eq (.state 0) (.lit 0) (.lit 1) (.lit 0)),
      [.pick .eq (.state 0) (.lit 0) (.lit 3) (.arg 0)]) := by
  decide +kernel

-- A store of another width through the slot is refused,
example : dispatch .eight 0 [] [] scope [] [] [(2, .eight)] remove = none := by decide +kernel

-- and so is a store through a pointer that is no slot.
example : dispatch .eight 0 [] [] scope [] [] [] remove = none := by decide +kernel

/-! The flag in a byte register. On x86-64 a failing method writes its
flag to the low byte of a register and returns that register's low
half, so the returned word has the flag in its low byte and bytes of
something else above it. `Term.low8` is that low byte as a term. -/

private def others : Term := .band (.arg 5) (.lit (2^64 - 256))
-- mov bpl,1 then mov eax,ebp: the low byte is 1 whatever RBP held.
example : (Term.band (.bor others (.lit 1)) (.lit (2^32 - 1))).low8 = .lit 1 := by decide +kernel
-- setl bl then mov eax,ebx: the low byte is the choice.
example : (Term.band (.bor others (.pick 8 .lt (.arg 6) (.arg 2) (.lit 1) (.lit 0)))
    (.lit (2^32 - 1))).low8 = .pick 8 .lt (.arg 6) (.arg 2) (.lit 1) (.lit 0) := by decide +kernel
-- A literal is cut to its byte.
example : (Term.lit 0x1ff).low8 = .lit 0xff := by decide +kernel
-- A flag joined to a word whose low byte was not cleared is no literal:
-- the low byte then depends on that word, and nothing is known of it.
example : (Term.bor (.arg 5) (.lit 1)).low8 = .bor (.band (.arg 5) (.lit 255)) (.lit 1) := by
  decide +kernel
-- What the cut term evaluates to is the low byte of the term, on a
-- register that holds anything.
example (e : Env) : (Term.bor others (.lit 1)).low8.eval 4 (fun _ => 8) e =
    (Term.bor others (.lit 1)).eval 4 (fun _ => 8) e &&& 255 :=
  Term.low8_eval 4 (fun _ => 8) e _

-- x86-64 code that returns its flag so: push rbp; xor ebp,ebp; test
-- rsi,rsi; je +3; mov bpl,1; mov eax,ebp; pop rbp; ret. Read with the
-- byte forms and cut to the low byte it returns 1 where RSI is not
-- zero, and 0 where it is.
private def flagged : List Nat :=
  [0x55, 0x31,0xed, 0x48,0x85,0xf6, 0x74,0x03, 0x40,0xb5,0x01, 0x89,0xe8, 0x5d, 0xc3]
private def returned : Tree → List Term
  | .ret v => [v]
  | .branch _ y n => returned y ++ returned n
  | .step _ rest => returned rest
  | _ => []
example : returned (followSysVBytes 4096 [] [] flagged).low8 = [.lit 0, .lit 1] := by
  decide +kernel
-- setne bl on a register that holds an argument: mov rbx is not needed,
-- RSI itself takes the byte. test rsi,rsi; setne sil; mov eax,esi; ret.
private def setFlag : List Nat := [0x48,0x85,0xf6, 0x40,0x0f,0x95,0xc6, 0x89,0xf0, 0xc3]
example : returned (followSysVBytes 4096 [] [] setFlag).low8 =
    [.pick 8 .eq (.arg 6) (.lit 0) (.lit 0) (.lit 1)] := by decide +kernel
-- Without the byte forms SETcc on a register that holds a word is not
-- read, as before.
example : returned (followSysV 4096 [] [] setFlag) = [] := by decide +kernel
