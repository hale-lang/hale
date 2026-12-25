//! Bind a whole group of recursive constructor maps. Neither a call from
//! main nor a closed source request is required or used as a premise.
mod machine;
use super::*;
use hale_model::proof::structural::{Program, Value};
use hale_types::proof::structural::spine::{self, Row};

const TRACE: &str =
    include_str!("../../../../../../../../../../lean/Verification/StructuralTrace.lean");
const REQUIRES: &str = "validated Wasm32 module, faithful private symbols, live parent arena, well-formed immutable constructor input, sufficient stack and memory, successful fresh aligned disjoint allocations and noninterfering arena operations";

fn layout(p: &Program, family: usize) -> String {
    lean_list(
        &p.families[family]
            .variants
            .iter()
            .map(|(_, fs)| lean_list(&fs.iter().map(|s| *s != Sort::Word).collect::<Vec<_>>()))
            .collect::<Vec<_>>(),
    )
}

fn row(tag: usize, fields: &[Option<Value>]) -> String {
    let values = fields
        .iter()
        .map(|v| match v {
            Some(t) => format!("some {}", replay::structural_term(t)),
            None => "none".into(),
        })
        .collect::<Vec<_>>();
    format!("⟨{tag},{}⟩", lean_list(&values))
}

// Copying a node is an assertion about each individual slot and its
// child. Checking the decoded plan avoids unfolding a module under
// free variables, and covers arbitrary words even outside a mask.
fn copy(label: &str, out: &mut String, p: &Program, k: usize) {
    let mut cases = String::new();
    for (tag, (_, fs)) in p.families[k].variants.iter().enumerate() {
        let cells = fs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if *t == Sort::Word {
                    format!("some (.arg {i})")
                } else {
                    "none".into()
                }
            })
            .collect::<Vec<_>>();
        writeln!(out,"theorem layout{tag} : plan artifactBytes entry .copy {tag} = .done {tag} {} := by decide +kernel",lean_list(&cells)).unwrap();
        let (args, r, recursive) = inputs(tag, fs);
        writeln!(cases, "  | c{tag}{args} =>").unwrap();
        writeln!(cases,"    refine .{} (r := {r}) (s := {r}) rfl ?_ rfl rfl{} (fun _ => rfl) (by intro h; cases h)",
            if recursive {"next"} else {"leaf"},if recursive {" ih"} else {""}).unwrap();
        writeln!(cases, "    rw [layout{tag}]\n    rfl").unwrap();
    }
    writeln!(out,"theorem _root_.{label}_copy (x : D{k}) : Runs artifactBytes entry .copy (Output.image x) (Output.image x) := by\n  induction x with\n{cases}").unwrap();
}

fn inputs(tag: usize, fs: &[Sort]) -> (String, String, bool) {
    let mut args = String::new();
    let mut fields = Vec::new();
    let mut child = false;
    for (i, t) in fs.iter().enumerate() {
        write!(args, " x{}", i + 1).unwrap();
        fields.push((*t == Sort::Word).then_some(Value::Slot(i + 1)));
        child |= *t != Sort::Word;
    }
    if child {
        args.push_str(" ih");
    }
    (args, row(tag, &fields), child)
}

fn worker(label: &str, out: &mut String, p: &Program, k: usize, i: usize, rows: &[Row]) {
    writeln!(out,"theorem _root_.{label}_map (x : D{k}) : Runs artifactBytes entry .worker (Input.image x) (Output.image (f{i} x)) := by\n  induction x with").unwrap();
    for (tag, r) in rows.iter().enumerate() {
        let fs = &p.families[k].variants[tag].1;
        let (args, input, recursive) = inputs(tag, fs);
        let result = row(r.tag, &r.fields);
        let vars = args.trim_end_matches(" ih");
        writeln!(out, "  | c{tag}{args} =>").unwrap();
        writeln!(out,"    refine .{} (r := {input}) (s := {result}) rfl ?_ rfl rfl{} (by intro h; cases h) (fun _ => {label}_copy (f{i} (.c{tag}{vars})))",
            if recursive {"next"} else {"leaf"},if recursive {" ih"} else {""}).unwrap();
        if let Some((mask, projected)) = &r.window {
            writeln!(out,"    exact checked (p := plan artifactBytes entry .worker {tag}) {mask}\n      (fun x1 => {}) (by decide +kernel) (by decide +kernel) x1 {}",
                row(r.tag,projected),if recursive {"[0]"} else {"[]"}).unwrap();
        } else {
            writeln!(out, "    decide +kernel").unwrap();
        }
    }
}

fn candidate(bytes: &[u8], name: &str) -> bool {
    // Cheap filter only. The kernel resolves exact private names,
    // signatures, call targets and both instruction bodies from bytes.
    !name.is_empty() && bytes.windows(name.len()).any(|b| b == name.as_bytes())
}

enum ProofPlan {
    Direct(Vec<Row>),
    Initialized(spine::Machine),
}

impl ProofPlan {
    fn discover(p: &Program, i: usize, bytes: &[u8]) -> Option<Self> {
        if candidate(bytes, &p.functions[i].name) {
            if let Some(rows) = spine::rows(p, i) {
                return Some(Self::Direct(rows));
            }
        }
        let m = spine::machine(p, i)?;
        candidate(bytes, &p.functions[m.worker].name).then_some(Self::Initialized(m))
    }
}

pub(in super::super::super) fn emit(
    checks: &hale_types::proof::Evaluation<'_, '_>,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    bytes: &[u8],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) {
    for t in theorems {
        let n = t.ordinal;
        let Some(ClaimIr::Proof(q)) = table.rows.iter().find(|r| r.ordinal == n).map(|r| &r.law)
        else {
            continue;
        };
        if !matches!(q.predicate, Predicate::Refines(_)) {
            continue;
        }
        let Ok(evidence) = checks.evaluate(q) else {
            continue;
        };
        let [Evidence::Structural(proof)] = evidence.as_slice() else {
            continue;
        };
        let program = proof.program;
        let k = proof.family;
        let reference = proof.spec.1;
        let Sort::Data(j) = program.functions[reference].result else {
            continue;
        };
        let copier = format!("__hale_deep_copy.{}.shared", program.families[j].record);
        if !candidate(bytes, &copier) {
            continue;
        }
        let Some(plans) = proof
            .entries
            .iter()
            .map(|(_, i, _)| ProofPlan::discover(program, *i, bytes))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        for (position, ((id, i, _), plan)) in proof.entries.iter().zip(plans).enumerate() {
            if !text.contains(TRACE) {
                wasm::libraries(text, false);
                text.push_str(TRACE);
            }
            let f = id.index();
            let forwarded = program.functions[*i].inputs.len() - 1;
            let params = machine::params(forwarded);
            let args = params.iter().map(|v| format!(" {v}")).collect::<String>();
            let bind = if args.is_empty() {
                String::new()
            } else {
                format!(" ({args} : BitVec 64)")
            };
            let input = if args.is_empty() {
                "x".into()
            } else {
                format!("(x, {})", params.join(", "))
            };
            let (worker, arity, relation) = match &plan {
                ProofPlan::Direct(_) => (
                    *i,
                    1,
                    format!("Runs artifactBytes LinkedMap{n}_{f}.entry .worker"),
                ),
                ProofPlan::Initialized(m) => {
                    machine::library(text);
                    (
                        m.worker,
                        1 + m.initial.len() + m.forwarded,
                        format!(
                            "Processes artifactBytes LinkedMap{n}_{f}.entry {}",
                            machine::words(m)
                        ),
                    )
                }
            };
            let name = &program.functions[worker].name;
            let ns = format!("LinkedMap{n}_{f}");
            let label = format!("c_{n}_f{f}");
            let root = format!("{label}_bytes");
            let entry = json!({"function":f,"symbol":name,"abi":"hale-arena","arity":arity,"evidence":"instruction-semantics",
                "requires":REQUIRES,"invocation":format!("{label}_map"),"refinement":format!("{label}_copy")});
            let mut binding = json!({"ordinal":n,"function":f,"symbol":name,"theorem":root,"observation":"recursive-image",
                "structural_member":i,"structural_reference":reference,"copier":copier});
            if let ProofPlan::Initialized(m) = &plan {
                binding["observation"] = json!("initialized-recursive-image");
                binding["structural_worker"] = json!(worker);
                binding["initial_words"] = json!(m.initial);
                if forwarded > 0 {
                    binding["forwarded_words"] = json!(forwarded);
                }
            }
            // Carry the already proved unsigned sequence bound onto
            // the very same returned image. No byte-store claim follows.
            let mut limit = String::new();
            let mut establish = String::new();
            if let Some(c) = proof
                .capacity
                .as_ref()
                .filter(|c| (1..=forwarded).contains(&c.budget))
            {
                let capacity = c.theorem(n);
                let suffix = ".2".repeat(proof.entries.len());
                binding["capacity"] = json!(capacity);
                limit = format!(" ∧\n    span (f{reference} x{args}) ≤ x{}.toNat", c.budget);
                establish = format!("  refine ⟨?_, {capacity}{suffix} x{args}⟩\n");
            }
            let evidence = crate::verbs::lean_evidence::label("spine", &json!([binding, entry]));
            let member = ".2".repeat(position);
            writeln!(
                text,
                "\nnamespace {ns}\nopen HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}"
            )
            .unwrap();
            for (role, family) in [("Input", k), ("Output", j)] {
                writeln!(text, "namespace {role}").unwrap();
                wasm::family_image(text, program, family);
                writeln!(text, "end {role}").unwrap();
            }
            writeln!(
                text,
                "def {evidence} : HaleWasm.Heap.Spine.Entry := ⟨{},{},{},{},{forwarded}⟩\ndef entry := {evidence}",
                lean_list(name.as_bytes()),
                lean_list(copier.as_bytes()),
                layout(program, k),
                layout(program, j)
            )
            .unwrap();
            copy(&label, text, program, j);
            match &plan {
                ProofPlan::Direct(rows) => self::worker(&label, text, program, k, *i, rows),
                ProofPlan::Initialized(m) => machine::worker(&label, text, program, k, *i, m),
            }
            writeln!(
                text,
                "end {ns}
open HaleIR.Equations{n} {ns} in
theorem {root} (x : D{k}){bind} :
    HaleWasm.Heap.Spine.{relation} ({ns}.Input.image x) ({ns}.Output.image (f{reference} x{args})){limit} := by
{establish}  have same : f{i} x{args} = f{reference} x{args} := c_{n}.2.2{member}.1 {input} trivial
  rw [← same]
  exact {label}_map x{args}"
            )
            .unwrap();
            entries.push(entry);
            bindings.push(binding);
        }
    }
}
