//! A reset after one emitted symbol makes every finite concatenation
//! admissible. The source condition is a packing equality on input
//! fields. It never mentions parser state, execution or a tape witness.
use super::*;
use hale_types::proof::structural::spine::{literal_codes, LiteralCodes};

// Compress adjacent codes of the same width into a source-level
// encoding function. The kernel checks each entry including its bias.
fn encoder(book: &LiteralCodes) -> Option<String> {
    let mut arms = vec![];
    let mut start = 0;
    while start < book.codes.len() {
        let (width, base) = book.codes[start];
        let mut end = start + 1;
        while book.codes.get(end) == Some(&(width, base + end - start)) {
            end += 1;
        }
        let arg = if base >= start {
            format!("x.val + {}", base - start)
        } else {
            format!("x.val - {}", start - base)
        };
        let branch = format!("digits {width} ({arg})");
        arms.push(if end == book.codes.len() {
            branch
        } else {
            format!("if x.val < {end} then {branch} else")
        });
        start = end;
    }
    (arms.len() <= 16).then(|| arms.join("\n  "))
}

// Split only the alphabet. A balanced proof keeps conversion depth
// logarithmic and each leaf is checked with its suffix still arbitrary.
pub(super) fn cases(n: usize) -> String {
    if n <= 4 {
        return format!(
            "{}fun i => Fin.elim0 i{}",
            "Fin.cases rfl (".repeat(n),
            ")".repeat(n)
        );
    }
    let (a, b) = (n / 2, n - n / 2);
    format!(
        "Fin.addCases (m := {a}) (n := {b})\n  ({})\n  ({})",
        cases(a),
        cases(b)
    )
}

pub(super) fn emit(
    ir: &Program,
    exp: &Expansion,
    sel: &selection::Selection,
    parser: &Json,
    path: &Json,
    name: &str,
) -> Option<(String, Option<String>)> {
    let reader = &parser["reader"];
    let unit = &reader["unit"];
    unit["final"]["parser_execution"].as_str()?;
    let fold = &path["fold"];
    let start = fold["start"].as_u64()? as usize;
    let width = (path["cells"].as_u64()? as usize).checked_sub(start)?;
    if fold["value"] != 0 || fold["seed"] != 0 || width == 0 {
        return None;
    }
    let mut flags = vec![None; start];
    for g in path["guards"].as_array()? {
        let slot = flags.get_mut(g["word"].as_u64()? as usize)?;
        let v = g["value"].as_i64()?;
        if !(0..=1).contains(&v)
            || slot
                .replace(if g["equal"].as_bool()? { v } else { 1 - v })
                .is_some()
        {
            return None;
        }
    }
    let flags = flags.into_iter().collect::<Option<Vec<_>>>()?;
    let flag = *flags.first()?;
    let count = unit["initial"].as_i64()?;
    let acc = fold["seed"].as_i64()?;
    let mut changing = vec![];
    let mut forwarded = None;
    let mut initial = vec![];
    for v in reader["arguments"].as_array()? {
        if v == "count" || v == "accumulator" {
            changing.push(initial.len());
        }
        initial.push(match v.as_str() {
            Some("count") => count,
            Some("accumulator") => acc,
            Some("flag") => {
                forwarded = Some(initial.len());
                flag
            }
            _ => v.as_i64()?,
        });
    }
    let id = reader["target"].as_u64()? as usize;
    let f = parser["targets"][id]["function"].as_u64()? as usize;
    let changing = changing.try_into().ok()?;
    let forwarded = forwarded?;
    let book = literal_codes(ir, f, exp.tape.cell, &initial, changing, forwarded)?;
    let alphabet = book.codes.len();
    let encode = encoder(&book)?;
    let cases = cases(alphabet);
    let Sort::Data(output) = ir.functions[f].result else {
        return None;
    };
    let row = book.row;
    let group = format!("Parser{}_{}", parser["ordinal"], parser["function"]);
    let words = |xs: &[i64]| {
        xs.iter()
            .map(|&x| term(&Lit(x)))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let state = words(&initial);
    let regs = words(&[count, acc, flag]);
    let flags = flags.iter().map(|&x| term(&Lit(x))).collect::<Vec<_>>();
    let prefix = flags.join(", ");
    let k = exp.input.family;
    let j = exp.tape.family;
    let input = exp.input.cell;
    let empty = exp.input.empty;
    let cell = exp.tape.cell;
    let end = term(&exp.tape.nil());
    let fields = exp.expand(ir, 1..2)?.join(" :: ");
    let w = exp.writer;
    let upper = sel.suffix + 2;
    let header = vars(0..upper);
    let trailer = vars(2..upper);
    let raw = exp
        .input
        .prepend(0..2, format!("(finish {trailer} payload)"));
    let guard = conditions("h", &sel.guards);
    let hyps = (0..sel.guards.len())
        .map(|i| format!(" h{i}"))
        .collect::<String>();
    let expected = flags
        .iter()
        .rev()
        .fold("rest".to_owned(), |t, b| format!("(D{j}.c{cell} {b} {t})"));
    let selection::Selection {
        select,
        first,
        args,
        ..
    } = sel;
    let extra = (|| {
        parser["blocks"]["suffix"].as_u64()?;
        if flag != 1 || reader["arguments"][changing[0]] != "count" {
            return None;
        }
        let codes = hale_types::proof::structural::spine::token_codes(
            ir, f, cell, &initial, changing, forwarded,
        )?;
        let start = initial
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if i == forwarded {
                    "x0".into()
                } else {
                    term(&Lit(v))
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        let source = tokens::Source {
            ir,
            parser,
            group: &group,
            tape: j,
            output,
            reader: f,
            state: start,
            literal: row,
            alphabet,
            end_width: width,
            flags: &flags,
            empty: &end,
        };
        let mut generated = source.emit(codes)?;
        write!(generated,r#"
theorem _root_.{name}_tokens ({header} : BitVec 64)
    (payload : D{k}) (earlier : List (List Token)) (last : List Token) (padding : List (BitVec 64)){guard}
    (packed : Literals.fields payload = wire earlier last padding) :
    {group}.Blocks (f{w} (f{select} (f{first} {raw} {args}))) := by
  rw [selected {header} payload{hyps}, Literals.expansion, packed]
  exact blocks earlier last padding
end Tokens
"#).unwrap();
        Some(generated)
    })();
    Some((
        format!(
            "
namespace Literals

def digits (width value : Nat) : List (BitVec 64) :=
  (List.range width).reverse.map (fun i => BitVec.ofNat 64 ((value >>> i) % 2))

def code (x : Fin {alphabet}) : List (BitVec 64) :=
  {encode}

def fields : D{k} → List (BitVec 64)
  | .c{empty} => []
  | .c{input} x1 t => {fields} :: fields t

def prepend : List (BitVec 64) → D{j} → D{j}
  | [], t => t
  | b :: bs, t => .c{cell} b (prepend bs t)

theorem expansion (p : D{k}) : f{w} p = prepend (fields p) {end} := by
  induction p with
  | c{empty} => rfl
  | c{input} x t ih => rw [f{w}, ih]; rfl

theorem join (a b : List (BitVec 64)) (t : D{j}) :
    prepend (a ++ b) t = prepend a (prepend b t) := by
  induction a <;> simp only [List.nil_append, List.cons_append, prepend, *]

set_option maxHeartbeats 1200000 in
theorem single (t : D{j}) : ∀ x : Fin {alphabet},
    ({group}.Accepts (prepend (code x) t) {regs}, f{f} (prepend (code x) t) {state}) =
    ({group}.Accepts t {regs}, D{output}.c{row} (BitVec.ofNat 64 x.val) (f{f} t {state})) :=
  {cases}

def body (xs : List (Fin {alphabet})) (padding : List (BitVec 64)) :=
  xs.flatMap code ++ (digits {width} 0 ++ padding)

def unread (xs : List (Fin {alphabet})) (padding : List (BitVec 64)) :=
  prepend (body xs padding) {end}

theorem sequence (xs : List (Fin {alphabet})) (padding : List (BitVec 64)) :
    ({group}.Accepts (unread xs padding) {regs}, f{f} (unread xs padding) {state}) =
    (true, xs.foldr (fun x t => D{output}.c{row} (BitVec.ofNat 64 x.val) t)
      (f{f} (unread [] padding) {state})) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have split : unread (x :: xs) padding = prepend (code x) (unread xs padding) := by
      unfold unread body
      rw [List.flatMap_cons, List.append_assoc, join]
    rw [split, single]
    exact congrArg (fun p => (p.1, D{output}.c{row} (BitVec.ofNat 64 x.val) p.2)) ih

theorem _root_.{name}_literals ({header} : BitVec 64)
    (payload : D{k}) (symbols : List (Fin {alphabet})) (padding : List (BitVec 64)){guard}
    (packed : fields payload = [{prefix}] ++ body symbols padding) :
    let rest := unread symbols padding
    f{w} (f{select} (f{first} {raw} {args})) = {expected} ∧
    {group}.Accepts rest {regs} := by
  constructor
  · rw [selected {header} payload{hyps}, expansion, packed]
    rfl
  · exact congrArg Prod.fst (sequence symbols padding)
end Literals
"
        ),
        extra,
    ))
}
