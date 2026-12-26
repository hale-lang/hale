//! Substitute a retained execution at a strict call in the projected
//! source. No claim about the surrounding machine code follows.
use super::*;
use crate::verbs::check::lean::structural_functions;

pub(super) fn arguments(types: &[Sort]) -> (String, String) {
    let mut bind = String::new();
    let mut inputs = String::new();
    for (j, ty) in types.iter().enumerate() {
        let ty = match ty {
            Sort::Word => "BitVec 64".to_owned(),
            Sort::Data(k) => format!("D{k}"),
        };
        write!(bind, " (x{j} : {ty})").unwrap();
        write!(inputs, " x{j}").unwrap();
    }
    (bind, inputs)
}

pub(super) fn emit(
    out: &mut String,
    bytes: &[u8],
    p: &Proof<'_>,
    n: u32,
    member: usize,
    id: usize,
    label: &str,
) -> Vec<serde_json::Value> {
    let mut uses = vec![];
    let mut retained = BTreeSet::new();
    let reference = p.spec.1;
    let order = structural_functions(p);
    for site in spine::reader_uses(p, member, &order) {
        let caller = site.path[0];
        let function = &p.program.functions[caller];
        let root = format!("{label}_via_{caller}");
        let (bind, inputs) = arguments(&function.inputs);
        let args: Vec<_> = site.arguments.iter().map(replay::structural_term).collect();
        let tuple = args.join(", ");
        let values = args.join(" ");
        let context = replay::structural_term(&site.context);
        let hole = function.inputs.len();
        let reaches = replay::reaches(&site.steps);
        let Sort::Data(k) = function.result else {
            continue;
        };
        writeln!(out,"
open HaleIR.Structural HaleIR.Equations{n} in
theorem {root}{bind} :
    Makes source (.call (.r{caller}{inputs})) ⟨_, Request.r{member} {values}⟩ ∧
    (type_of% ({label}_publish {values})) ∧
    Runs source (.call (.r{caller}{inputs})) ((fun x{hole} : D{k} => {context}) (f{reference} {values})) := by
  refine ⟨{reaches}, {label}_publish {values}, ?_⟩
  have same : f{member} {values} = f{reference} {values} := returns_{member} ({tuple}) trivial
  exact (congrArg (fun y => Runs source (.call (.r{caller}{inputs})) ((fun x{hole} : D{k} => {context}) y)) same).mp (run_{caller}{inputs})").unwrap();
        let mut observation = json!({"theorem":root,"scope":"source","path":site.path});
        if let Some(Value::Apply(index, operands)) = site.arguments.first() {
            if hale_types::proof::structural::range::producer(p, &order, *index).is_some() {
                let actual = operands
                    .iter()
                    .map(replay::structural_term)
                    .collect::<Vec<_>>()
                    .join(" ");
                let apply =
                    format!("({root}{inputs}).2.1.2 (Prepared{index}.established {actual})");
                writeln!(out,"open HaleIR.Equations{n} in\ntheorem {root}_prepared{bind} : type_of% ({apply}) := {apply}").unwrap();
                observation["prepared"] = json!({"theorem":format!("{root}_prepared"),"producer":index,"requires":["address_and_room_fit"]});
                if let Some(delivered) = delivery::emit(out, p, n, &site, &root) {
                    observation["prepared"]["delivery"] = json!(delivered);
                    if let Some(stage) =
                        retained::emit(out, bytes, p, n, (member, id), &site, &root, &mut retained)
                    {
                        observation["prepared"]["stage"] = stage;
                    }
                }
            }
        }
        uses.push(observation);
    }
    uses
}
