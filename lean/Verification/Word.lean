/- Shared word semantics for arena and callback entries. An entry returns a single
   64-bit word. A rejected decode or a host transition cannot supply a
   value certificate. All arithmetic wraps, including multiplication. -/
namespace HaleWord

abbrev W := BitVec 64

inductive Cmp where
  | eq | ne | lt | le | gt | ge

def Cmp.select (op : Cmp) (a b x y : W) : W :=
  match op with
  | .eq => if a = b then x else y
  | .ne => if a ≠ b then x else y
  | .lt => if a.toInt < b.toInt then x else y
  | .le => if a.toInt ≤ b.toInt then x else y
  | .gt => if a.toInt > b.toInt then x else y
  | .ge => if a.toInt ≥ b.toInt then x else y

/-- BIC with ASR #63, or SAR followed by ANDN on System V. -/
def clearNegative (x : W) : W := x &&& ~~~(x.sshiftRight 63)

@[simp] theorem clearNegative_eq (x : W) :
    clearNegative x = if x.toInt ≥ 0 then x else 0 := by
  unfold clearNegative BitVec.sshiftRight
  rw [Int.shiftRight_eq_div_pow]
  have lo := BitVec.le_toInt x
  have hi := BitVec.toInt_lt (x:=x)
  split
  · rw [show x.toInt / (↑(2^63 : Nat) : Int) = 0 by omega]
    exact BitVec.and_allOnes
  · rw [show x.toInt / (↑(2^63 : Nat) : Int) = -1 by omega, show BitVec.ofInt 64 (-1) = ~~~(0:W) by decide]
    simp

inductive Expr where
  | clip (x : Expr)
  | pick (op : Cmp) (a b yes no : Expr)
  | input (index : Nat)
  | lit (n : W)
  | add (x y : Expr)
  | sub (x y : Expr)
  | mul (x y : Expr)
  | band (x y : Expr)
  | bor (x y : Expr)
  | bxor (x y : Expr)
  | shl (x : Expr) (amount : Nat)
  | shr (x : Expr) (amount : Nat)
  | host

/-- Decoders introduce inputs only below the declared arity. Value proofs
    supply exactly that many words. Totality also permits zero padding. -/
def Expr.eval (arg : List W) : Expr → Option W
  | .clip e => (e.eval arg).map clearNegative
  | .input i => some (arg.getD i 0)
  | .lit n => some n
  | .add p q => do return (← p.eval arg) + (← q.eval arg)
  | .sub p q => do return (← p.eval arg) - (← q.eval arg)
  | .mul p q => do return (← p.eval arg) * (← q.eval arg)
  | .band p q => do return (← p.eval arg) &&& (← q.eval arg)
  | .bor p q => do return (← p.eval arg) ||| (← q.eval arg)
  | .bxor p q => do return (← p.eval arg) ^^^ (← q.eval arg)
  | .shl p k => do return (← p.eval arg) <<< k
  | .shr p k => do return (← p.eval arg) >>> k
  | .pick op a b x y => do
    return op.select (← a.eval arg) (← b.eval arg) (← x.eval arg) (← y.eval arg)
  | .host => none

def Expr.hostFree : Expr → Bool
  | .clip e | .shl e _ | .shr e _ => e.hostFree
  | .input _ | .lit _ => true
  | .add p q | .sub p q | .mul p q | .band p q | .bor p q | .bxor p q =>
    p.hostFree && q.hostFree
  | .pick _ a b x y => a.hostFree && b.hostFree && x.hostFree && y.hostFree
  | .host => false

def run (code : Option Expr) (arg : List W) := code.bind (Expr.eval arg)
def noHost (code : Option Expr) := code.any Expr.hostFree = true

theorem total (code : Option Expr) (h : noHost code) (x : List W) :
    ∃ y, run code x = some y := by
  cases code with
  | none => contradiction
  | some e =>
    change e.hostFree = true at h
    change ∃ y, e.eval x = some y
    induction e with
    | input _ | lit _ | host => simp_all [Expr.eval, Expr.hostFree]
    | shr e k ih =>
      obtain ⟨w,hw⟩ := ih h
      exact ⟨w >>> k, by simp [Expr.eval,hw]⟩
    | shl e k ih =>
      obtain ⟨w,hw⟩ := ih h
      exact ⟨w <<< k, by simp [Expr.eval,hw]⟩
    | clip e ih =>
      obtain ⟨w,hw⟩ := ih h
      exact ⟨clearNegative w, by simp [Expr.eval,hw]⟩
    | pick op a b x y ha hb hx hy =>
      simp [Expr.hostFree] at h
      obtain ⟨u,hu⟩ := ha h.1.1.1
      obtain ⟨v,hv⟩ := hb h.1.1.2
      obtain ⟨p,hp⟩ := hx h.1.2
      obtain ⟨q,hq⟩ := hy h.2
      simp [Expr.eval, hu, hv, hp, hq]
    | add p q hp hq | sub p q hp hq | mul p q hp hq | band p q hp hq | bor p q hp hq
        | bxor p q hp hq =>
      simp [Expr.hostFree] at h
      obtain ⟨a, ha⟩ := hp h.1
      obtain ⟨b, hb⟩ := hq h.2
      simp [Expr.eval, ha, hb]

/-- The admitted data path has no input-dependent address or branch.
    Each trace entry is the instruction's byte position (relative to
    the end of the window on native). A Wasm prologue may observe
    public state before the argument is forwarded. -/
structure Entry where
  value : Expr
  trace : List Nat
  startup : Nat := 0

def Entry.atPC (e : Entry) (pc : Nat) := {e with trace := pc :: e.trace}

/-- Control and address leakage only. Any initializer trace is shared
    between runs with the same public state and schedule. -/
def execute (e : Entry) (startupTrace : List Nat) (x : List W) : Option (W × List Nat) := do
  let result ← e.value.eval x
  return (result, startupTrace ++ e.trace)

def secure (code : Option Entry) : Prop :=
  ∃ e, code = some e ∧ ∀ (startupTrace : List Nat) (x y : List W),
    ∃ p q t, execute e startupTrace x = some (p,t) ∧ execute e startupTrace y = some (q,t)

theorem secure_of_quiet (code : Option Entry)
    (h : noHost (code.map Entry.value)) : secure code := by
  cases code with
  | none => contradiction
  | some e =>
    refine ⟨e, rfl, ?_⟩
    intro startupTrace x y
    obtain ⟨p,hp⟩ := total _ h x
    obtain ⟨q,hq⟩ := total _ h y
    change e.value.eval x = some p at hp
    change e.value.eval y = some q at hq
    exact ⟨p,q,startupTrace ++ e.trace, by simp [execute,hp], by simp [execute,hq]⟩

def within (code : Option Entry) (limit step delay : Nat) : Prop :=
  ∃ e, code = some e ∧ ∀ (startupTrace : List Nat) (x : List W), startupTrace.length ≤ e.startup →
    ∃ p t, execute e startupTrace x = some (p,t) ∧ delay + step * t.length ≤ limit

theorem within_of_cost (code : Option Entry) (limit step delay : Nat)
    (h : noHost (code.map Entry.value))
    (cost : code.any (fun e => delay + step * (e.startup + e.trace.length) ≤ limit) = true) :
    within code limit step delay := by
  cases code with
  | none => contradiction
  | some e =>
    refine ⟨e, rfl, ?_⟩
    intro startupTrace x hlen
    obtain ⟨p,hp⟩ := total _ h x
    change e.value.eval x = some p at hp
    refine ⟨p, startupTrace ++ e.trace, by simp [execute,hp], ?_⟩
    simp at cost
    rw [List.length_append]
    exact Nat.le_trans (Nat.add_le_add_left (Nat.mul_le_mul_left step (Nat.add_le_add_right hlen _)) _) cost

/-- A step claim uses no premise about clock rate or scheduling. -/
def boundedSteps (code : Option Entry) (limit : Nat) := within code limit 1 0

/-- Any per-step and scheduling bounds can be applied after replay. -/
theorem within_of_steps {code : Option Entry} {limit : Nat}
    (h : boundedSteps code limit) (step delay : Nat) :
    within code (delay + step * limit) step delay := by
  obtain ⟨e,hcode,h⟩ := h
  refine ⟨e,hcode,?_⟩
  intro startupTrace x hlen
  obtain ⟨p,t,he,ht⟩ := h startupTrace x hlen
  simp only [Nat.one_mul, Nat.zero_add] at ht
  exact ⟨p,t,he,Nat.add_le_add_left (Nat.mul_le_mul_left step ht) delay⟩

/-- Source of the arena at a legal entry. On internal calls this is
    argument zero, on native re-entry the thread-local slot, on public
    Wasm entry the persistent program arena established by _hale_start.
    The premise describes an existing, live arena. We do not prove that
    allocation or initialization succeeds. -/
inductive ABI where
  | hale64 | hale32 | callback | wasm

structure Runtime where
  caller : W
  tls : W
  program : BitVec 32

def ABI.live (abi : ABI) (rt : Runtime) : Prop :=
  match abi with
  | .hale64 => rt.caller ≠ 0
  | .hale32 => rt.caller ≠ 0 ∧ rt.caller.toNat < 2^32
  | .callback => rt.tls ≠ 0
  | .wasm => rt.program ≠ 0

def ABI.pack (abi : ABI) (rt : Runtime) (xs : List W) : List W :=
  match abi with
  | .hale64 | .hale32 => rt.caller :: xs
  | .callback | .wasm => xs

/-- Admit the physical arguments, checking both the hidden slot and
    arity. No result is certified for invalid runtime states. -/
def invoke (abi : ABI) (arity : Nat) (code : Option Expr)
    (rt : Runtime) (physical : List W) : Option W := do
  let args ← match abi with
    | .hale64 | .hale32 => do
      let ptr :: xs := physical | none
      guard (ptr == rt.caller && ptr != 0)
      if let .hale32 := abi then guard (ptr.toNat < 2^32)
      pure xs
    | .callback => do
      guard (rt.tls != 0)
      pure physical
    | .wasm => do
      guard (rt.program != 0)
      pure physical
  guard (args.length == arity)
  run code args

theorem invoke_live {abi : ABI} {arity : Nat} (code : Option Expr) (rt : Runtime)
    (xs : List W) (h : abi.live rt) (n : xs.length = arity) :
    invoke abi arity code rt (abi.pack rt xs) = run code xs := by
  cases abi <;> simp [ABI.live] at h <;> simp_all [invoke, ABI.pack, guard]

theorem no_tls (arity : Nat) (code : Option Expr) (rt : Runtime)
    (xs : List W) (h : rt.tls = 0) :
    invoke .callback arity code rt xs = none := by
  simp [invoke, guard, h]

end HaleWord
