//! Only the generated model adapter can receive conditional byte-output
//! credit. Check the actual proof arguments before any dependency folding.
use super::{ordinal, theorem, Command, Decl, Path};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(super) fn validate<'a>(row: &'a Value, capacity: &str, id: u64) -> Result<&'a str, String> {
    if *row
        != json!({
            "theorem": format!("{capacity}_buffer"), "capacity": capacity,
            "scope": "model", "conditional": true,
            "requires": ["address_and_room_fit", "each_word_fits_one_byte"],
            "backend_requires": ["input_mapping", "owned_writable_span",
                "disjoint_live_inputs", "matching_stores_count_and_terminal"]
        })
    {
        return Err(format!("invalid conditional byte output for claim {id}"));
    }
    theorem(row, "theorem")
}

pub(super) struct Observation<'a> {
    pub theorem: &'a str,
    pub slice: Option<&'a str>,
    pub reference: u64,
    pub members: Vec<u64>,
    pub arguments: u64,
    property: Property,
}

#[derive(Clone, Copy)]
struct Prepared {
    tag: u64,
    field: u64,
    producer: u64,
}

enum Property {
    Traversal(Option<Prepared>),
    WordFit,
    Fixed(u64, u64),
    Aligned(u64),
    Payload {
        tag: u64,
        field: u64,
        overhead: Option<u64>,
    },
}

pub(super) fn map_size(row: &Value, id: u64) -> Result<Observation<'_>, String> {
    parse_observation(row, id, View::Map)
}

pub(super) fn projected_size(row: &Value, id: u64) -> Result<Option<Observation<'_>>, String> {
    match (
        row.get("map_size"),
        row.get("payload_size"),
        row.get("traversal_bound"),
    ) {
        (None, None, None) => Ok(None),
        (Some(r), None, None) => map_size(r, id).map(Some),
        (None, Some(r), None) => parse_observation(r, id, View::Payload).map(Some),
        (None, None, Some(r)) => parse_observation(r, id, View::Traversal).map(Some),
        _ => Err(format!("conflicting output observations for claim {id}")),
    }
}

pub(super) fn word_fit(row: &Value, id: u64) -> Result<Observation<'_>, String> {
    parse_observation(row, id, View::Words)
}

enum View {
    Traversal,
    Map,
    Payload,
    Words,
}

fn parse_observation(row: &Value, id: u64, view: View) -> Result<Observation<'_>, String> {
    let name = theorem(row, "theorem")?;
    let number = |key: &str| {
        row[key]
            .as_u64()
            .ok_or_else(|| format!("missing output {key}"))
    };
    let reference = number("reference")?;
    let members = super::rows(row, "members")?
        .iter()
        .map(|m| m.as_u64().ok_or("invalid output member"))
        .collect::<Result<Vec<_>, _>>()?;
    let arguments = number("arguments")?;
    let mut expected = json!({"scope":"model", "members":members,
        "reference":reference, "arguments":arguments});
    if !matches!(view, View::Words) {
        expected["unit"] = "nonterminal_constructor".into();
        expected["theorem"] = format!("c_{id}_map_size").into();
    }
    let property = if matches!(view, View::Words) {
        expected["theorem"] = format!("c_{id}_word_fit").into();
        expected["proves"] = "each_word_fits_one_byte".into();
        Property::WordFit
    } else if matches!(view, View::Traversal) {
        expected["theorem"] = format!("c_{id}_traversal_bound").into();
        expected["input"] = 0.into();
        let prepared = if let Some(h) = row.get("prepared") {
            let index = |key: &str| {
                h[key]
                    .as_u64()
                    .ok_or_else(|| format!("missing traversal {key}"))
            };
            let tag = index("tag")?;
            let field = index("field")?;
            let producer = index("producer")?;
            expected["prepared"] = json!({"tag":tag, "field":field, "producer":producer});
            Some(Prepared {
                tag,
                field,
                producer,
            })
        } else {
            None
        };
        Property::Traversal(prepared)
    } else if matches!(view, View::Payload) {
        let tag = number("tag")?;
        let field = number("field")?;
        expected["theorem"] = format!("c_{id}_payload_size").into();
        expected["tag"] = tag.into();
        expected["field"] = field.into();
        let overhead = if row.get("minimum_overhead").is_some() {
            let n = number("minimum_overhead")?;
            if n < 2 {
                return Err("invalid payload overhead".into());
            }
            expected["minimum_overhead"] = n.into();
            Some(n)
        } else {
            expected["preserves_input"] = true.into();
            None
        };
        Property::Payload {
            tag,
            field,
            overhead,
        }
    } else if row.get("round_to").is_some() {
        let width = number("round_to")?;
        if width < 2 {
            return Err("invalid alignment".into());
        }
        expected["round_to"] = width.into();
        Property::Aligned(width)
    } else {
        let stride = number("per_element")?;
        let suffix = number("overhead")?;
        if stride == 0 {
            return Err("zero map stride".into());
        }
        expected["per_element"] = stride.into();
        expected["overhead"] = suffix.into();
        Property::Fixed(stride, suffix)
    };
    let slice = match (&property, row.get("slice")) {
        (
            Property::Payload {
                overhead: Some(n), ..
            },
            Some(data),
        ) => {
            expected["slice"] = json!({
                "theorem": format!("c_{id}_payload_slice"), "trailing": n - 1
            });
            Some(theorem(data, "theorem")?)
        }
        _ => None,
    };
    if members.is_empty()
        || members.iter().collect::<BTreeSet<_>>().len() != members.len()
        || !(1..=8).contains(&arguments)
        || row != &expected
    {
        return Err(format!("invalid output observation for claim {id}"));
    }
    Ok(Observation {
        theorem: name,
        slice,
        reference,
        members,
        arguments,
        property,
    })
}

impl Observation<'_> {
    pub(super) fn producer(&self) -> Option<u64> {
        match self.property {
            Property::Traversal(Some(p)) => Some(p.producer),
            _ => None,
        }
    }

    fn observation(&self, ns: &str, input: &str, result: &str) -> String {
        match self.property {
            Property::Traversal(prepared) => {
                let measure = if prepared.is_some() { "preparedSpan" } else { "inputSpan" };
                format!("{ns}.span {result} ≤ {ns}.{measure} {input}")
            }
            Property::WordFit => format!("(∀ w ∈ {ns}.words {result}, BitVec.toNat w < 256)"),
            Property::Payload {overhead:None,..} => format!("{ns}.payload {result} = some {input}"),
            Property::Payload {overhead:Some(n),..} => format!(
                "(∀ ys, {ns}.payload {result} = some ys → {ns}.inputSpan ys + {n} ≤ {ns}.inputSpan {input})"
            ),
            Property::Fixed(stride,suffix) => format!(
                "{ns}.span {result} = {ns}.inputSpan {input} * {stride} + {suffix}"
            ),
            Property::Aligned(width) => format!(
                "{ns}.span {result} = ({ns}.inputSpan {input} + {}) / {width} * {width}",width-1
            ),
        }
    }

    pub(super) fn result(&self, ns: &str, input: &str, args: &str) -> String {
        self.observation(ns, input, &format!("({ns}.f{} {args})", self.reference))
    }

    fn check(
        &self,
        checks: &mut String,
        ns: &str,
        claim: &Decl,
        size: &Decl,
        slice: Option<&Decl>,
    ) -> Result<(), String> {
        let members = self.members.iter().copied().collect::<BTreeSet<_>>();
        let uses = |d: &Decl, key: &str| indices(d.proof_uses.iter(), &format!("{ns}.{key}"));
        // A different helper may also return a sequence. Check the
        // reference and all members against the original claim.
        if matches!(self.property, Property::Traversal(_) | Property::WordFit) {
            let entry = if self.arguments == 1 { "f" } else { "entry" };
            let mut endpoints = members.clone();
            endpoints.insert(self.reference);
            if indices(claim.type_uses.iter(), &format!("{ns}.{entry}")) != endpoints {
                let kind = if matches!(self.property, Property::WordFit) {
                    "word fit"
                } else {
                    "traversal"
                };
                return Err(format!("{kind} dependency mismatch for {}", self.theorem));
            }
        }
        let lemma = match self.property {
            Property::Payload { .. } => "payloadBound".to_owned(),
            Property::Traversal(_) => "traversalBound".to_owned(),
            Property::WordFit => format!("octets_{}", self.reference),
            _ => "mapSpan".to_owned(),
        };
        let matches = |root: &Decl, helper: &str| {
            uses(root, "returns_") == members
                && uses(root, "run_") == members
                && root.proof_uses.contains(&format!("{ns}.{helper}"))
                && indices(root.type_uses.iter(), &format!("{ns}.Request.r")) == members
                && indices(root.type_uses.iter(), &format!("{ns}.f"))
                    == BTreeSet::from([self.reference])
        };
        if uses(claim, "returns_") != members || !matches(size, &lemma) {
            return Err(format!(
                "output observation dependency mismatch for {}",
                self.theorem
            ));
        }
        let args = (0..self.arguments)
            .map(|i| format!("x{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let statement = |observation: &dyn Fn(&str) -> String| {
            let mut goal = observation(&format!("({ns}.f{} {args})", self.reference));
            let obs = observation("y");
            for member in &self.members {
                write!(goal," ∧ (∀ y, HaleIR.Structural.Runs {ns}.source (.call (.r{member} {args})) y → {obs})").unwrap();
            }
            goal
        };
        let goal = statement(&|result| self.observation(ns, "x0", result));
        let check = match self.property {
            Property::WordFit => format!(
                "checkWriterSpan `{ns}.span (some `{ns}.words) (wordView := true)"
            ),
            Property::Payload { tag, field, .. } => {
                format!("checkWriterSpan `{ns}.inputSpan none false\n  checkPayload `{ns}.payload `{ns}.inputSpan {tag} {field}")
            }
            _ => {
                let mut check = format!("checkWriterSpan `{ns}.inputSpan none false\n  checkWriterSpan `{ns}.span none false");
                if let Property::Traversal(Some(p)) = self.property {
                    write!(
                        check,
                        "\n  checkPreparedSpan `{ns}.preparedSpan `{ns}.inputSpan `{ns}.f{} {} {}",
                        p.producer, p.tag, p.field
                    )
                    .unwrap();
                }
                check
            }
        };
        writeln!(
            checks,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  {check}
example : ∀ {args}, {goal} := @{}",
            self.theorem
        )
        .unwrap();
        if let Some(root) = self.slice {
            let Property::Payload {
                overhead: Some(n), ..
            } = self.property
            else {
                return Err(format!("unexpected slice for {root}"));
            };
            if !slice.is_some_and(|s| matches(s, "payloadSlice")) {
                return Err(format!("slice dependency mismatch for {root}"));
            }
            let goal = statement(&|result| {
                format!(
                    "(∀ ys, {ns}.payload {result} = some ys → ∃ front back : List (BitVec 64), \
                     front ≠ [] ∧ back.length = {} ∧ \
                     {ns}.payloadWords x0 = front ++ ({ns}.payloadWords ys ++ back))",
                    n - 1
                )
            });
            writeln!(
                checks,
                "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkWriterSpan `{ns}.inputSpan (some `{ns}.payloadWords) (payloadView := true)
example : ∀ {args}, {goal} := @{root}"
            )
            .unwrap();
        }
        Ok(())
    }
}

enum Measure {
    Writer {
        stride: u64,
        overhead: u64,
        bytes: bool,
    },
    Reader {
        stride: u64,
    },
}

pub(super) struct Size<'a> {
    pub theorem: &'a str,
    pub member: u64,
    pub reference: u64,
    measure: Measure,
}

// Both observations use the same checked input and output spines. The
// writer proves equality, the reader a bound on the complete prefix.
pub(super) fn size(projection: &Value, id: u64) -> Result<Option<Size<'_>>, String> {
    let (row, writer) = match (
        projection.get("writer_size"),
        projection.get("reader_bound"),
    ) {
        (None, None) => return Ok(None),
        (Some(row), None) => (row, true),
        (None, Some(row)) => (row, false),
        _ => return Err(format!("ambiguous size observation for claim {id}")),
    };
    let term = theorem(row, "theorem")?;
    let number = |key: &str| {
        row[key]
            .as_u64()
            .ok_or_else(|| format!("invalid sequence {key}"))
    };
    let member = number("member")?;
    let reference = number("reference")?;
    if row["unit"] != "nonterminal_constructor" || row["scope"] != "model" {
        return Err(format!("invalid sequence size for claim {id}"));
    }
    let measure = if writer {
        if term != format!("c_{id}_size") {
            return Err(format!("invalid writer size for claim {id}"));
        }
        Measure::Writer {
            stride: number("per_element")?,
            overhead: number("overhead")?,
            bytes: row["byte_fit"].as_bool().ok_or("missing writer byte fit")?,
        }
    } else {
        let stride = number("input_per_output")?;
        if stride < 2
            || row
                != &json!({
                    "theorem":format!("c_{id}_consumption"),"member":member,"reference":reference,
                    "unit":"nonterminal_constructor","scope":"model","input_per_output":stride
                })
        {
            return Err(format!("invalid reader bound for claim {id}"));
        }
        Measure::Reader { stride }
    };
    Ok(Some(Size {
        theorem: term,
        member,
        reference,
        measure,
    }))
}

impl Size<'_> {
    pub(super) fn key(&self) -> &'static str {
        match self.measure {
            Measure::Writer { .. } => "writer_size",
            Measure::Reader { .. } => "reader_bound",
        }
    }

    pub(super) fn result(&self, ns: &str) -> String {
        let (size, relation, contract) = match self.measure {
            Measure::Writer {
                stride,
                overhead,
                bytes,
            } => (
                format!("{ns}.inputSpan x * {stride} + {overhead}"),
                "=",
                if bytes { "Ready" } else { "Provides" },
            ),
            Measure::Reader { stride } => (format!("{ns}.inputSpan x / {stride}"), "≤", "Provides"),
        };
        let output = format!("({ns}.f{} x)", self.reference);
        format!("{ns}.span {output} {relation} {size} ∧ HaleIR.Structural.Output.{contract} {ns}.source (.r{} x) {ns}.stream {output} ({size})",self.member)
    }
}

// The only qualified theorem admitted here is the existing implication
// in this equation namespace. Reconstruct every Lean name from integers.
pub(super) fn conditions<'a>(
    fit: &'a Value,
    id: u64,
    parent: &str,
) -> Result<(&'a str, String), String> {
    let ns = format!("HaleIR.Equations{id}");
    let root = fit["theorem"]
        .as_str()
        .ok_or("missing conditional byte proof")?;
    let args = super::rows(fit, "requires")?;
    if args.is_empty()
        || root != format!("{ns}.conditionalReady")
        || fit
            != &json!({"theorem":root, "adapter":format!("{parent}_buffer"), "scope":"model",
            "proves":"each_word_fits_one_byte", "requires":args})
    {
        return Err(format!("invalid conditional byte proof for claim {id}"));
    }
    let mut seen = BTreeSet::new();
    let mut checks = Vec::new();
    for arg in args {
        let slot = arg["argument"]
            .as_u64()
            .ok_or("missing byte input argument")?;
        let predicate = arg["predicate"].as_str().ok_or("missing byte predicate")?;
        if !seen.insert(slot) || arg != &json!({"argument":slot, "predicate":predicate}) {
            return Err(format!("invalid byte premise for claim {id}"));
        }
        if predicate == "byte" {
            checks.push(format!("({slot}, .byte)"));
        } else if predicate == "exact_words" {
            checks.push(format!("({slot}, .words `{ns}.words)"));
        } else {
            let family = predicate
                .strip_prefix("selected_")
                .and_then(|k| k.parse::<u64>().ok())
                .filter(|k| predicate == format!("selected_{k}"))
                .ok_or("invalid byte predicate")?;
            checks.push(format!("({slot}, .selected `{ns}.selected_{family})"));
        }
    }
    Ok((root, format!("[{}]", checks.join(", "))))
}

const ADAPTER: &str = "HaleIR.Structural.Output.provides";

fn slot(adapter: &Decl, name: &str) -> Result<usize, String> {
    adapter
        .hypotheses
        .iter()
        .flatten()
        .find(|h| h.name == name)
        .map(|h| h.index)
        .ok_or_else(|| format!("missing byte output premise {name}"))
}

fn indices<'a>(names: impl Iterator<Item = &'a String>, prefix: &str) -> BTreeSet<u64> {
    names
        .filter_map(|n| n.strip_prefix(prefix)?.parse().ok())
        .collect()
}

pub(super) fn dependencies(
    m: &Value,
    declarations: &BTreeMap<String, Decl>,
    lake: &Path,
    dir: &Path,
    out: &Path,
) -> Result<(), String> {
    let mut checks = String::new();
    let get = |name: &str| {
        declarations
            .get(name)
            .filter(|d| d.theorem() && d.module == "Proofs" && d.body_present == Some(true))
            .ok_or_else(|| format!("missing byte output dependency {name}"))
    };
    for projection in m["structural_projections"].as_array().into_iter().flatten() {
        let id = ordinal(projection)?;
        let fit = projection
            .get("word_fit")
            .map(|r| word_fit(r, id))
            .transpose()?;
        for m in projected_size(projection, id)?.into_iter().chain(fit) {
            let ns = format!("HaleIR.Equations{id}");
            m.check(
                &mut checks,
                &ns,
                get(&format!("c_{id}"))?,
                get(m.theorem)?,
                m.slice.map(&get).transpose()?,
            )?;
        }
        let Some(w) = size(projection, id)? else {
            continue;
        };
        let lemma = match w.measure {
            Measure::Writer { .. } => "emittedSpan",
            Measure::Reader { .. } => "consumed",
        };
        let ns = format!("HaleIR.Equations{id}");
        let size = get(w.theorem)?;
        let claim = get(&format!("c_{id}"))?;
        let member = w.member;
        let runs = format!("{ns}.run_{member}");
        let returns = format!("{ns}.returns_{member}");
        if !claim.proof_uses.contains(&returns)
            || !size.proof_uses.contains(&returns)
            || !size.proof_uses.contains(&runs)
            || !size.proof_uses.contains(&format!("{ns}.{lemma}"))
            || !size.proof_uses.contains(ADAPTER)
            || indices(size.type_uses.iter(), &format!("{ns}.Request.r"))
                != BTreeSet::from([member])
            || indices(size.type_uses.iter(), &format!("{ns}.f")) != BTreeSet::from([w.reference])
        {
            return Err(format!("{} dependency mismatch for claim {id}", w.key()));
        }
        writeln!(
            checks,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkWriterSpan `{ns}.inputSpan none
  checkWriterSpan `{ns}.span (some `{ns}.words)
example : {ns}.stream.span = {ns}.span := rfl
example : {ns}.stream.words = {ns}.words := rfl
example : ∀ x, {} := @{}",
            w.result(&ns),
            w.theorem
        )
        .unwrap();
    }
    for bound in m["sequence_bounds"].as_array().into_iter().flatten() {
        let id = ordinal(bound)?;
        let parent = theorem(bound, "theorem")?;
        let capacity = get(parent)?;
        let ns = format!("HaleIR.Equations{id}");
        let budget = bound["argument"]
            .as_u64()
            .ok_or("missing capacity argument")?;
        let entries = indices(capacity.type_uses.iter(), &format!("{ns}.entry"));
        let claim = get(&format!("c_{id}"))?;
        if entries.is_empty() || entries != indices(claim.type_uses.iter(), &format!("{ns}.entry"))
        {
            return Err(format!(
                "capacity does not cover the projected entries for {parent}"
            ));
        }
        // A name and its digest can be updated together without changing
        // which argument the kernel actually bounds. Check every conjunct,
        // including length-only claims without a byte adapter.
        let functions = entries
            .iter()
            .map(|i| format!("(`{ns}.entry{i}, `{ns}.f{i})"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            checks,
            "run_cmd Lean.Elab.Command.liftTermElabM do
  checkCapacity `{parent} `{ns}.span {budget} [{functions}]"
        )
        .unwrap();

        let Some(output) = bound.get("byte_output") else {
            continue;
        };
        let name = theorem(output, "theorem")?;
        let proof = get(name)?;
        let adapter = get(ADAPTER)?;
        let run = slot(adapter, "run")?;
        let size = slot(adapter, "bound")?;
        let requests = indices(proof.type_uses.iter(), &format!("{ns}.Request.r"));
        let functions = m["structural_projections"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["ordinal"] == id)
            .and_then(|p| p["functions"].as_array())
            .ok_or_else(|| format!("missing byte output projection for {name}"))?;
        let projected = functions
            .iter()
            .filter_map(|f| f["index"].as_u64())
            .collect::<BTreeSet<_>>();
        let runs = indices(
            proof
                .bindings
                .iter()
                .filter(|b| b.consumer == ADAPTER && b.index == run)
                .map(|b| &b.provider),
            &format!("{ns}.run_"),
        );
        let direct = proof
            .proof_uses
            .iter()
            .filter(|n| n.starts_with("c_") && n.contains("_capacity"));
        // The capacity theorem is a right-associated conjunction of bounds.
        // Its projections must supply the bound argument of the adapter.
        let mut supplies = proof
            .bindings
            .iter()
            .filter(|b| b.consumer == ADAPTER && b.index == size)
            .peekable();
        if !direct.eq([parent])
            || supplies.peek().is_none()
            || !supplies.all(|b| {
                b.provider == parent
                    || (matches!(b.provider.as_str(), "And.left" | "And.right")
                        && proof
                            .bindings
                            .iter()
                            .any(|p| p.consumer == b.provider && p.provider == parent))
            })
            || !proof
                .type_uses
                .contains("HaleIR.Structural.Output.Provides")
            || !proof.type_uses.contains(&format!("{ns}.source"))
            || !proof.type_uses.contains(&format!("{ns}.stream"))
            || requests.is_empty()
            || !requests.is_subset(&projected)
            || requests != entries
            || requests != runs
        {
            return Err(format!("byte output dependency mismatch for {name}"));
        }
        let producers = indices(proof.type_uses.iter(), &format!("{ns}.f"));
        let Some(&reference) = producers
            .first()
            .filter(|i| producers.len() == 1 && entries.contains(*i))
        else {
            return Err(format!("invalid byte reference for {name}"));
        };
        let calls = requests
            .iter()
            .map(|i| format!("`{ns}.Request.r{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut observation = |kind: &str, root: &str, premises: &str| {
            writeln!(checks, "run_cmd Lean.Elab.Command.liftTermElabM do
  checkOutput `HaleIR.Structural.Output.{kind} `{root} `{ns}.f{reference} `{ns}.source `{ns}.stream {budget} [{calls}] {premises}").unwrap();
        };
        observation("Provides", name, "[]");
        let fit = if let Some(fit) = bound.get("word_fit") {
            Some((theorem(fit, "theorem")?, "[]".to_owned()))
        } else {
            bound
                .get("conditional_word_fit")
                .map(|fit| conditions(fit, id, parent))
                .transpose()?
        };
        if let Some((root, premises)) = fit {
            let ready = get(root)?;
            let references = indices(ready.type_uses.iter(), &format!("{ns}.f"));
            // Ready.mk is a constructor. Its argument positions do not
            // appear in the theorem-to-theorem binding inventory. Check
            // the complete set of proof-only constants from the generated
            // module. One correct conjunct cannot stand in for a sibling
            // whose adapter or producer came from a different proof.
            let direct: BTreeSet<_> = ready
                .proof_uses
                .difference(&ready.type_uses)
                .filter(|n| {
                    declarations.get(*n).is_some_and(|d| {
                        d.module == "Proofs"
                            && !matches!(d.kind.as_str(), "constructor" | "inductive")
                    })
                })
                .cloned()
                .collect();
            let expected: BTreeSet<_> = references
                .iter()
                .map(|i| format!("{ns}.octets_{i}"))
                .chain(std::iter::once(name.to_owned()))
                .collect();
            if !ready.type_uses.contains("HaleIR.Structural.Output.Ready")
                || !ready.type_uses.contains(&format!("{ns}.source"))
                || !ready.type_uses.contains(&format!("{ns}.stream"))
                || indices(ready.type_uses.iter(), &format!("{ns}.Request.r")) != requests
                || references != producers
                || !ready
                    .proof_uses
                    .contains("HaleIR.Structural.Output.Ready.mk")
                || direct != expected
                || !direct.iter().all(|dep| get(dep).is_ok())
            {
                return Err(format!("byte range dependency mismatch for {root}"));
            }

            observation("Ready", root, &premises);
        }
    }
    if checks.is_empty() {
        return Ok(());
    }
    let helper = out.join("CheckByteRanges.lean");
    const CHECK: &str = include_str!("../../../../../../lean/Verification/CheckByteRanges.lean");
    std::fs::write(&helper, format!("{CHECK}\n{checks}")).map_err(|e| e.to_string())?;
    let status = Command::new(lake)
        .current_dir(dir)
        .args(["env", "lean"])
        .arg(&helper)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(
            "could not confirm capacity or byte range against the imported declarations".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::inventory;
    use super::{map_size, projected_size};
    use serde_json::json;

    #[test]
    fn a_word_observation_cannot_supply_a_bound_or_erase_a_member() {
        let fit = json!({"theorem":"c_2_word_fit", "scope":"model",
            "proves":"each_word_fits_one_byte", "reference":4,"members":[2,3],"arguments":1});
        let m = json!({
            "theorems":[{"ordinal":2,"theorem":"c_2"}], "not_emitted":[],
            "structural_projections":[{"ordinal":2,"theorem":"c_2_projection",
                "functions":[{"index":2,"name":"view"},{"index":3,"name":"calibrate"},
                             {"index":4,"name":"spec"}], "word_fit":fit}]
        });
        let (roots, coverage) = inventory(&m).unwrap();
        assert!(roots.contains("c_2_word_fit"));
        assert_eq!(
            coverage["claim_rows"][0]["structural_projection"]["word_fit"],
            fit
        );
        for (key, value) in [
            ("scope", json!("linked")),
            ("theorem", json!("c_2_capacity_bytes")),
            ("proves", json!("capacity")),
            ("arguments", json!(0)),
            ("reference", json!(9)),
            ("members", json!([2, 2])),
            ("members", json!([2, 9])),
            ("requires", json!(["each_word_fits_one_byte"])),
        ] {
            let mut bad = m.clone();
            bad["structural_projections"][0]["word_fit"][key] = value;
            assert!(inventory(&bad).is_err(), "{key}");
        }
        let mut bad = m;
        bad["sequence_bounds"] = json!([{"ordinal":2,"theorem":"c_2_capacity",
            "interpretation":"unsigned","unit":"nonterminal_constructor","argument":1}]);
        assert!(inventory(&bad).is_err());
    }

    #[test]
    fn map_sizes_preserve_members_and_count_elements_only() {
        let row = json!({
            "theorem":"c_7_map_size", "scope":"model", "unit":"nonterminal_constructor",
            "reference":8, "members":[2,3], "arguments":1, "per_element":2, "overhead":1
        });
        let m = json!({
            "theorems": [{"ordinal": 7, "theorem": "c_7"}], "not_emitted": [],
            "structural_projections": [{"ordinal": 7, "theorem": "c_7_projection",
                "functions": [{"index": 2, "name": "direct"}, {"index": 3, "name": "fused"},
                              {"index": 8, "name": "reference"}], "map_size": row}]
        });
        let (roots, coverage) = inventory(&m).unwrap();
        assert!(roots.contains("c_7_map_size"));
        assert_eq!(coverage["linked_claims"], 0);
        assert_eq!(
            coverage["claim_rows"][0]["structural_projection"]["map_size"],
            row
        );
        for (key, value) in [
            ("theorem", json!("c_6_map_size")),
            ("scope", json!("linked")),
            ("unit", json!("byte")),
            ("byte_fit", json!(true)),
            ("arguments", json!(9)),
            ("per_element", json!(0)),
            ("round_to", json!(3)),
            ("members", json!([])),
            ("members", json!([2, 2])),
            ("members", json!([2, 4])),
            ("reference", json!(4)),
        ] {
            let mut bad = m.clone();
            bad["structural_projections"][0]["map_size"][key] = value;
            assert!(inventory(&bad).is_err(), "{key}");
        }
        for key in ["writer_size", "reader_bound"] {
            let mut bad = m.clone();
            bad["structural_projections"][0][key] = row.clone();
            assert!(inventory(&bad).is_err());
        }
    }

    #[test]
    fn payload_counts_have_a_distinct_result_and_fail_closed_on_mixed_metadata() {
        let row = json!({
            "theorem":"c_9_payload_size","scope":"model","unit":"nonterminal_constructor",
            "tag":2,"field":0,"arguments":2,"members":[1],"reference":3,"minimum_overhead":5
        });
        let projection = json!({"payload_size":row});
        let bound = projected_size(&projection, 9).unwrap().unwrap();
        assert!(bound
            .result("P", "x0", "x0 x1")
            .contains("P.inputSpan ys + 5 ≤ P.inputSpan x0"));
        assert!(map_size(&row, 9).is_err());
        assert!(projected_size(&json!({"payload_size":row,"map_size":row}), 9).is_err());
        for (key, value) in [
            ("scope", json!("linked")),
            ("preserves_input", json!(true)),
            ("field", json!(-1)),
            ("tag", json!("2")),
            ("minimum_overhead", json!(0)),
            ("unit", json!("byte")),
        ] {
            let mut wrong = projection.clone();
            wrong["payload_size"][key] = value;
            assert!(projected_size(&wrong, 9).is_err(), "{key}");
        }
        let mut verified = projection.clone();
        let slice = json!({"theorem":"c_9_payload_slice","trailing":4});
        verified["payload_size"]["slice"] = slice.clone();
        assert_eq!(
            projected_size(&verified, 9).unwrap().unwrap().slice,
            Some("c_9_payload_slice")
        );
        for (key, value) in [
            ("theorem", json!("c_8_payload_slice")),
            ("theorem", json!("c_9_payload_size")),
            ("trailing", json!(5)),
            ("scope", json!("linked")),
        ] {
            let mut wrong = verified.clone();
            wrong["payload_size"]["slice"][key] = value;
            assert!(projected_size(&wrong, 9).is_err(), "{key}");
        }
        let mut same = projection;
        same["payload_size"]
            .as_object_mut()
            .unwrap()
            .remove("minimum_overhead");
        same["payload_size"]["preserves_input"] = true.into();
        let exact = projected_size(&same, 9).unwrap().unwrap();
        assert_eq!(
            exact.result("P", "x0", "x0 x1"),
            "P.payload (P.f3 x0 x1) = some x0"
        );
        same["payload_size"]["slice"] = slice;
        assert!(projected_size(&same, 9).is_err());
    }

    #[test]
    fn reader_bounds_cannot_be_relabelled_as_byte_fit_or_linked_evidence() {
        let row = json!({
            "theorem": "c_7_consumption", "member": 3, "reference": 8, "scope": "model",
            "unit": "nonterminal_constructor", "input_per_output": 4
        });
        let m = json!({
            "theorems": [{"ordinal": 7, "theorem": "c_7"}], "not_emitted": [],
            "structural_projections": [{"ordinal": 7, "theorem": "c_7_projection",
                "functions": [{"index": 3, "name": "scan"}, {"index": 8, "name": "reference"}],
                "reader_bound": row}]
        });
        let (roots, coverage) = inventory(&m).unwrap();
        assert!(roots.contains("c_7_consumption"));
        assert_eq!(coverage["linked_claims"], 0);
        assert_eq!(
            coverage["claim_rows"][0]["structural_projection"]["reader_bound"],
            row
        );
        for (key, value) in [
            ("theorem", json!("c_6_consumption")),
            ("scope", json!("linked")),
            ("unit", json!("byte")),
            ("byte_fit", json!(true)),
            ("input_per_output", json!(0)),
            ("member", json!(2)),
            ("reference", json!(9)),
        ] {
            let mut bad = m.clone();
            bad["structural_projections"][0]["reader_bound"][key] = value;
            assert!(inventory(&bad).is_err(), "{key}");
        }
        let mut ambiguous = m.clone();
        ambiguous["structural_projections"][0]["writer_size"] = row;
        assert!(inventory(&ambiguous).is_err());
    }

    #[test]
    fn byte_output_requires_one_structural_bound_and_all_conditions() {
        let bound = json!({
            "ordinal": 7, "theorem": "c_7_capacity_arg2", "argument": 2,
            "unit": "nonterminal_constructor", "interpretation": "unsigned",
            "byte_output": {
                "theorem": "c_7_capacity_arg2_buffer", "capacity": "c_7_capacity_arg2",
                "scope": "model", "conditional": true,
                "requires": ["address_and_room_fit", "each_word_fits_one_byte"],
                "backend_requires": ["input_mapping", "owned_writable_span",
                    "disjoint_live_inputs", "matching_stores_count_and_terminal"]
            }
        });
        let m = json!({
            "theorems": [{"ordinal": 7, "theorem": "c_7"}], "not_emitted": [],
            "structural_projections": [{"ordinal": 7, "theorem": "c_7_projection",
                "functions": [{"index": 2, "name": "limit"}]}],
            "sequence_bounds": [bound]
        });
        let (roots, summary) = inventory(&m).unwrap();
        assert!(roots.contains("c_7_capacity_arg2_buffer"));
        assert_eq!(summary["claim_rows"][0]["sequence_bound"], bound);
        assert_eq!(summary["linked_claims"], 0);
        for (key, value) in [
            ("theorem", json!("c_7_capacity_buffer")),
            ("capacity", json!("c_6_capacity_arg2")),
            ("scope", json!("linked")),
            ("conditional", json!(false)),
            ("requires", json!(["address_and_room_fit"])),
            ("backend_requires", json!([])),
            ("unconditional", json!(true)),
        ] {
            let mut bad = m.clone();
            bad["sequence_bounds"][0]["byte_output"][key] = value;
            assert!(inventory(&bad).is_err(), "{key}");
        }
        let mut fitted = m.clone();
        fitted["sequence_bounds"][0]["word_fit"] = json!({
            "theorem":"c_7_capacity_arg2_bytes", "adapter":"c_7_capacity_arg2_buffer",
            "proves":"each_word_fits_one_byte", "scope":"model"
        });
        let (all, checked) = inventory(&fitted).unwrap();
        assert!(all.contains("c_7_capacity_arg2_bytes"));
        assert_eq!(checked["linked_claims"], 0);
        for (key, value) in [
            ("theorem", json!("c_7_capacity_bytes")),
            ("scope", json!("linked")),
            ("adapter", json!("c_6_capacity_arg2_buffer")),
            ("proves", json!("owned_writable_span")),
        ] {
            let mut changed = fitted.clone();
            changed["sequence_bounds"][0]["word_fit"][key] = value;
            assert!(inventory(&changed).is_err());
        }
        fitted["sequence_bounds"][0]
            .as_object_mut()
            .unwrap()
            .remove("byte_output");
        assert!(inventory(&fitted).is_err());
        let mut missing = m.clone();
        missing["structural_projections"] = json!([]);
        assert!(inventory(&missing).is_err());

        let mut relabelled = m.clone();
        relabelled["sequence_bounds"][0]
            .as_object_mut()
            .unwrap()
            .remove("byte_output");
        relabelled["files"] = json!({"Artifact.lean":"digest"});
        relabelled["artifact"] = json!({
            "entries": [], "bindings": [{"ordinal": 7, "theorem": "c_7_capacity_arg2_buffer"}]
        });
        assert!(inventory(&relabelled)
            .unwrap_err()
            .contains("not an artifact binding"));
        relabelled["artifact"]["bindings"][0]["theorem"] = json!("c_7_capacity_arg2_bytes");
        assert!(inventory(&relabelled)
            .unwrap_err()
            .contains("not an artifact binding"));

        // A second valid-looking argument for the same claim cannot
        // silently overwrite the caller contract in claim_rows.
        let mut duplicate = m;
        duplicate["sequence_bounds"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "ordinal": 7, "theorem": "c_7_capacity", "argument": 1,
                "unit": "nonterminal_constructor", "interpretation": "unsigned"
            }));
        assert!(inventory(&duplicate).is_err());
    }

    #[test]
    fn traversal_bounds_keep_the_input_measure_and_model_scope() {
        let bound = json!({"theorem":"c_1_traversal_bound","scope":"model",
            "unit":"nonterminal_constructor","input":0,"reference":4,"members":[2,3],
            "arguments":1,"prepared":{"tag":2,"field":0,"producer":7}});
        let m = json!({
            "theorems":[{"ordinal":1,"theorem":"c_1"}],"not_emitted":[],
            "structural_projections":[{"ordinal":1,"theorem":"c_1_projection",
                "functions":[{"index":2,"name":"a"},{"index":3,"name":"b"},
                             {"index":4,"name":"spec"},{"index":7,"name":"prepare"}],
                "traversal_bound":bound}]
        });
        let (roots, coverage) = inventory(&m).unwrap();
        assert!(roots.contains("c_1_traversal_bound"));
        assert_eq!(
            coverage["claim_rows"][0]["structural_projection"]["traversal_bound"],
            bound
        );
        for (key, value) in [
            ("scope", json!("linked")),
            ("theorem", json!("c_1_capacity")),
            ("input", json!(1)),
            ("members", json!([2, 2])),
            ("unit", json!("byte")),
            ("arguments", json!(0)),
            ("prepared", json!({"tag":2,"field":0,"producer":8})),
            ("prepared", json!({"tag":2,"field":0})),
        ] {
            let mut bad = m.clone();
            bad["structural_projections"][0]["traversal_bound"][key] = value;
            assert!(inventory(&bad).is_err(), "{key}");
        }
        for key in ["map_size", "reader_bound", "payload_size", "writer_size"] {
            let mut bad = m.clone();
            bad["structural_projections"][0][key] = bound.clone();
            assert!(inventory(&bad).is_err(), "{key}");
        }
    }
}
