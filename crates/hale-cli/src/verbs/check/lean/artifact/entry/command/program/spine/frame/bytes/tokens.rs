//! Replay paired prefixes and their little-endian extensions. First
//! establish one reset on an arbitrary suffix, then compose resets.
//! The observed result is the actual builder call on the two words.
//! History, availability and writes are separate downstream questions.
use super::*;
use hale_types::proof::structural::spine::{FieldCode, TokenCodes};
use std::{collections::BTreeSet, fmt::Write};

fn table(name: &str, entries: &[FieldCode]) -> String {
    let mut out = format!(
        "def {name} (i : Fin {}) : Field :=\n  match i.val with\n",
        entries.len()
    );
    for (i, c) in entries.iter().enumerate() {
        let at = if i + 1 == entries.len() {
            "_".to_string()
        } else {
            i.to_string()
        };
        writeln!(
            out,
            "  | {at} => ⟨{}, {}, {}, {}⟩",
            c.width,
            c.code,
            c.extra,
            term(&Lit(c.base))
        )
        .unwrap();
    }
    out
}

// Prove preservation of the suffix separately for every straight-line
// producer. Keep shared subcalls folded even for large repeated spans.
struct Suffix<'a> {
    ir: &'a Program,
    plan: usize,
    suffix: usize,
    pending: BTreeSet<usize>,
    proved: BTreeSet<usize>,
    proofs: String,
}

impl Suffix<'_> {
    fn chain(&mut self, v: &Value, end: usize, rules: &mut BTreeSet<usize>) -> Option<()> {
        match v {
            Slot(i) if *i == end => Some(()),
            Branch(_, _, a, b) => {
                self.chain(a, end, rules)?;
                self.chain(b, end, rules)
            }
            Apply(f, xs) => {
                self.lemma(*f)?;
                rules.insert(*f);
                self.chain(xs.last()?, end, rules)
            }
            Construct(k, tag, xs) if *k == self.plan => {
                let Equations::Cases(rows) =
                    self.ir.functions[self.suffix].equations.as_ref().ok()?
                else {
                    return None;
                };
                if rows.get(*tag)? != &Apply(self.suffix, vec![Slot(xs.len())]) {
                    return None;
                }
                self.chain(xs.last()?, end, rules)
            }
            _ => None,
        }
    }

    fn lemma(&mut self, i: usize) -> Option<()> {
        if self.proved.contains(&i) {
            return Some(());
        }
        if self.pending.len() >= 64 || !self.pending.insert(i) {
            return None;
        }
        let f = &self.ir.functions[i];
        let (last, args) = f.inputs.split_last()?;
        let Equations::Return(v) = f.equations.as_ref().ok()? else {
            return None;
        };
        if f.result != Sort::Data(self.plan)
            || *last != f.result
            || !args.iter().all(|t| *t == Sort::Word)
        {
            return None;
        }
        let mut rules = BTreeSet::new();
        self.chain(v, args.len(), &mut rules)?;
        let bind = args
            .iter()
            .enumerate()
            .map(|(k, _)| format!(" (x{k} : BitVec 64)"))
            .collect::<String>();
        let actual = args
            .iter()
            .enumerate()
            .map(|(k, _)| format!(" x{k}"))
            .collect::<String>();
        let rules = rules
            .iter()
            .map(|k| format!(", keep_{k}"))
            .collect::<String>();
        let (s, j) = (self.suffix, self.plan);
        writeln!(
            self.proofs,
            "theorem keep_{i}{bind} (t : D{j}) :
    f{s} (f{i}{actual} t) = f{s} t := by
  simp only [f{i}, f{s}, apply_ite f{s}, ite_self{rules}]"
        )
        .unwrap();
        self.pending.remove(&i);
        self.proved.insert(i);
        Some(())
    }
}

pub(super) struct Source<'a> {
    pub ir: &'a Program,
    pub parser: &'a Json,
    pub group: &'a str,
    pub tape: usize,
    pub output: usize,
    pub reader: usize,
    pub state: String,
    pub literal: usize,
    pub alphabet: usize,
    pub end_width: usize,
    pub flags: &'a [String],
    pub empty: &'a str,
}

impl Source<'_> {
    pub(super) fn emit(self, codes: TokenCodes) -> Option<String> {
        let unit = self.parser["blocks"]["unit"].as_u64()? as usize;
        let suffix = self.parser["blocks"]["suffix"].as_u64()? as usize;
        self.parser["reader"]["tokens"]["unit"]["parser_execution"].as_str()?;
        let (f, j, k, row) = (self.reader, self.output, self.tape, self.literal);
        let mut suffixes = Suffix {
            ir: self.ir,
            plan: j,
            suffix,
            pending: BTreeSet::new(),
            proved: BTreeSet::new(),
            proofs: String::new(),
        };
        let builder = codes.builder;
        suffixes.lemma(builder)?;
        let keep = suffixes.proofs;
        let between = codes.between.iter().map(term).collect::<Vec<_>>().join(" ");
        let (lengths, distances) = (
            table("lengthField", &codes.first),
            table("distanceField", &codes.second),
        );
        let (l, d) = (codes.first.len(), codes.second.len());
        let (a, group, width, state) = (self.alphabet, self.group, self.end_width, self.state);
        let lc = literals::cases(l);
        let dc = literals::cases(d);
        let ac = literals::cases(a);
        let (_, header) = self.flags.split_first()?;
        let rest = header.join(", ");
        let args = header.join(" ");
        let guards = " (by decide)".repeat(self.flags.len());
        let nil = self.empty;
        Some(format!(
            r#"
namespace Tokens
open Literals

structure Field where
  width : Nat
  code : Nat
  extra : Nat
  base : BitVec 64

{lengths}
{distances}

def little : Nat → Nat → List (BitVec 64)
  | 0, _ => []
  | n+1, x => BitVec.ofNat 64 (x % 2) :: little n (x / 2)

def accumulate : Nat → Nat → BitVec 64 → BitVec 64 → BitVec 64
  | 0, _, acc, _ => acc
  | n+1, x, acc, weight =>
    accumulate n (x / 2) (acc + BitVec.ofNat 64 (x % 2) * weight) (weight * 2)

theorem littleValue (n x : Nat) (acc w : BitVec 64) (fits : x < 2^n) :
    accumulate n x acc w = acc + BitVec.ofNat 64 x * w := by
  induction n generalizing x acc w with
  | zero =>
    have : x = 0 := Nat.eq_zero_of_le_zero (Nat.le_of_lt_succ fits)
    subst x
    simp [accumulate]
  | succ n ih =>
    have h : x / 2 < 2^n := (Nat.div_lt_iff_lt_mul (by decide : 0 < 2)).mpr
      (by rwa [Nat.pow_succ] at fits)
    rw [accumulate, ih _ _ _ h, BitVec.add_assoc, BitVec.mul_comm w,
        ← BitVec.mul_assoc, ← BitVec.add_mul,
        show (2 : BitVec 64) = BitVec.ofNat 64 2 from rfl, BitVec.ofNat_mul_ofNat,
        BitVec.ofNat_add_ofNat, Nat.mul_comm (x / 2), Nat.mod_add_div]

def Field.bits (p : Field) (x : Nat) :=
  digits p.width p.code ++ little p.extra x

inductive Token where
  | literal (x : Fin {a})
  | backref (l : Fin {l}) (le : Fin (2^(lengthField l).extra))
      (d : Fin {d}) (de : Fin (2^(distanceField d).extra))

def bits : Token → List (BitVec 64)
  | .literal x => code x
  | .backref l le d de => (lengthField l).bits le.val ++ (distanceField d).bits de.val

def action : Token → D{j} → D{j}
  | .literal x, t => .c{row} (BitVec.ofNat 64 x.val) t
  | .backref l le d de, t => f{builder} ((lengthField l).base + BitVec.ofNat 64 le.val)
      ((distanceField d).base + BitVec.ofNat 64 de.val) t

def start (t : D{k}) (x0 : BitVec 64) := f{f} t {state}
def middle (t : D{k}) (x0 x1 : BitVec 64) := f{f} t {between}

set_option maxHeartbeats 1200000 in
theorem literalStep (t : D{k}) (flag : BitVec 64) : ∀ x : Fin {a},
    start (prepend (code x) t) flag = D{j}.c{row} (BitVec.ofNat 64 x.val) (start t flag) :=
  {ac}

theorem lengthStep (t : D{k}) (flag : BitVec 64) (x : Nat) : ∀ i : Fin {l},
    start (prepend ((lengthField i).bits x) t) flag =
      middle t flag (accumulate (lengthField i).extra x (lengthField i).base 1#64) :=
  {lc}

theorem distanceStep (t : D{k}) (flag len : BitVec 64) (x : Nat) : ∀ i : Fin {d},
    middle (prepend ((distanceField i).bits x) t) flag len =
      f{builder} len (accumulate (distanceField i).extra x (distanceField i).base 1#64) (start t flag) :=
  {dc}

theorem single (tok : Token) (t : D{k}) (flag : BitVec 64) :
    start (prepend (bits tok) t) flag = action tok (start t flag) := by
  cases tok with
  | literal x => exact literalStep t flag x
  | backref l le d de =>
    rw [bits, Literals.join, lengthStep, distanceStep, littleValue _ _ _ _ le.isLt,
        littleValue _ _ _ _ de.isLt, BitVec.mul_one, BitVec.mul_one, action]

theorem sequence (xs : List Token) (t : D{k}) (flag : BitVec 64) :
    start (prepend (xs.flatMap bits) t) flag = xs.foldr action (start t flag) := by
  induction xs with
  | nil => rfl
  | cons x xs ih => rw [List.flatMap_cons, Literals.join, single, ih, List.foldr_cons]

{keep}
theorem untouched (xs : List Token) (t : D{j}) :
    f{suffix} (xs.foldr action t) = f{suffix} t := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    cases x with
    | literal x => exact ih
    | backref l le d de => rw [List.foldr_cons, action, keep_{builder}, ih]

def body (xs : List Token) := xs.flatMap bits ++ digits {width} 0
def block (flag : BitVec 64) (xs : List Token) := [flag, {rest}] ++ body xs

theorem blockPlan (xs : List Token) (t : D{k}) (flag : BitVec 64) :
    f{unit} (prepend (block flag xs) t) =
      xs.foldr action (start (prepend (digits {width} 0) t) flag) := by
  change start (prepend (body xs) t) flag = _
  rw [body, Literals.join, sequence]

theorem nonfinal (xs : List Token) (t : D{k}) :
    f{suffix} (f{unit} (prepend (block 0 xs) t)) = t := by
  rw [blockPlan, untouched]
  rfl

def wire : List (List Token) → List Token → List (BitVec 64) → List (BitVec 64)
  | [], last, padding => block 1 last ++ padding
  | xs :: more, last, padding => block 0 xs ++ wire more last padding

theorem blocks (earlier : List (List Token)) (last : List Token) (padding : List (BitVec 64)) :
    {group}.Blocks (prepend (wire earlier last padding) {nil}) := by
  induction earlier with
  | nil =>
    rw [wire, Literals.join]
    exact {group}.Blocks.last 1 {args} (prepend (body last) (prepend padding {nil})){guards}
      ({group}.Tokens.all _ _)
  | cons xs more ih =>
    rw [wire, Literals.join]
    refine {group}.Blocks.step 0 {args} (prepend (body xs) (prepend (wire more last padding) {nil})){guards}
      ({group}.Tokens.all _ _) ?_
    change {group}.Blocks (f{suffix} (f{unit} (prepend (block 0 xs) (prepend (wire more last padding) {nil}))))
    rw [nonfinal]
    exact ih
"#
        ))
    }
}
