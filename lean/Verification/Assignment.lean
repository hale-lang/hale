/- A write to a fixed array parameter. Read-only inputs are evaluated
   before the assignment. Further loads must read the written word.
   The decoder belongs to the view. The caller supplies a compatible
   encoder, independently of the host's endianness. -/
namespace HaleIR.Buffer
open HaleCore HaleCore.Ownership

structure Codec (v : View) where
  encode : W → Fin 8 → BitVec 8
  roundTrip : ∀ x, v.decode (encode x) = x

def put {v : View} (codec : Codec v) (d : Output) (m : Memory) (x : W) : Memory :=
  fun a => if h : (a - d.addr).toNat < 8 then
    codec.encode x ⟨_, h⟩ else m a

variable {v : View} {d : Output} {m : Memory} {x : W} {codec : Codec v}

theorem put_read : d.word v (put codec d m x) = x := by
  unfold Output.word
  refine Eq.trans (congrArg v.decode ?_) (codec.roundTrip x)
  funext k
  have hk := k.isLt
  have eq : (d.addr + BitVec.ofNat 64 k.val - d.addr).toNat = k.val := by bv_omega
  unfold put
  have bound : (d.addr + BitVec.ofNat 64 k.val - d.addr).toNat < 8 := by
    rw [eq]
    exact hk
  rw [dite_eq_left bound]
  exact congrArg (codec.encode x) (Fin.ext eq)

theorem put_frame :
    Writes (fun a => ∃ k : Address, k < 8 ∧ d.addr + k = a) m (put codec d m x) := by
  intro a changed
  unfold put at changed
  split at changed
  · exact ⟨a - d.addr, (BitVec.lt_def).2 (by assumption), by bv_omega⟩
  · exact absurd rfl changed

structure Assignment (s : Shape) where
  port : Nat
  width : Nat
  index : Expr 0 .word
  value : Expr s.reads.length .word
  readback : List (Expr 0 .word)
  result : Expr (s.reads.length + 1) .word

namespace Assignment
variable {s : Shape} (a : Assignment s)

def subscript (e : Expr 0 .word) : Int :=
  (eval (fun i => Fin.elim0 i) e : W).toInt

def inputShape : Shape := {s with widths := s.widths.set a.port none}

def target (v : View) : Output :=
  ⟨v.base a.port, v.allocation a.port, a.width, (subscript a.index).toNat⟩

def Bounded : Prop :=
  s.widths[a.port]? = some (some a.width) ∧
  0 ≤ subscript a.index ∧ (subscript a.index).toNat < a.width ∧
  ∀ r ∈ a.readback, subscript r = subscript a.index

def valid : Bool :=
  decide (s.widths[a.port]? = some (some a.width) ∧
          0 ≤ subscript a.index ∧ (subscript a.index).toNat < a.width) &&
  a.readback.all fun r => decide (subscript r = subscript a.index)

def extend {n : Nat} (ρ : Inputs n) (w : W) : Inputs (n + 1) :=
  fun i => if h : i.val < n then ρ ⟨i.val, h⟩ else w

def after (codec : Codec v) (m : Memory) : Memory :=
  put codec (a.target v) m (eval (inputs s v m) a.value)

def run (codec : Codec v) (m : Memory) : Option (W × Memory) :=
  if s.valid && a.valid then
    let post := a.after codec m
    let y := (a.target v).word v post
    some (eval (extend (inputs s v m) y) a.result, post)
  else none

/-- Placement and write permission are premises. The program
determines the address, effect on memory, and value read back. -/
def Placement (v : View) (P : Prog) (c : Config) (heap : Bytes)
    (loans : Loans) (i : Instance) : Prop :=
  Layout s v P c heap loans i ∧
  Private loans (v.allocation a.port) ∧
  ∀ p n, a.inputShape.widths[p]? = some (some n) → v.allocation p ≠ v.allocation a.port

structure Safe (expanded : Expr s.reads.length .word) : Prop where
  all : Buffer.Safe s
  reads : Buffer.Safe a.inputShape
  bounds : a.Bounded
  byte : ∀ k : Nat, k < 8 → 8 * (subscript a.index).toNat + k < 8 * a.width
  result : ∀ v (codec : Codec v) m,
    a.run codec m = some (eval (inputs s v m) expanded, a.after codec m)
  written : ∀ v (codec : Codec v) m,
    (a.target v).word v (a.after codec m) = eval (inputs s v m) a.value
  footprint : ∀ v (codec : Codec v) m,
    Writes (fun addr => ∃ k : Address, k < 8 ∧ (a.target v).addr + k = addr)
      m (a.after codec m)
  preserved : ∀ v (codec : Codec v) m P c heap loans i, a.Placement v P c heap loans i →
      Live c (v.allocation a.port).arena ∧ i = (v.allocation a.port).arena.inst ∧
      Preserved a.inputShape v m (a.after codec m) ∧
      inputs s v (a.after codec m) = inputs s v m

theorem input_layout {P c heap loans i} (l : Layout s v P c heap loans i) :
    Layout a.inputShape v P c heap loans i := by
  intro p n arg
  apply l p n
  simp only [inputShape, List.getElem?_set] at arg
  split at arg
  · simp at arg
  · exact arg

theorem checked {expanded : Expr s.reads.length .word}
    (safe : Buffer.Safe s) (inputsOk : a.inputShape.valid = true)
    (indices : a.valid = true)
    (substitution : ∀ ρ, eval (extend ρ (eval ρ a.value)) a.result = eval ρ expanded) :
    a.Safe expanded := by
  have read := Buffer.checked inputsOk
  have h := indices
  simp only [valid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at h
  obtain ⟨⟨port, sign, size⟩, agree⟩ := h
  refine ⟨safe, read, ⟨port, sign, size, agree⟩, fun k hk => by omega, ?_,
    fun _ _ _ => put_read, fun _ _ _ => put_frame, ?_⟩
  · intro v codec m
    have word : (a.target v).word v (a.after codec m) = eval (inputs s v m) a.value := put_read
    simp only [run, safe.1, indices, Bool.and_self, ↓reduceIte, word, substitution]
  intro v codec m P c heap loans i placement
  obtain ⟨l, priv, sep⟩ := placement
  obtain ⟨grant, region⟩ := l a.port a.width port
  have out : Store a.inputShape v P c heap loans i (a.target v) m (a.after codec m) :=
    ⟨size, region _ size, grant, priv, sep, put_frame⟩
  exact (stored read v P c heap loans i _ _ _ (a.input_layout l) out).2

variable {a} {expanded : Expr s.reads.length .word}

def Ensures (a : Assignment s) (expanded : Expr s.reads.length .word) (post : W → Prop) : Prop :=
  a.Safe expanded ∧ ∀ v (codec : Codec v) m,
    ∃ y, a.run codec m = some (y, a.after codec m) ∧ post y

theorem ensures {post : W → Prop} (ok : a.Safe expanded)
    (value : ∀ ρ, post (eval ρ expanded)) : a.Ensures expanded post :=
  ⟨ok, fun v codec m => ⟨_, ok.result v codec m, value (inputs s v m)⟩⟩

def Transfer (a : Assignment s) (expanded reference : Expr s.reads.length .word)
    (lo hi : Int) : Prop :=
  a.Safe expanded ∧ Buffer.Transfer a.inputShape reference a.value lo hi ∧
  ∀ v (codec : Codec v) m,
    let x := (eval (inputs s v m) reference : W).toInt
    let y := ((a.target v).word v (a.after codec m)).toInt
    lo ≤ x - y ∧ x - y ≤ hi ∧
    ∀ P c heap loans i after, Layout a.inputShape v P c heap loans i →
      Frame a.inputShape v heap m after →
      let fallback := ((a.target v).word v (a.after codec after)).toInt
      lo ≤ x - fallback ∧ x - fallback ≤ hi

theorem compose {reference : Expr s.reads.length .word} {lo hi : Int}
    (ok : a.Safe expanded)
    (bound : ∀ ρ, lo ≤ (eval ρ reference : W).toInt - (eval ρ a.value : W).toInt ∧
        (eval ρ reference : W).toInt - (eval ρ a.value : W).toInt ≤ hi) :
    a.Transfer expanded reference lo hi := by
  refine ⟨ok, Buffer.compose ok.reads bound, ?_⟩
  intro v codec m
  simp only [ok.written]
  have err := bound (inputs s v m)
  refine ⟨err.1, err.2, ?_⟩
  intro P c heap loans i after l h
  have same : inputs s v after = inputs s v m := (l.keeps h).agree ok.reads
  rw [same]
  exact err

end Assignment
end HaleIR.Buffer
