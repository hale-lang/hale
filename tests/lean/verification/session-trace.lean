import Artifact
open HaleTrace

-- The linked wrapper of the keyed handler in session.hl, built for
-- Linux x86-64, and edits of it. The interpreter follows each one from
-- its entry. None is matched byte for byte.
private def wrapperBase := 172800
private def wrapper : List Nat := [65, 87, 65, 86, 83, 72, 131, 236, 16, 72, 137, 251, 72, 139, 63, 232, 236, 49, 0, 0, 73, 137, 199, 232, 84, 91, 2, 0, 73, 137, 198, 72, 131, 123, 32, 0, 117, 93, 128, 123, 8, 1, 116, 87, 72, 141, 5, 241, 105, 8, 0, 131, 56, 0, 116, 8, 72, 137, 223, 232, 192, 130, 5, 0, 72, 199, 68, 36, 8, 7, 0, 0, 0, 72, 139, 61, 224, 47, 6, 0, 72, 199, 4, 36, 0, 0, 0, 0, 72, 141, 53, 132, 170, 254, 255, 76, 141, 5, 74, 244, 255, 255, 72, 141, 84, 36, 8, 185, 8, 0, 0, 0, 65, 185, 7, 0, 0, 0, 232, 181, 196, 1, 0, 133, 192, 116, 80, 198, 67, 8, 1, 76, 137, 255, 232, 245, 53, 0, 0, 76, 137, 247, 232, 205, 108, 3, 0, 72, 139, 67, 48, 72, 133, 192, 116, 41, 72, 131, 248, 2, 117, 27, 72, 131, 187, 128, 0, 0, 0, 0, 116, 17, 72, 131, 123, 112, 0, 117, 10, 72, 137, 223, 232, 85, 213, 1, 0, 235, 8, 72, 137, 223, 232, 43, 245, 255, 255, 72, 131, 196, 16, 91, 65, 94, 65, 95, 195, 72, 141, 21, 123, 139, 254, 255, 49, 255, 49, 246, 232, 1, 35, 4, 0]

-- The dispatch routine, the root panic, the other routines the wrapper
-- calls and the address of the reply subject.
private def linked : Runtime :=
  ⟨288816, 444128, [185600, 327280, 534016, 186752, 397408, 293136, 170224], [85475]⟩

private def patch (bs : List Nat) (at_ : Nat) (new : List Nat) : List Nat :=
  bs.take at_ ++ new ++ bs.drop (at_ + new.length)

private def leaves : Tree → Nat × Nat × Nat
  | .step _ r => leaves r
  | .branch _ a b =>
    let (x,y,z) := leaves a
    let (u,v,w) := leaves b
    (x+u,y+v,z+w)
  | .ret _ => (1,0,0)
  | .halt => (0,1,0)
  | .stuck _ => (0,0,1)

-- Twenty paths return, two end in the root panic and none is stuck.
example : leaves (decodeSysV wrapperBase linked wrapper) = (20,2,0) := by decide +kernel
example : sessionSysV wrapperBase linked 32 8 7 wrapper = some ⟨7⟩ := by decide +kernel

-- Every run of the linked wrapper follows the live-session protocol,
-- whatever the registers at entry and whatever each load and call returns.
example (e : Env) :
    accepts (spec linked 7 ⟨((32 : Nat) : Int), ((8 : Nat) : Int), 7, 7⟩ e)
      ((decodeSysV wrapperBase linked wrapper).run 4 e 0 fun _ => 8).1
      ((decodeSysV wrapperBase linked wrapper).run 4 e 0 fun _ => 8).2 {} = true :=
  sessionSysV_runs (k := ⟨7⟩) (by decide +kernel) e

-- A run of the linked wrapper that returns is the session model's
-- worker: it makes the publications the model makes, each with the
-- handler's subject, payload and key, and the model ends with the
-- ledger set and the receiver released. The premises are a retired
-- word that read as zero and a marker that read as the model's ledger.
example (e : Env)
    (ret : ((decodeSysV wrapperBase linked wrapper).run 4 e 0 fun _ => 8).2 = .ret) :
    ∃ m, follow (spec linked 7 ⟨((32 : Nat) : Int), ((8 : Nat) : Int), 7, 7⟩ e)
        ((decodeSysV wrapperBase linked wrapper).run 4 e 0 fun _ => 8).1 {} = some m ∧
      ∀ (s : HaleSession.Machine) (w : Nat), s.phase = .held w →
        (∀ v, m.rv = some v → v = 0) → s.seen = (m.mv == some 1) →
        (served ⟨7⟩ s w).phase = .idle ∧ (served ⟨7⟩ s w).seen = true ∧
        (served ⟨7⟩ s w).replies =
          (publications (spec linked 7 ⟨((32 : Nat) : Int), ((8 : Nat) : Int), 7, 7⟩ e)
            ((decodeSysV wrapperBase linked wrapper).run 4 e 0 fun _ => 8).1).map (fun _ => 7) ++
            s.replies := by
  have h : accepts (spec linked 7 ⟨((32 : Nat) : Int), ((8 : Nat) : Int), 7, 7⟩ e)
      ((decodeSysV wrapperBase linked wrapper).run 4 e 0 fun _ => 8).1
      ((decodeSysV wrapperBase linked wrapper).run 4 e 0 fun _ => 8).2 {} = true :=
    sessionSysV_runs (k := ⟨7⟩) (by decide +kernel) e
  rw [ret] at h
  obtain ⟨m, hf, _, serves⟩ := run_serves ⟨7⟩ h
  exact ⟨m, hf, serves⟩

-- The protocol on its own, on runs written out by hand. The receiver
-- is at 4096, its retired word at +32 and its marker at +8.
private def proto : Spec :=
  ⟨4096, 32, 8, 100, 200, [300], [5000], 7, 7⟩
private def publication (result : W) : Did :=
  .call 100 [0, 5000, 9000, 8, 0, 7, 0] [(9000, 8, 7)] result

-- A run that reads nothing and returns is refused.
example : accepts proto [] .ret {} = false := by decide
-- Retired. Already set. Unset, published, delivered and stored.
example : accepts proto [.load 4128 8 1] .ret {} = true := by decide
example : accepts proto [.load 4128 8 0, .load 4104 1 1] .ret {} = true := by decide
example : accepts proto [.load 4128 8 0, .load 4104 1 0, publication 1, .store 4104 1 1] .ret {}
    = true := by decide
-- What those runs are to the session model. The unset run made one
-- publication, with the handler's arguments. The set run made none.
example : (publications proto
    [.load 4128 8 0, .load 4104 1 0, publication 1, .store 4104 1 1]).length = 1 := by decide
example : publications proto [.load 4128 8 0, .load 4104 1 1] = [] := by decide
example : (follow proto [.load 4128 8 0, .load 4104 1 0, publication 1, .store 4104 1 1] {}).map
    (fun m => (m.rv, m.mv, m.sent, m.stored)) = some (some 0, some 0, some 1, true) := by decide
-- The model's worker on an unset ledger publishes the payload once and
-- sets the ledger. On a set ledger it publishes nothing.
example (s : HaleSession.Machine) (held : s.phase = .held 3) (unset : s.seen = false) :
    (served ⟨7⟩ s 3).replies = 7 :: s.replies ∧ (served ⟨7⟩ s 3).seen = true := by
  simp [served, HaleSession.advance, held, unset]
example (s : HaleSession.Machine) (held : s.phase = .held 3) (set : s.seen = true) :
    (served ⟨7⟩ s 3).replies = s.replies ∧ (served ⟨7⟩ s 3).phase = .idle := by
  simp [served, HaleSession.advance, held, set]
-- A publication that failed, and then the root panic.
example : accepts proto [.load 4104 1 0, publication 0, .call 200 [] [] 0] .halt {} = true := by
  decide

-- The first read of the marker is the one that counts. A run that
-- reads it as unset, reads it again as set and returns without
-- publishing is refused.
example : accepts proto [.load 4104 1 0, .load 4104 1 1] .ret {} = false := by decide
-- The same for the retired word.
example : accepts proto [.load 4128 8 0, .load 4128 8 1] .ret {} = false := by decide
-- The root panic with no failed publication, and a return after it.
example : accepts proto [.load 4104 1 1, .call 200 [] [] 0] .ret {} = false := by decide
example : accepts proto [.load 4104 1 1, .call 200 [] [] 0] .halt {} = false := by decide
-- Anything after the root panic.
example : accepts proto [.load 4104 1 0, publication 0, .call 200 [] [] 0, .call 300 [] [] 0]
    .halt {} = false := by decide
-- A halt that the root panic did not cause.
example : accepts proto [.load 4104 1 0, publication 0] .halt {} = false := by decide
-- Published though the marker read as set, twice, with the wrong key,
-- or stored without a delivery.
example : accepts proto [.load 4104 1 1, publication 1, .store 4104 1 1] .ret {} = false := by
  decide
example : accepts proto [.load 4104 1 0, publication 1, publication 1, .store 4104 1 1] .ret {}
    = false := by decide
example : accepts proto [.load 4104 1 0, .call 100 [0, 5000, 9000, 8, 0, 8, 0] [(9000, 8, 7)] 1,
    .store 4104 1 1] .ret {} = false := by decide
example : accepts proto [.load 4104 1 0, publication 0, .store 4104 1 1] .ret {} = false := by
  decide

-- The check refuses a tree whose first byte load could be the marker
-- under another name, and one that calls the root panic and goes on.
example : check linked 7 ⟨32, 8, 7, 7⟩
    (.step (.load (.arg 6) 1) (.step (.load (.plus (.arg 7) 8) 1) (.ret (.arg 0)))) {} = false := by decide
example : check linked 7 ⟨32, 8, 7, 7⟩
    (.step (.load (.plus (.arg 7) 8) 1)
      (.branch ⟨1, .read 0, .lit 1, .eq⟩ (.step (.call 444128 [] []) (.ret (.arg 0))) (.stuck 0))) {} = false := by
  decide

-- Publishes when the marker is already set: JE at 42 becomes JNE.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 42 [0x75]) = none := by decide +kernel
-- Never stores the marker.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 127 [0x90,0x90,0x90,0x90]) = none := by
  decide +kernel
-- Stores the marker after a failed publication: the JE at 125 falls through.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 125 [0x74,0x00]) = none := by
  decide +kernel
-- Clears the marker in place of setting it.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 130 [0]) = none := by decide +kernel
-- A second publication where the reclaim call was. The edited wrapper
-- is still followed to the end on every path.
example : leaves (decodeSysV wrapperBase linked (patch wrapper 192 [0xe8,0x6b,0xc4,0x01,0x00])) =
    (20,2,0) := by decide +kernel
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 192 [0xe8,0x6b,0xc4,0x01,0x00]) = none := by
  decide +kernel
-- Another payload.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 69 [8]) = none := by decide +kernel
-- Another key.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 114 [9]) = none := by decide +kernel
-- A call to a routine the check does not know.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 59 [0xe8,0,0,0,0]) = none := by
  decide +kernel
-- The marker at another offset.
example : sessionSysV wrapperBase linked 32 16 7 wrapper = none := by decide +kernel
-- A subject that is not the reply's.
example : sessionSysV wrapperBase ⟨288816, 444128, linked.other, [85476]⟩ 32 8 7 wrapper = none := by
  decide +kernel
-- An instruction outside the set leaves a path stuck.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 9 [0x48,0x0f,0xaf]) = none := by
  decide +kernel
-- A wrapper that just returns publishes nothing and is no handler.
example : sessionSysV wrapperBase linked 32 8 7 [0xc3] = none := by decide +kernel
-- Skips the publication even when the marker is unset: JE at 42
-- becomes an unconditional jump to the same cleanup.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 42 [0xeb]) = none := by
  decide +kernel
-- Returns for a live receiver without reading the marker: the retired
-- test is the only guard left.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 36 [0xeb]) = none := by
  decide +kernel
-- The high half of the key, the seventh argument, is 1.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 84 [1]) = none := by
  decide +kernel
-- The retired word at another offset.
example : sessionSysV wrapperBase linked 40 8 7 wrapper = none := by decide +kernel
-- A jump to before the function leaves the window. It is not read as
-- a jump to the first instruction.
example : leaves (decodeSysV wrapperBase linked (patch wrapper 36 [0xeb,0x80])) = (0,0,1) := by
  decide +kernel
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 36 [0xeb,0x80]) = none := by
  decide +kernel
-- A compare with a negative imm8 is not read as a compare with the byte.
example : sessionSysV wrapperBase linked 32 8 7 (patch wrapper 35 [0xff]) = none := by
  decide +kernel

-- The same wrapper linked for macOS ARM64.
private def armBase := 4294972404
private def armWrapper : List Nat := [255, 3, 1, 209, 246, 87, 1, 169, 244, 79, 2, 169, 253, 123, 3, 169, 243, 3, 0, 170, 0, 0, 64, 249, 173, 10, 0, 148, 245, 3, 0, 170, 182, 136, 0, 148, 244, 3, 0, 170, 104, 18, 64, 249, 72, 3, 0, 181, 104, 34, 64, 57, 31, 5, 0, 113, 224, 2, 0, 84, 168, 40, 0, 240, 8, 241, 56, 145, 8, 1, 64, 185, 104, 0, 0, 52, 224, 3, 19, 170, 107, 65, 1, 148, 232, 0, 128, 82, 232, 7, 0, 249, 232, 35, 0, 208, 0, 181, 64, 249, 129, 28, 0, 176, 33, 248, 47, 145, 228, 255, 255, 240, 132, 0, 32, 145, 226, 35, 0, 145, 3, 1, 128, 82, 229, 0, 128, 82, 6, 0, 128, 210, 177, 105, 0, 148, 160, 3, 0, 52, 40, 0, 128, 82, 104, 34, 0, 57, 224, 3, 21, 170, 157, 11, 0, 148, 224, 3, 20, 170, 40, 207, 0, 148, 104, 26, 64, 249, 40, 1, 0, 180, 31, 9, 0, 241, 129, 1, 0, 84, 104, 66, 64, 249, 72, 1, 0, 180, 104, 58, 64, 249, 8, 1, 0, 181, 224, 3, 19, 170, 172, 109, 0, 148, 253, 123, 67, 169, 244, 79, 66, 169, 246, 87, 65, 169, 255, 3, 1, 145, 192, 3, 95, 214, 224, 3, 19, 170, 33, 253, 255, 151, 253, 123, 67, 169, 244, 79, 66, 169, 246, 87, 65, 169, 255, 3, 1, 145, 192, 3, 95, 214, 130, 28, 0, 176, 66, 0, 46, 145, 0, 0, 128, 210, 1, 0, 128, 210, 105, 151, 10, 148, 32, 0, 32, 212]
private def armLinked : Runtime :=
  ⟨4295080764, 4297749156,
   [4294983360, 4295112428, 4295301616, 4294984448, 4295184692, 4295084908, 4294969692],
   [4298714110]⟩

private def word (w : Nat) : List Nat :=
  [w % 256, w / 256 % 256, w / 65536 % 256, w / 16777216]

example : leaves (decodeARM armBase armLinked armWrapper) = (20,2,0) := by decide +kernel
example : sessionARM armBase armLinked 32 8 7 armWrapper = some ⟨7⟩ := by decide +kernel

example (e : Env) :
    accepts (spec armLinked 0 ⟨((32 : Nat) : Int), ((8 : Nat) : Int), 7, 7⟩ e)
      ((decodeARM armBase armLinked armWrapper).run 31 e 0 fun _ => 8).1
      ((decodeARM armBase armLinked armWrapper).run 31 e 0 fun _ => 8).2 {} = true :=
  sessionARM_runs (k := ⟨7⟩) (by decide +kernel) e

private def armPatch (index w : Nat) : List Nat :=
  armWrapper.take (4*index) ++ word w ++ armWrapper.drop (4*index+4)

-- Publishes when the marker is already set: B.EQ becomes B.NE.
example : sessionARM armBase armLinked 32 8 7 (armPatch 14 0x540002e1) = none := by decide +kernel
-- Never stores the marker.
example : sessionARM armBase armLinked 32 8 7 (armPatch 36 0xd503201f) = none := by decide +kernel
-- Clears the marker in place of setting it.
example : sessionARM armBase armLinked 32 8 7 (armPatch 35 0x52800008) = none := by decide +kernel
-- Stores the marker whatever the publication returned.
example : sessionARM armBase armLinked 32 8 7 (armPatch 34 0xd503201f) = none := by decide +kernel
-- A second publication where the reclaim call was, still followed to
-- the end on every path.
example : leaves (decodeARM armBase armLinked (armPatch 57 0x94006999)) = (20,2,0) := by
  decide +kernel
example : sessionARM armBase armLinked 32 8 7 (armPatch 57 0x94006999) = none := by decide +kernel
-- Another payload.
example : sessionARM armBase armLinked 32 8 7 (armPatch 21 0x52800108) = none := by decide +kernel
-- Another key.
example : sessionARM armBase armLinked 32 8 7 (armPatch 31 0x52800125) = none := by decide +kernel
-- Returns without restoring X19 and X20.
example : sessionARM armBase armLinked 32 8 7 (armPatch 52 0xd503201f) = none := by decide +kernel
-- The marker at another offset.
example : sessionARM armBase armLinked 32 16 7 armWrapper = none := by decide +kernel
-- A wrapper that just returns.
example : sessionARM armBase armLinked 32 8 7 (word 0xd65f03c0) = none := by decide +kernel
-- A branch to before the function, taken at entry with no frame, is
-- a tail call. Its target is no routine the wrapper may call.
example : leaves (decodeARM armBase armLinked (armPatch 0 0x17ffffff)) = (1,0,0) := by
  decide +kernel
example : sessionARM armBase armLinked 32 8 7 (armPatch 0 0x17ffffff) = none := by decide +kernel
-- The same branch with the frame in place is no tail call. It leaves
-- the window and the reader stops there.
example : leaves (decodeARM armBase armLinked (armPatch 2 0x17fffffd)) = (0,0,1) := by
  decide +kernel
example : sessionARM armBase armLinked 32 8 7 (armPatch 2 0x17fffffd) = none := by decide +kernel
-- Skips the publication even when the marker is unset: B.EQ becomes B.
example : sessionARM armBase armLinked 32 8 7 (armPatch 14 0x14000017) = none := by
  decide +kernel
-- The high half of the key, X6, is 1.
example : sessionARM armBase armLinked 32 8 7 (armPatch 32 0xd2800026) = none := by
  decide +kernel

-- A byte spill keeps one byte. MOV W8,#263 ; STRB W8,[SP] ; LDRB W8,[SP]
-- leaves 7 in W8, which then becomes the payload, while the key
-- register is given 263. The reply would carry 7 on the route for 263.
private def armSpill : List Nat :=
  armWrapper.take 72 ++ word 0xd503201f ++ word 0x528020e8 ++ word 0x390003e8 ++
    word 0x394003e8 ++ (armWrapper.drop 88).take 36 ++ word 0x528020e5 ++ armWrapper.drop 128

example : leaves (decodeARM armBase armLinked armSpill) = (15,1,0) := by decide +kernel
example : sessionARM armBase armLinked 32 8 263 armSpill = none := by decide +kernel
example : sessionARM armBase armLinked 32 8 7 armSpill = none := by decide +kernel
