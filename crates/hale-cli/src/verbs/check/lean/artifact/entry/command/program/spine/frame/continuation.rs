//! Instantiate the outer linked caller for arbitrary parser replies.
//! Only the final comparison with the source needs a parser premise.
use super::*;
use Value::*;

pub(super) const LIBRARY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/StructuralContinuation.lean"
));

// Closed, bounded groups keep the module decode shared. The equations
// stay independent of all free words of the constructor under inspection.
fn checks(out: &mut String, name: &str, rows: &[String]) {
    for (group, chunk) in rows.chunks(machine::STAGES_PER_PROOF).enumerate() {
        let mut proof = format!("{name}Group{group}");
        writeln!(
            out,
            "private theorem {proof} :\n    {} := by decide +kernel",
            chunk.join(" ∧\n    ")
        )
        .unwrap();
        for (i, eq) in chunk.iter().enumerate() {
            let field = if i + 1 == chunk.len() { "" } else { ".1" };
            let tag = group * machine::STAGES_PER_PROOF + i;
            writeln!(out, "private theorem {name}{tag} : {eq} := {proof}{field}").unwrap();
            proof.push_str(".2");
        }
    }
}

fn fields(fs: &[Sort]) -> String {
    lean_list(&fs.iter().map(|s| *s != Sort::Word).collect::<Vec<_>>())
}

fn copy_input(out: &mut String, ir: &Program, input: usize, tape: usize, root: &str) -> Option<()> {
    let mut cases = String::new();
    let mut nested = false;
    let mut layouts = Vec::new();
    for (tag, (_, fs)) in ir.families[input].variants.iter().enumerate() {
        let (args, row, recursive) = inputs(tag, fs);
        let args = args.trim_end_matches(" ih");
        let child = fs.iter().position(|s| *s != Sort::Word);
        let (arm, extra, evidence) = match child {
            None => ("leaf", "", String::new()),
            Some(j) if fs[j] == Sort::Data(input) => ("next", " ih", " ih".into()),
            Some(j) if fs[j] == Sort::Data(tape) => {
                nested = true;
                ("nested", "", format!(" (copyTape x{})", j + 1))
            }
            _ => return None,
        };
        if recursive && fs.iter().filter(|s| **s != Sort::Word).count() != 1 {
            return None;
        }
        layouts.push(format!(
            "Continuation.checkCopy artifactBytes site {tag} {} {} = true",
            fields(fs),
            arm == "nested"
        ));
        writeln!(
            cases,
            "  | c{tag}{args}{extra} => exact .{arm} {row} rfl layout{tag}{evidence}"
        )
        .unwrap();
    }
    checks(out, "layout", &layouts);
    if nested {
        writeln!(
            out,
            "theorem copyTape (x : D{tape}) :
    Runs artifactBytes Pair.entry .copy (Family{tape}.image x) (Family{tape}.image x) := by
  have eq : Family{tape}.image x = Pair.Output.image x := by
    induction x <;> simp only [Family{tape}.image, Pair.Output.image, *]
  rw [eq]
  exact {root}_expand_copy x"
        )
        .unwrap();
    }
    writeln!(
        out,
        "theorem copyInput (x : D{input}) :
    Continuation.Copied artifactBytes site (Input.image x) := by
  induction x with
{cases}"
    )
    .unwrap();
    Some(())
}

// A proposal only. The kernel checks the concrete tag, offset and width
// of each load, and reduces the source expression on that constructor.
fn operands(ir: &Program, header: &Value, tag: usize, args: &[Value]) -> Option<Vec<String>> {
    args.iter()
        .map(|v| {
            let v = match v {
                Lit(_) => v,
                Apply(i, xs) if xs.as_slice() == std::slice::from_ref(header) => {
                    let Equations::Cases(arms) = ir.functions[*i].equations.as_ref().ok()? else {
                        return None;
                    };
                    arms.get(tag)?
                }
                _ => return None,
            };
            match v {
                Lit(k) => Some(format!(".lit {}", *k as u64)),
                Slot(j) => Some(format!(".arg {}", j.checked_sub(1)?)),
                _ => None,
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    bytes: &[u8],
    row: &Json,
    pair: &Json,
    site: &spine::ReaderUse,
    path: &[spine::PrefixStep<'_>],
    prepared: bool,
    reader: &str,
    root: &str,
    ns: &str,
    reference: usize,
) -> Option<Json> {
    let caller = site.path[0];
    let expand = pair["function"].as_u64()? as usize;
    let Sort::Data(tape) = ir.functions[expand].result else {
        return None;
    };
    let member = row["structural_member"].as_u64()? as usize;
    let Sort::Data(input) = ir.functions[member].inputs[0] else {
        return None;
    };
    let copier = copier(ir, input);
    if !candidate(bytes, &copier) {
        return None;
    }
    let empty = row["state"]["empty"].as_u64()?;
    let outer = &path[0];
    let deliver = outer.function;
    let Sort::Data(h) = ir.functions[deliver].inputs[0] else {
        return None;
    };
    let header = &outer.args[0];
    let Apply(_, payload) = &site.arguments[0] else {
        return None;
    };
    let data = payload.first()?;
    let setup = if prepared {
        let Apply(_, init) = header else { return None };
        format!("(.selected Selector.entry Initial.symbol {} {} rfl (Initial.complete x0) (Selector.run {}))",term(&init[1]),term(&init[2]),term(header))
    } else if *header == Slot(0) && *data == Slot(0) {
        writeln!(
            out,
            "theorem sameHeader (x : D{h}) : Delivery.image x = Pair.Input.image x := by
  induction x <;> simp only [Delivery.image, Pair.Input.image, *]"
        )
        .unwrap();
        "(by rw [sameHeader]; exact .direct rfl)".into()
    } else {
        return None;
    };
    let post = path.get(1);
    let entry = post.map_or_else(
        || "none".into(),
        |s| format!("(some {reader}.After{}.entry)", s.function),
    );
    writeln!(out,"namespace Return
def site : Continuation.Site := ⟨Pair.entry, Invocation.site, {}, {reader}.frame, {empty}, {entry}, Delivery.symbol⟩",
        lean_list(copier.as_bytes())).unwrap();
    copy_input(out, ir, input, tape, root)?;
    // Resume has its own header variable x0. The parser result is a
    // distinct input, never reconstructed by evaluating the source.
    let args = |xs: &[Value]| -> Option<String> {
        xs.iter()
            .map(|v| match v {
                Lit(_) => Some(term(v)),
                Apply(i, ys) if ys.as_slice() == std::slice::from_ref(header) => {
                    Some(format!("(f{i} x0)"))
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(|a| a.join(" "))
    };
    let ws = &site.arguments[2..];
    let ps = post.map_or(&[][..], |s| &s.args[1..]);
    let registers = args(ws)?;
    let result = format!("(f{member} parsed x1 {registers})");
    let (stage, checked) = if let Some(s) = post {
        let words = args(ps)?;
        (
            format!("inspect {result} {words}"),
            format!("(f{} {result} {words})", s.function),
        )
    } else {
        (
            format!(
                "And.intro (Eq.refl ([] : List (BitVec 64))) (Eq.refl (Output.image {result}))"
            ),
            result.clone(),
        )
    };
    let mut cases = String::new();
    let mut routes = Vec::new();
    for (tag, (_, fs)) in ir.families[h].variants.iter().enumerate() {
        let (names, r, _) = inputs(tag, fs);
        let names = names.trim_end_matches(" ih");
        let mut words = operands(ir, header, tag, ws)?;
        for x in row["initial_words"].as_array()? {
            words.push(format!(".lit {}", x.as_i64()? as u64));
        }
        let child = fs
            .iter()
            .enumerate()
            .find_map(|(j, s)| match s {
                Sort::Data(k) => Some(format!(
                    "({} x{})",
                    if *k == h {
                        "Delivery.image".into()
                    } else {
                        format!("Delivery.Family{k}.image")
                    },
                    j + 1
                )),
                _ => None,
            })
            .unwrap_or_else(|| "(.word 0)".into());
        let words = lean_list(&words);
        let post = lean_list(&operands(ir, header, tag, ps)?);
        routes.push(format!(
            "Continuation.operands artifactBytes site {tag} {} = some ({words}, {post})",
            fields(fs)
        ));
        writeln!(
            cases,
            "  | c{tag}{names} =>
    exact Continuation.resume {r} {words} {post} (child := {child})
      route{tag} input stream copied stage delivered output"
        )
        .unwrap();
    }
    checks(out, "route", &routes);
    let (bind, _) = caller::arguments(&ir.functions[caller].inputs);
    let header = term(header);
    let parsed = term(&site.arguments[0]);
    let data = term(data);
    writeln!(out,"theorem resume (x0 : D{h}) (parsed : D{input}) (x1 : BitVec 64) :
    Continuation.Continues artifactBytes site (Delivery.image x0) (Input.image parsed) x1
      (Output.image (f{deliver} x0 {checked})) := by
  have input := copyInput parsed
  have stream := read parsed x1 {registers}
  have copied := Delivery.copyResult {result}
  have stage := {stage}
  have delivered := Delivery.run x0 {checked}
  have output := Delivery.copyResult (f{deliver} x0 {checked})
  cases x0 with
{cases}
theorem run{bind} :
    Continuation.Conditional artifactBytes site (Pair.Input.image x0) x1
      (Pair.Output.image (f{expand} {data})) (Input.image {parsed}) (Output.image (f{reference} x0 x1)) := by
  intro parse reply
  have pair := (Pair.run {data}).1
  refine ⟨Invocation.run, Delivery.image {header}, Pair.Input.image {data}, _, _, _,
    {setup}, pair, pair, reply, ?_⟩
  have eq : f{caller} x0 x1 = f{reference} x0 x1 := returns_{caller} (x0, x1) trivial
  rw [← eq]
  exact resume {header} {parsed} x1
end Return").unwrap();
    Some(
        json!({"theorem":format!("{ns}.Return.run"),"copier":copier,"requires":["parser_correspondence"]}),
    )
}
