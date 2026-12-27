//! Bind the two distinct expansion results to the linked parser's
//! operands. Only the prefix of the caller up to this request is used.
use super::*;

pub(super) const LIBRARY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../lean/Verification/StructuralParserCall.lean"
));

pub(super) fn emit(
    out: &mut String,
    ir: &Program,
    bytes: &[u8],
    caller: usize,
    pair: &Json,
    input: &Value,
) -> Option<Json> {
    let writer = pair["function"].as_u64()? as usize;
    let parser = pair["consumer"].as_u64()? as usize;
    let mut used = BTreeSet::from([caller, writer, parser]);
    if used.len() != 3
        || !used
            .iter()
            .all(|&i| candidate(bytes, &ir.functions[i].name))
    {
        return None;
    }
    let [sort @ Sort::Data(_)] = ir.functions[writer].inputs.as_slice() else {
        return None;
    };
    let mut expected = *sort;
    let mut path = Vec::new();
    let mut arg = input;
    while let Value::Apply(i, args) = arg {
        let f = &ir.functions[*i];
        let [first, rest @ ..] = args.as_slice() else {
            return None;
        };
        let [source @ Sort::Data(_), words @ ..] = f.inputs.as_slice() else {
            return None;
        };
        if f.result != expected
            || rest.len() != words.len()
            || words.len() > 30
            || words.iter().any(|s| *s != Sort::Word)
            || !used.insert(*i)
            || !candidate(bytes, &f.name)
        {
            return None;
        }
        let constants = rest
            .iter()
            .map(|v| match v {
                Value::Lit(n) => Some(*n),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        path.push((*i, constants));
        arg = first;
        expected = *source;
    }
    if *arg != Value::Slot(0) || ir.functions[caller].inputs != [expected, Sort::Word] {
        return None;
    }
    path.reverse();
    let stages = path
        .iter()
        .map(|(i, ws)| {
            let values = ws.iter().map(|w| *w as u64).collect::<Vec<_>>();
            format!(
                "({}, {})",
                lean_list(ir.functions[*i].name.as_bytes()),
                lean_list(&values)
            )
        })
        .collect::<Vec<_>>();
    writeln!(
        out,
        "namespace Invocation
def site : ParserCall.Site := ⟨{}, {}, {}⟩
theorem run : ParserCall.Reaches artifactBytes Pair.entry site :=
  ParserCall.reaches (by decide +kernel)
end Invocation",
        lean_list(ir.functions[caller].name.as_bytes()),
        lean_list(&stages),
        lean_list(ir.functions[parser].name.as_bytes()),
    )
    .unwrap();
    Some(json!(path
        .iter()
        .map(|(i, ws)| json!({"function":i,"words":ws}))
        .collect::<Vec<_>>()))
}
