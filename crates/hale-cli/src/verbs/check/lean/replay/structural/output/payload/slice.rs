//! A right fold starts with an empty payload after a fixed suffix.
//! Each earlier cell must supply its own word. The outer reader can
//! skip a variable number of cells, including at least the dispatch cell.
use super::*;

pub(super) fn emit(out: &mut String, n: u32, p: &Proof<'_>, ns: &str, m: &Payload) {
    let PayloadProof::Parse {
        fold,
        advance,
        delay,
        copied: Some(word),
        ..
    } = m.proof
    else {
        return;
    };
    let k = p.family;
    let r = m.output;
    let tag = m.tails.iter().position(Option::is_some).unwrap();
    let end = 1 - tag;
    let child = m.tails[tag].unwrap();
    let cons = |w: &str, t: &str| {
        if child == 1 {
            format!("D{k}.c{tag} {w} {t}")
        } else {
            format!("D{k}.c{tag} {t} {w}")
        }
    };
    let pattern = if child == 1 { "w t" } else { "t w" };
    let (params, args, _) = parameters(p, advance);
    let prepend = cons(&format!("x{word}"), "ys");
    writeln!(
        out,
        "namespace {ns}
def payloadWords : D{k} → List (BitVec 64)
  | .c{end} => []
  | .c{tag} {pattern} => w :: payloadWords t
theorem payloadLength (xs : D{k}) : (payloadWords xs).length = inputSpan xs := by
  induction xs <;> simp [payloadWords, inputSpan, *]
theorem stepCopies{params} (ys : D{k}) (h : payload x0 = some ys) :
    payload (f{advance} x0{args}) = some ({prepend}) := by
  cases x0 <;> simp [payload] at h
  subst ys
  rfl"
    )
    .unwrap();

    let (bind, rest, general) = parameters(p, fold);
    writeln!(
        out,
        "theorem initialPayload{bind} (h : inputSpan x0 = {delay}) :
    payload (f{fold} x0{rest}) = some (.c{end}) := by"
    )
    .unwrap();
    for i in 0..=delay {
        let pad = "  ".repeat(i + 1);
        let xs = if i == 0 {
            "x0".to_string()
        } else {
            format!("t{i}")
        };
        let impossible = "simp only [inputSpan] at h; omega";
        let empty = if i == delay { "rfl" } else { impossible };
        let mut fields = ["_".to_owned(), "_".to_owned()];
        fields[child] = format!("t{}", i + 1);
        let last = if i == delay {
            format!(" {impossible}")
        } else {
            String::new()
        };
        writeln!(
            out,
            "{pad}cases {xs} with\n{pad}| c{end} => {empty}\n{pad}| c{tag} {} =>{last}",
            fields.join(" ")
        )
        .unwrap();
    }

    let fs = &p.program.functions;
    let Equations::Cases(arms) = fs[fold].equations.as_ref().unwrap() else {
        unreachable!()
    };
    let Value::Apply(_, step) = &arms[tag] else {
        unreachable!()
    };
    let Value::Apply(_, call) = &step[0] else {
        unreachable!()
    };
    let recurse = arguments(call);
    let pass = arguments(step);
    let base = fs[fold].inputs.len();
    let names = fields(base, 2);
    let word = base + (1 - child);
    let tail = base + child;
    let cell = format!("D{k}.c{tag}{names}");
    let output = cons(&format!("x{word}"), "ys");
    writeln!(
        out,
        "theorem foldSlice{bind} (enough : {delay} ≤ inputSpan x0) :
    ∃ ys back, payload (f{fold} x0{rest}) = some ys ∧
      payloadWords x0 = payloadWords ys ++ back ∧ back.length = {delay} := by
  induction x0{general} with
  | c{end} => simp [inputSpan] at enough
  | c{tag}{names} ih =>
    by_cases h : inputSpan x{tail} < {delay}
    · have eq : inputSpan ({cell}) = {delay} := Nat.le_antisymm h enough
      exact ⟨.c{end}, payloadWords ({cell}), initialPayload ({cell}){rest} eq,
        rfl, (payloadLength _).trans eq⟩
    obtain ⟨ys, back, found, kept, len⟩ := ih{recurse} (Nat.le_of_not_lt h)
    exact ⟨{output}, back, stepCopies (f{fold} x{tail}{recurse}){pass} ys found,
      congrArg (List.cons x{word}) kept, len⟩
def KeepsSlice (ws : List (BitVec 64)) (r : D{r}) : Prop :=
  ∀ ys, payload r = some ys → ∃ front back : List (BitVec 64),
    front ≠ [] ∧ back.length = {delay} ∧ ws = front ++ (payloadWords ys ++ back)
theorem readSlice (x : BitVec 64){bind} :
    KeepsSlice (x :: payloadWords x0) (f{fold} x0{rest}) := by
  intro ys h
  have cost := foldCost x0{rest}
  simp only [occupied, h] at cost
  obtain ⟨zs, back, found, kept, len⟩ := foldSlice x0{rest} (by omega)
  have e : zs = ys := Option.some.inj (found.symm.trans h)
  subst zs
  exact ⟨[x], back, by simp, len, congrArg (List.cons x) kept⟩
theorem skipWord {{ws r}} (x : BitVec 64) (h : KeepsSlice ws r) :
    KeepsSlice (x :: ws) r := by
  intro ys ok
  obtain ⟨front, back, _, len, kept⟩ := h ys ok
  exact ⟨x :: front, back, by simp, len, congrArg (List.cons x) kept⟩
theorem absentSlice {{ws r}} (h : payload r = none) : KeepsSlice ws r := by
  intro ys ok
  simp [h] at ok
theorem branchSlice {{ws a b}} {{c : Prop}} [Decidable c]
    (ha : KeepsSlice ws a) (hb : KeepsSlice ws b) :
    KeepsSlice ws (if c then a else b) := by split <;> assumption"
    )
    .unwrap();
    let reference = p.spec.1;
    let (bind, rest, general) = parameters(p, reference);
    let base = fs[reference].inputs.len();
    let word = base + (1 - child);
    let names = fields(base, 2);
    let Equations::Cases(arms) = fs[reference].equations.as_ref().unwrap() else {
        unreachable!()
    };
    let expr = branches(&arms[tag], "branchSlice", &|v| match v {
        Value::Apply(i, args) if *i == fold => {
            format!("(readSlice x{word} {}{})", term(&args[0]), arguments(args))
        }
        Value::Apply(_, args) => format!("(skipWord x{word} (ih{}))", arguments(args)),
        _ => "(absentSlice rfl)".into(),
    });
    writeln!(
        out,
        "theorem payloadSlice{bind} :
    KeepsSlice (payloadWords x0) (f{reference} x0{rest}) := by
  induction x0{general} with
  | c{end} => exact absentSlice rfl
  | c{tag}{names} ih => exact {expr}
end {ns}"
    )
    .unwrap();
    transfer(out, n, p, ns, "slice", "payloadSlice", |v| {
        format!("∀ ys, payload {v} = some ys → ∃ front back : List (BitVec 64), front ≠ [] ∧ back.length = {delay} ∧ payloadWords x0 = front ++ (payloadWords ys ++ back)")
    });
}
