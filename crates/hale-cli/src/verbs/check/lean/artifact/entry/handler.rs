//! Hold a method that has a model step to that step on its linked
//! body. The model gives each `@idempotent` method one step: the state
//! after it and its reply, from the state before it and the request.
//! It composes a step for a caller that adapts a request, makes one
//! such call and adapts the reply. Lean follows the linked method's
//! instructions, derives what every run leaves in the state words and
//! returns, and proves that equal to the model's step. The premises
//! are separation of the state words, that the routines the method
//! calls keep them, and an allocator that returns memory nothing else
//! occupies.
//!
//! A method outside the shapes read here keeps its model evidence and
//! is listed as open: nothing is refused on its account.
use super::*;
mod wasm;
use crate::verbs::check::lean::idempotency::Discovery;
use crate::verbs::check::lean::lean_string;
use hale_model::proof::Method;
use hale_model::FunctionId;
use hale_types::proof::method::{repeated, Repetition};
use record::Cell;

const REPLY: &str = include_str!("../../../../../../../../lean/Verification/Reply.lean");

/// Routines that return a fresh object, whose size is their second
/// argument.
const ALLOCS: [&str; 2] = ["lotus_arena_alloc", "lotus_arena_alloc_reusable"];
/// A routine that answers a question about a pointer and writes nothing.
const ASKS: &str = "lotus_arena_contains_ptr";

/// How the model nests a step's state: a method's own fields, or the
/// fields a caller keeps beside its child's state.
#[derive(Clone)]
enum Shape {
    Leaf(usize),
    Framed(usize, Box<Shape>),
}

fn tuple(items: &[String]) -> String {
    let mut items = items.to_vec();
    items.push("()".into());
    format!("({})", items.join(", "))
}

impl Shape {
    /// The model's state value over the listed words.
    fn pack(&self, names: &[String]) -> String {
        match self {
            Shape::Leaf(_) => tuple(names),
            Shape::Framed(k, inner) => {
                format!("({}, {})", tuple(&names[..*k]), inner.pack(&names[*k..]))
            }
        }
    }

    /// Each word of the state value `r`, in the same order.
    fn unpack(&self, r: &str) -> Vec<String> {
        let words = |n: usize, r: &str| {
            (0..n)
                .map(|i| format!("{r}{}.1", ".2".repeat(i)))
                .collect::<Vec<_>>()
        };
        match self {
            Shape::Leaf(n) => words(*n, r),
            Shape::Framed(k, inner) => {
                let mut out = words(*k, &format!("{r}.1"));
                out.extend(inner.unpack(&format!("{r}.2")));
                out
            }
        }
    }

    fn ty(&self) -> String {
        let row = |n: usize| format!("{}Unit", "W × ".repeat(n));
        match self {
            Shape::Leaf(n) => row(*n),
            Shape::Framed(k, inner) => format!("({}) × ({})", row(*k), inner.ty()),
        }
    }
}

/// What a step replies: nothing, a word, or a record of one word.
#[derive(Clone, Copy, PartialEq)]
enum Out {
    Nothing,
    Word,
    Record,
}

/// One of the model's arguments: the word of an argument register, or
/// a word of a record whose pointer arrives in one. The register is
/// counted among the argument registers.
#[derive(Clone, Copy)]
enum Input {
    Register(usize),
    Given(usize, usize),
}

/// The model's arguments on the machine. Each parameter takes the next
/// argument register. A record arrives as a pointer, and its fields
/// are its words in order.
fn inputs(arguments: &[String]) -> Result<Vec<Input>, &'static str> {
    let mut params: Vec<&str> = vec![];
    let mut out = vec![];
    for (i, a) in arguments.iter().enumerate() {
        match a.split_once('.') {
            None => {
                params.push(a);
                out.push(Input::Register(params.len() - 1));
            }
            Some((param, field)) => {
                if field.contains('.') {
                    return Err("a record inside a record argument");
                }
                let reg = params.iter().position(|p| *p == param).unwrap_or_else(|| {
                    params.push(param);
                    params.len() - 1
                });
                let before = arguments[..i]
                    .iter()
                    .filter(|b| b.split_once('.').is_some_and(|(p, _)| p == param))
                    .count();
                out.push(Input::Given(reg, 8 * before));
            }
        }
    }
    Ok(out)
}

/// What the linked check needs to hold one method to its step.
struct Plan {
    cells: Vec<Cell>,
    shape: Shape,
    inputs: Vec<Input>,
    out: Out,
    /// The model's definitions the step unfolds to.
    unfold: Vec<String>,
    /// The model's theorem that the step repeats, where it has one.
    law: Option<String>,
    /// The field each state word is, as the model names it: a field
    /// of the receiver, or `child.field`. A claim is read on the linked
    /// body only where the model lists the same fields in this order.
    names: Vec<String>,
    /// The errors the method can fail with, each with the number the
    /// compiled method stores for it. Empty for a method that cannot.
    fails: Vec<(String, usize)>,
    /// Whether the step is the model's `Functional.method_N`, over the
    /// state words in one row, and not its `method_N`. The model has
    /// that form of a caller's step whether or not its callee repeats.
    functional: bool,
}

impl Plan {
    /// The model's definition the linked method is held to.
    fn model(&self, id: usize) -> String {
        if self.functional {
            format!("Functional.method_{id}")
        } else {
            format!("method_{id}")
        }
    }
}

/// The plan of a method with a step of its own. `direct` says the
/// model has that step as `Functional.method_N` alone: a method a
/// claim selects, with no annotation and no caller above it.
fn leaf(
    model: &ApplicationModel,
    id: FunctionId,
    m: &Method,
    width: usize,
    direct: bool,
    flag: bool,
) -> Result<Plan, &'static str> {
    // A method that can fail returns whether it did, and writes its
    // reply and the error's number through pointers after its
    // arguments. It is read where the reader follows the flag it
    // returns, and where the model has its guarded `method_N`.
    let fails: Vec<_> = m
        .rejections
        .iter()
        .map(|r| (r.variant.clone(), r.index))
        .collect();
    if m.reply_fields.is_some() {
        return Err("a record reply");
    }
    if !fails.is_empty() && (!flag || direct) {
        return Err("a method that can fail writes its result through a pointer");
    }
    // With a payload in any constructor of the error type the compiler
    // hands every error over as an object it allocates, the errors
    // without a payload included. No number is stored then, so there
    // is nothing here to hold the method to. This is the source's
    // layout, whatever the linked file was built from.
    if m.rejections.iter().any(|r| !r.tagged) {
        return Err("an error type with a payload variant is handed over as an object");
    }
    let f = &model.entities.functions[id.index()];
    let (locus, _) = f.name.split_once("::").ok_or("not a method")?;
    let cells = m
        .fields
        .iter()
        .map(|field| {
            heap::field_offset(model, locus, (8 * width) as u32, field, 64).map(Cell::Direct)
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "state outside the receiver's own words")?;
    // The repeat of a method that can fail is not carried over yet.
    let proved =
        !direct && fails.is_empty() && matches!(repeated(m), Repetition::Proved { .. });
    // The model ties a claim's invocation to `method_N` only for a
    // method whose step it proved to repeat. For any other it has the
    // step as `Functional.method_N` too, where a claim selects the
    // method, and a native method is held to that form, so that a
    // claim about it can be bound.
    let functional = direct
        || !proved
            && fails.is_empty()
            && width == 8
            && model
                .analyses
                .proof_bodies
                .subjects
                .get(&id)
                .and_then(|step| step.as_ref().ok())
                .is_some_and(|step| step.fields == m.fields && step.arguments == m.arguments);
    let id = id.index();
    let plan = Plan {
        cells,
        shape: Shape::Leaf(m.fields.len()),
        inputs: inputs(&m.arguments)?,
        out: if m.reply.is_empty() {
            Out::Nothing
        } else {
            Out::Word
        },
        unfold: vec![],
        law: proved.then(|| format!("idempotent_{id}")),
        names: m.fields.clone(),
        fails,
        functional,
    };
    let mut unfold = vec![plan.model(id)];
    if !plan.fails.is_empty() {
        unfold.extend([
            "HaleRetry.guarded".to_owned(),
            format!("reject_{id}"),
            format!("commit_{id}"),
        ]);
    }
    Ok(Plan { unfold, ..plan })
}

/// The plan of a method with a step of its own, or of a caller the
/// model composes one for from its callee's.
fn plan(
    model: &ApplicationModel,
    inferred: &Discovery,
    id: FunctionId,
    depth: usize,
    width: usize,
    flag: bool,
) -> Result<Plan, &'static str> {
    let facts = &model.analyses.proof_bodies;
    if let Some(step) = facts.methods.get(&id).or_else(|| inferred.leaves.get(&id)) {
        return leaf(
            model,
            id,
            step.as_ref().map_err(|_| "no model step")?,
            width,
            false,
            flag,
        );
    }
    if let Some(step) = direct(facts, inferred, id).filter(|_| width == 8) {
        return leaf(model, id, step, width, true, flag);
    }
    let a = facts
        .adapters
        .iter()
        .chain(&inferred.calls)
        .find(|(caller, _)| *caller == id)
        .and_then(|(_, step)| step.as_ref().ok())
        .ok_or("no model step")?;
    if depth > 8 {
        return Err("a chain of callers deeper than is read");
    }
    let inner = plan(model, inferred, a.target, depth + 1, width, flag)?;
    // A caller of a method that can fail adapts a failure as well as
    // a reply, which is not read yet.
    if !inner.fails.is_empty() {
        return Err("a call to a method that can fail");
    }
    let f = &model.entities.functions[id.index()];
    let (locus, _) = f.name.split_once("::").ok_or("not a method")?;
    let (cells, shape) = match &a.child {
        Some(child) => {
            let pointer = |key: &str| key == child;
            let at = record::slot(model, locus, child, &pointer, width)
                .map_err(|_| "the child is not a word of the receiver")?;
            let mut cells = a
                .frame
                .iter()
                .map(|kept| record::slot(model, locus, kept, &pointer, width).map(Cell::Direct))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "a kept field outside the receiver's own words")?;
            for c in &inner.cells {
                match c {
                    Cell::Direct(o) => cells.push(Cell::Behind(at, *o)),
                    Cell::Behind(..) => return Err("a child of a child"),
                }
            }
            (
                cells,
                Shape::Framed(a.frame.len(), Box::new(inner.shape.clone())),
            )
        }
        None => (inner.cells.clone(), inner.shape.clone()),
    };
    // The caller's kept fields, then its callee's, which are the
    // child's where the call goes through one.
    let names = a
        .frame
        .iter()
        .cloned()
        .chain(inner.names.iter().map(|field| match &a.child {
            Some(child) => format!("{child}.{field}"),
            None => field.clone(),
        }))
        .collect::<Vec<_>>();
    // The model composes a caller's `method_N` only where its callee's
    // step repeats. Its `Functional.method_N`, which its claims about
    // the caller are stated over, it has either way, and a native
    // method is held to that one: the same words, in one row.
    if inner.law.is_none() {
        let none = "the callee's step has no repetition proof, so the model composes none";
        let m = facts
            .subjects
            .get(&id)
            .and_then(|step| step.as_ref().ok())
            .filter(|m| width == 8 && m.fields == names)
            .ok_or(none)?;
        let out = match (m.reply.len(), m.reply_fields.is_some()) {
            (0, _) => Out::Nothing,
            (1, false) => Out::Word,
            (1, true) => Out::Record,
            _ => return Err("a reply of several words"),
        };
        return Ok(Plan {
            shape: Shape::Leaf(cells.len()),
            cells,
            inputs: inputs(&m.arguments)?,
            out,
            unfold: vec![format!("Functional.method_{}", id.index())],
            law: None,
            names,
            fails: vec![],
            functional: true,
        });
    }
    let id = id.index();
    let mut unfold = inner.unfold.clone();
    unfold.extend([
        format!("method_{id}"),
        format!("prepare_{id}"),
        format!("reply_{id}"),
        format!("request_{id}"),
        format!("resume_{id}"),
        format!("capture_{id}"),
    ]);
    // The two ways the model composes a step. A package has them only
    // where it has a composed step.
    for rule in [
        "HaleCore.Retry.throughChild",
        "HaleCore.Retry.throughSelf",
        "HaleIR.runWrites",
        "HaleIR.write",
    ] {
        if !unfold.iter().any(|u| u == rule) {
            unfold.push(rule.to_owned());
        }
    }
    Ok(Plan {
        cells,
        shape,
        inputs: inputs(&a.arguments)?,
        out: if a.result_field.is_some() {
            Out::Record
        } else {
            Out::Word
        },
        unfold,
        law: Some(format!("idempotent_{id}.1")),
        names,
        fails: vec![],
        functional: false,
    })
}

/// The step of a method a claim selects directly: one the model has
/// neither in its table of annotated methods nor as part of a chain it
/// found, and whose step is its own body, not a call.
fn direct<'a>(
    facts: &'a hale_model::proof::Facts,
    inferred: &Discovery,
    id: FunctionId,
) -> Option<&'a Method> {
    use hale_model::proof::MethodSource;
    if facts.methods.contains_key(&id)
        || inferred.ids.contains(&id.index())
        || facts.adapters.iter().any(|(caller, _)| *caller == id)
    {
        return None;
    }
    facts
        .subjects
        .get(&id)
        .and_then(|step| step.as_ref().ok())
        .filter(|step| matches!(step.program, MethodSource::Frame(_)))
}

/// A method the linked check reads, or why it does not.
pub(super) struct Handler {
    id: usize,
    plan: Result<Plan, &'static str>,
}

/// Every method with a model step, on a target that has a reader.
pub(super) fn select(model: &ApplicationModel, target: TargetSpec) -> Vec<Handler> {
    if !record::followed(target) {
        return vec![];
    }
    let facts = &model.analyses.proof_bodies;
    // A service can be selected through an invocation without any
    // repository annotation. Use the model emitter's discovery for
    // both the roots and the callees of composed steps.
    let inferred = Discovery::collect(facts);
    let native = target.arch != TargetArch::Wasm32;
    let own = facts
        .methods
        .iter()
        .chain(&inferred.leaves)
        .filter(|(_, step)| step.is_ok())
        .map(|(id, _)| *id)
        // A method a claim selects with nothing above it. The Wasm
        // target reads such a method as a direct receiver elsewhere.
        .chain(
            facts
                .subjects
                .keys()
                .copied()
                .filter(|id| native && direct(facts, &inferred, *id).is_some()),
        );
    let composed = facts
        .adapters
        .iter()
        .chain(&inferred.calls)
        .filter(|(_, step)| step.is_ok())
        .map(|(id, _)| *id);
    own.chain(composed)
        .map(|id| Handler {
            id: id.index(),
            plan: plan(
                model,
                &inferred,
                id,
                0,
                if target.arch == TargetArch::Wasm32 {
                    4
                } else {
                    8
                },
                // The flag comes back in a whole register on ARM64 and
                // in a byte register on x86-64.
                native,
            ),
        })
        .collect()
}

/// A method held to its step, as the claims about it need it: the
/// terms of its `handles` theorem, and how the model's words arrive.
pub(super) struct Linked {
    id: usize,
    symbol: String,
    /// The width, receiver, stack, allocators, scope, registers, given
    /// words and tree that `handles` is stated over.
    terms: String,
    shape: Shape,
    out: Out,
    /// The state words, and each model argument's place among the
    /// inputs as the machine orders them.
    cells: usize,
    arrive: Vec<usize>,
    /// The field each state word is, as the model names it.
    names: Vec<String>,
    functional: bool,
}

/// `_ | ⟨x0, _ | ⟨x1, _ | ⟨_, _⟩⟩⟩`: a list of exactly these names.
fn exactly(names: &[String]) -> String {
    let mut pattern = "_ | ⟨_, _⟩".to_owned();
    for name in names.iter().rev() {
        pattern = format!("_ | ⟨{name}, {pattern}⟩");
    }
    pattern
}

pub(super) fn emit(
    handlers: &[Handler],
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
) -> Result<(Vec<serde_json::Value>, Vec<Linked>), String> {
    let mut rows = vec![];
    let mut linked = vec![];
    if target.arch == TargetArch::Wasm32 {
        return Ok((wasm::emit(handlers, model, text, entries), linked));
    }
    let Some((decode, receiver, stack, registers)) = record::reader(target) else {
        return Ok((rows, linked));
    };
    let mut ready = None;
    for h in handlers {
        let f = &model.entities.functions[h.id];
        let symbol = f.name.replace("::", ".");
        let open =
            |why: &str| json!({"function":h.id,"method":f.display,"status":"open","reason":why});
        let p = match &h.plan {
            Ok(p) => p,
            Err(why) => {
                rows.push(open(why));
                continue;
            }
        };
        // The receiver takes the first register, and each parameter one
        // of the rest.
        let used = p
            .inputs
            .iter()
            .map(|i| match i {
                Input::Register(r) | Input::Given(r, _) => r + 1,
            })
            .max()
            .unwrap_or(0);
        // A method that can fail takes pointers after its parameters:
        // one for its reply, unless it replies nothing, then one for
        // the error's number, which is four bytes.
        let mut outs: Vec<(u32, &str)> = vec![];
        if !p.fails.is_empty() {
            let hidden = if p.out == Out::Nothing { 1 } else { 2 };
            if used + hidden > registers.len() {
                rows.push(open("more arguments than arrive in registers"));
                continue;
            }
            if p.out != Out::Nothing {
                outs.push((registers[used], ".eight"));
            }
            outs.push((registers[used + outs.len()], ".four"));
        }
        if used > registers.len() {
            rows.push(open("more arguments than arrive in registers"));
            continue;
        }
        // An artifact built before methods were kept for this check
        // does not have the method to read, and a seam the compiler
        // folded into its caller has no body of its own. Only that is
        // open. A file that is not a linked artifact of this target,
        // or a method whose body cannot be taken from it, refuses the
        // artifact proof.
        if !native_window::defined(target, bytes, &symbol, false)? {
            rows.push(open("the method is not in the linked file"));
            continue;
        }
        let w = window_size(target, bytes, &symbol, false, 512)?;
        if ready.is_none() {
            record::base(text);
            if !text.contains(REPLY) {
                text.push_str(REPLY);
            }
            let (panic, mut calls) = record::routines(target, bytes)?;
            let address = |s: &str| window(target, bytes, s, true).map(|w| w.address);
            if let Ok(a) = address(ASKS) {
                calls.insert(ASKS.to_owned(), a);
            }
            let mut allocs = BTreeMap::new();
            for name in ALLOCS {
                if let Ok(a) = address(name) {
                    allocs.insert(name.to_owned(), a);
                }
            }
            ready = Some((panic, calls, allocs));
        }
        let (panic, calls, allocs) = ready.as_ref().unwrap();
        let listed =
            |m: &BTreeMap<String, u64>| lean_list(&m.values().copied().collect::<Vec<_>>());
        let quiet = lean_list(
            &calls
                .values()
                .chain(allocs.values())
                .copied()
                .collect::<Vec<_>>(),
        );
        let (calls_l, allocs_l) = (listed(calls), listed(allocs));
        let id = h.id;
        // On x86-64 a method that can fail returns its flag in a byte
        // register, and the rest of the returned word is what that
        // register held. Such a method is read with the byte forms and
        // held to the low byte of what it returns.
        let bytewise = !p.fails.is_empty() && decode == "followSysV";
        let tree = if bytewise {
            format!("def hbytes_{id} : List Nat := {}\ndef hread_{id} : HaleTrace.Tree := HaleTrace.followSysVBytes {} [{panic}] {quiet} hbytes_{id}\n/-- The tree of the linked method with each returned word cut to its low\n    byte: the same events (`Tree.low8_run`), and the low byte of what it\n    returns (`Tree.low8_value`). -/\ndef htree_{id} : HaleTrace.Tree := hread_{id}.low8",lean_list(w.bytes),w.address)
        } else {
            format!("def hbytes_{id} : List Nat := {}\ndef htree_{id} : HaleTrace.Tree := HaleTrace.{decode} {} [{panic}] {quiet} hbytes_{id}",lean_list(w.bytes),w.address)
        };
        if !p.fails.is_empty() {
            sends(
                text,
                id,
                &symbol,
                p,
                Decoded {
                    tree,
                    width: ".eight",
                    receiver,
                    stack,
                    registers,
                    calls_l,
                    allocs_l,
                },
                &outs,
            );
            let mut runtime = calls.clone();
            runtime.extend(allocs.clone());
            runtime.insert("lotus_root_panic".to_owned(), *panic);
            entries.push(json!({"function":id,"abi":"hale-method",
                "evidence":"instruction-semantics","symbol":symbol,"arity":p.inputs.len(),
                "cells":p.cells.iter().map(|c| c.json()).collect::<Vec<_>>(),"pointer_bytes":8,
                "slots":outs.iter().map(|(r, w)| json!([r, if *w == ".four" { 4 } else { 8 }])).collect::<Vec<_>>(),
                "errors":p.fails.iter().map(|(name, index)| json!([name, index])).collect::<Vec<_>>(),
                "model":format!("method_{id}"),"run":format!("hrun_{id}"),
                "execution":format!("handles_{id}"),
                "address":w.address,"offset":w.offset,"window":w.bytes.len(),
                "runtime":{"targets":runtime},
                "requires":"the state words, the words the caller hands over and the caller's result slots share no byte, the called routines leave them unchanged, and an allocation returns memory that nothing else occupies"}));
            rows.push(json!({"function":id,"method":f.display,"status":"linked",
                "theorem":format!("handles_{id}"),"reply":p.out != Out::Nothing,"fails":true}));
            continue;
        }
        linked.push(prove(
            text,
            id,
            &symbol,
            p,
            Decoded {
                tree,
                width: ".eight",
                receiver,
                stack,
                registers,
                calls_l,
                allocs_l,
            },
        ));
        let n = p.inputs.len();
        let repeats = p.law.as_ref();
        let mut runtime = calls.clone();
        runtime.extend(allocs.clone());
        runtime.insert("lotus_root_panic".to_owned(), *panic);
        let mut entry = json!({"function":id,"abi":"hale-method",
            "evidence":"instruction-semantics","symbol":symbol,"arity":n,
            "cells":p.cells.iter().map(|c| c.json()).collect::<Vec<_>>(),"pointer_bytes":8,
            "model":p.model(id),"run":format!("hrun_{id}"),
            "execution":format!("handles_{id}"),
            "address":w.address,"offset":w.offset,"window":w.bytes.len(),
            "runtime":{"targets":runtime},
            "requires":"the state words share no byte with each other or with a word the caller hands over, the called routines leave both unchanged, and an allocation returns memory that nothing else occupies"});
        let mut row = json!({"function":id,"method":f.display,"status":"linked",
            "theorem":format!("handles_{id}"),"reply":p.out != Out::Nothing});
        if repeats.is_some() {
            entry["repetition"] = json!(format!("repeats_{id}"));
            row["repetition"] = json!(format!("repeats_{id}"));
        }
        entries.push(entry);
        rows.push(row);
    }
    Ok((rows, linked))
}

/// The body, machine locations and runtime roles that parameterize
/// the shared state and reply proof. The model supplies the step.
struct Decoded<'a> {
    tree: String,
    width: &'static str,
    receiver: u32,
    stack: u32,
    registers: &'a [u32],
    calls_l: String,
    allocs_l: String,
}

/// The proof of a method that can fail: the state it leaves, the flag
/// it returns and what it writes through the caller's result slots,
/// against the model's guarded step. `outs` are the registers the
/// slots' addresses arrive in, each with the slot's width.
fn sends(
    text: &mut String,
    id: usize,
    symbol: &str,
    p: &Plan,
    decoded: Decoded<'_>,
    outs: &[(u32, &str)],
) {
    let Decoded {
        tree,
        receiver,
        stack,
        registers,
        calls_l,
        allocs_l,
        ..
    } = decoded;
    let d = p.cells.len();
    let n = p.inputs.len();
    let state = (0..d).map(|i| format!("s{i}")).collect::<Vec<_>>();
    let request = (0..n).map(|i| format!("a{i}")).collect::<Vec<_>>();
    let by = |given: bool| {
        p.inputs
            .iter()
            .enumerate()
            .filter(move |(_, i)| matches!(i, Input::Given(..)) == given)
    };
    let regs = lean_list(
        &by(false)
            .map(|(_, i)| match i {
                Input::Register(r) | Input::Given(r, _) => registers[*r],
            })
            .collect::<Vec<_>>(),
    );
    let givens = lean_list(
        &by(true)
            .map(|(_, i)| match i {
                Input::Given(r, off) => format!("({}, {off})", registers[*r]),
                Input::Register(_) => unreachable!(),
            })
            .collect::<Vec<_>>(),
    );
    let arrive = by(false)
        .chain(by(true))
        .map(|(k, _)| request[k].clone())
        .collect::<Vec<_>>();
    // Each slot's word at entry is an input too, after the rest.
    let kept = (0..outs.len()).map(|i| format!("k{i}")).collect::<Vec<_>>();
    let all = state
        .iter()
        .chain(&arrive)
        .chain(&kept)
        .cloned()
        .collect::<Vec<_>>();
    let vars = all.join(" ");
    let list = lean_list(&all);
    let holes = vec!["_"; d + n + outs.len()].join(" ");
    let outs_l = lean_list(
        &outs
            .iter()
            .map(|(r, w)| format!("({r}, {w})"))
            .collect::<Vec<_>>(),
    );
    let scope = lean_list(&p.cells.iter().map(|c| c.lean()).collect::<Vec<_>>());
    let step = format!("method_{id} {} {}", p.shape.pack(&state), tuple(&request));
    let after = lean_list(&p.shape.unpack("r"));
    let unfold = p.unfold.join(", ");
    // The error's number by its name, as the model names it.
    let number = p
        .fails
        .iter()
        .map(|(name, index)| format!("if e = {} then ({index} : W) else ", lean_string(name)))
        .collect::<String>();
    let err = kept.last().unwrap();
    // Where the flag comes back in a byte register the tree is the
    // linked method's with each returned word cut to its low byte, and
    // the statement about the flag is one about that byte.
    let flag = if tree.contains(".low8") {
        "a word whose low byte is 1"
    } else {
        "1"
    };
    let mut slots = vec![];
    if p.out != Out::Nothing {
        slots.push(format!(
            "(match ({step}).2 with | .ok (some v) => v | _ => {})",
            kept[0]
        ));
    }
    slots.push(format!(
        "(match ({step}).2 with | .error e => ({number}0) | .ok _ => {err})"
    ));
    writeln!(
        text,
        "
/-- The words `{symbol}`'s model step is over, in the model's order. -/
def hscope_{id} : List HaleTrace.Cell := {scope}
{tree}
def hcode_{id} : Option (List HaleTrace.Pos × HaleTrace.Reply HaleTrace.Pos × List HaleTrace.Pos) :=
  HaleTrace.dispatch .eight {receiver} {calls_l} {allocs_l} hscope_{id} {regs} {givens} {outs_l} htree_{id}

/-- The model's step of `{symbol}` on the state words: `method_{id}`,
    which comes from the source alone. A rejection leaves the state. -/
def hstate_{id} (all : List W) : List W :=
  match all with
  | {list} => let r := ({step}).1; {after}
  | _ => []

/-- `{symbol}` returns whether it failed. -/
def hreply_{id} (all : List W) : HaleTrace.Reply W :=
  match all with
  | {list} => .word (match ({step}).2 with | .error _ => 1 | .ok _ => 0)
  | _ => .other

/-- What `{symbol}` leaves in the caller's slots: its reply where it
    succeeds, the error's number where it fails, and what a slot held
    at entry where the method has nothing to put there. -/
def hslots_{id} (all : List W) : List W :=
  match all with
  | {list} => {}
  | _ => []

/-- What the linked method leaves in the state words, returns and
    writes through its slots is the model's step, for every state and
    every request. -/
theorem hrun_{id} ({vars} : W) :
    HaleTrace.settle {d} hcode_{id} {list} =
      some (hstate_{id} {list}, hreply_{id} {list}, hslots_{id} {list}) := by
  conv => lhs; arg 2; cbv
  simp [HaleTrace.settle, HaleTrace.Reply.map, hstate_{id}, hreply_{id}, hslots_{id}, {unfold},
    HaleIR.eval, HaleTrace.Pos.eval, HaleTrace.Rel.holds, List.getD, BitVec.slt, BitVec.sle] <;>
    (repeat' split) <;> (try simp_all) <;> first | (apply BitVec.eq_of_toInt_eq; omega) | grind

/-- The linked method realizes the model's step. Every run of it,
    replayed on the memory it started with, leaves the state words as
    `method_{id}` gives them, returns {flag} where `method_{id}` fails and 0
    where it does not, and leaves the error's number or the reply in
    the caller's slot for it. The premises are in `HaleTrace.Sends`.
    The statement names no instruction. -/
theorem handles_{id} :
    HaleTrace.Sends .eight {receiver} {stack} {allocs_l} hscope_{id} {regs} {givens} {outs_l}
      htree_{id} hstate_{id} hreply_{id} hslots_{id} :=
  HaleTrace.sends_of_program {stack} fun _ _ => hrun_{id} {holes}",
        lean_list(&slots),
    )
    .unwrap();
}

fn prove(text: &mut String, id: usize, symbol: &str, p: &Plan, decoded: Decoded<'_>) -> Linked {
    let Decoded {
        tree,
        width,
        receiver,
        stack,
        registers,
        calls_l,
        allocs_l,
    } = decoded;
    let d = p.cells.len();
    let n = p.inputs.len();
    let state = (0..d).map(|i| format!("s{i}")).collect::<Vec<_>>();
    let request = (0..n).map(|i| format!("a{i}")).collect::<Vec<_>>();
    // The machine's order of the inputs: the argument registers'
    // words, then the words handed over by pointer.
    let by = |given: bool| {
        p.inputs
            .iter()
            .enumerate()
            .filter(move |(_, i)| matches!(i, Input::Given(..)) == given)
    };
    let regs = lean_list(
        &by(false)
            .map(|(_, i)| match i {
                Input::Register(r) | Input::Given(r, _) => registers[*r],
            })
            .collect::<Vec<_>>(),
    );
    let givens = lean_list(
        &by(true)
            .map(|(_, i)| match i {
                Input::Given(r, off) => format!("({}, {off})", registers[*r]),
                Input::Register(_) => unreachable!(),
            })
            .collect::<Vec<_>>(),
    );
    let arrive = by(false)
        .chain(by(true))
        .map(|(k, _)| request[k].clone())
        .collect::<Vec<_>>();
    let all = state.iter().chain(&arrive).cloned().collect::<Vec<_>>();
    let vars = all.join(" ");
    let list = lean_list(&all);
    let holes = vec!["_"; d + n].join(" ");
    let scope = lean_list(&p.cells.iter().map(|c| c.lean()).collect::<Vec<_>>());
    let model = p.model(id);
    let step = format!("{model} {} {}", p.shape.pack(&state), tuple(&request));
    let after = lean_list(&p.shape.unpack("r"));
    let unfold = p.unfold.join(", ");
    // The Wasm reader resolves symbols and signatures from the module.
    // Limit the larger reduction budget to that closed calculation.
    let reduce = if width == ".four" {
        "set_option cbv.maxSteps 600000 in\n    "
    } else {
        ""
    };
    // A unit method's return register holds nothing the model
    // speaks of, so it owes the state alone. `code` is where the
    // analysis's result stands in the left side of `hrun`, to
    // compute that and nothing with a variable in it.
    let (reply, run, code, lemma) = match p.out {
        Out::Nothing => (
            format!(
                "
/-- `{symbol}` replies nothing. -/
def hreply_{id} (_ : List W) : HaleTrace.Reply W := .other
"
            ),
            format!(
                "(HaleTrace.reply {d} hcode_{id} {list}).map Prod.fst =
      some (hstate_{id} {list})"
            ),
            "lhs; arg 2; arg 2",
            "answers_state_of_program",
        ),
        out => {
            // `method_N` replies an optional word, whatever the method
            // returns it in. `Functional.method_N` replies a record as
            // the row of its fields.
            let (what, replied) = match (out, p.functional) {
                (Out::Word, _) => (
                    "the word it returns",
                    format!("HaleTrace.Reply.ofOption ({step}).2"),
                ),
                (_, false) => (
                    "a record of the one word",
                    format!("HaleTrace.Reply.ofRecord ({step}).2"),
                ),
                (_, true) => (
                    "a record of the one word",
                    format!("HaleTrace.Reply.record [({step}).2.1]"),
                ),
            };
            (
                format!(
                    "
/-- The model's reply of `{symbol}`: {what}. -/
def hreply_{id} (all : List W) : HaleTrace.Reply W :=
  match all with
  | {list} => {replied}
  | _ => .other
"
                ),
                format!(
                    "HaleTrace.reply {d} hcode_{id} {list} =
      some (hstate_{id} {list}, hreply_{id} {list})"
                ),
                "lhs; arg 2",
                "answers_of_program",
            )
        }
    };
    writeln!(
        text,
        "
/-- The words `{symbol}`'s model step is over, in the model's order. -/
def hscope_{id} : List HaleTrace.Cell := {scope}
{tree}
def hcode_{id} : Option (List HaleTrace.Pos × HaleTrace.Reply HaleTrace.Pos) :=
  HaleTrace.respond {width} {receiver} {calls_l} {allocs_l} hscope_{id} {regs} {givens} htree_{id}

/-- The model's step of `{symbol}` on the state words: `{model}`,
    which comes from the source alone, applied to the state words at
    entry and the request. -/
def hstate_{id} (all : List W) : List W :=
  match all with
  | {list} => let r := ({step}).1; {after}
  | _ => []
{reply}
/-- What the linked method leaves in the state words and returns is
    the model's step, for every state and every request. -/
theorem hrun_{id} ({vars} : W) :
    {run} := by
  {reduce}conv => {code}; cbv
  simp [HaleTrace.reply, HaleTrace.Reply.map, HaleTrace.Reply.ofOption, HaleTrace.Reply.ofRecord,
    hstate_{id}, hreply_{id}, {unfold},
    HaleIR.eval, HaleTrace.Pos.eval, HaleTrace.Rel.holds, List.getD, BitVec.slt, BitVec.sle] <;>
    (repeat' split) <;> (try simp_all) <;> first | (apply BitVec.eq_of_toInt_eq; omega) | grind

/-- The linked method realizes the model's step. Every run of it,
    replayed on the memory it started with, leaves the state words as
    `{model}` gives them and delivers the reply `{model}` gives:
    whatever the registers at entry and whatever each untracked load
    and each call returns. The premises are in `HaleTrace.Answers`. The
    statement names no instruction. -/
theorem handles_{id} :
    HaleTrace.Answers {width} {receiver} {stack} {allocs_l} hscope_{id} {regs} {givens} htree_{id}
      hstate_{id} hreply_{id} :=
  HaleTrace.{lemma} {stack} fun _ _ => hrun_{id} {holes}",
    )
    .unwrap();
    // Where the model proves the step repeats, the linked method
    // inherits the law: run again at once with the same request, it
    // leaves the state as the first run left it.
    let repeats = p.law.as_ref();
    if let Some(law) = repeats {
        writeln!(
                text,
                "
/-- The model's law for `{symbol}` on the state words as a list: the
    step applied again to its own result, with the same request, gives
    that result. It comes from the source alone. -/
theorem hrepeat_{id} (s a : List W) (hs : s.length = {d}) (ha : a.length = {n}) :
    hstate_{id} (hstate_{id} (s ++ a) ++ a) = hstate_{id} (s ++ a) := by
  rcases s with {} <;>
    first | (simp at hs; done) | (simp at hs; omega) | skip
  rcases a with {} <;>
    first | (simp at ha; done) | (simp at ha; omega) | skip
  have law := {law} {} {}
  simp only [hstate_{id}, List.cons_append, List.nil_append]
  exact congrArg (fun r : {} => {after}) law

/-- The linked method repeats. Run twice in a row on the same receiver
    with the same request, the second run starting on the memory the
    first left, it leaves every state word as the first run left it:
    whatever else differs between the two runs. The premises are those
    of `handles_{id}`, for both runs. -/
theorem repeats_{id} :
    HaleTrace.Repeats {width} {receiver} {stack} {allocs_l} hscope_{id} {regs} {givens} htree_{id} :=
  HaleTrace.Answers.repeats handles_{id} hrepeat_{id}",
                exactly(&state),
                exactly(&arrive),
                p.shape.pack(&state),
                tuple(&request),
                p.shape.ty(),
            )
            .unwrap();
    }
    Linked {
        id,
        symbol: symbol.to_owned(),
        terms: format!(
            "{width} {receiver} {stack} {allocs_l} hscope_{id} {regs} {givens} htree_{id}"
        ),
        shape: p.shape.clone(),
        out: p.out,
        cells: d,
        arrive: by(false).chain(by(true)).map(|(k, _)| k).collect(),
        names: p.names.clone(),
        functional: p.functional,
    }
}

/// Read each claim about one invocation on the linked body of the
/// method it is about. The model proves the claim from the method's
/// step, and the linked method is held to that step, so every run of
/// it stands in the claim's relation: between the state words and the
/// inputs it started with, the state words it leaves and the reply it
/// delivers. A claim over a group that a reference specifies says as
/// well that the reply is the reference's value on those words.
///
/// An ordinal is bound only when every invocation it speaks of is of
/// a method held to its step here, the model lists that method's
/// state under the same fields, in the same order, as the words the
/// step is over, and the model has a theorem that ties the invocation
/// to that step. Otherwise it keeps its model theorem and is listed
/// with the ordinals that have that alone.
pub(super) fn claims(
    linked: &[Linked],
    model: &ApplicationModel,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    stable: &std::collections::BTreeSet<FunctionId>,
    text: &mut String,
    bindings: &mut Vec<serde_json::Value>,
) {
    use hale_model::proof::MethodSource;
    use hale_types::proof::{evaluate, Evidence};
    if linked.is_empty() {
        return;
    }
    for t in theorems {
        let n = t.ordinal;
        let Some(row) = table.rows.iter().find(|r| r.ordinal == n) else {
            continue;
        };
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let Ok(evidence) = evaluate(table, model, q) else {
            continue;
        };
        // The model's theorem is a conjunction in the order of its
        // evidence: this is the conjunct at `i`.
        let conjunct = |i: usize| {
            let mut law = format!("c_{n}{}", ".2".repeat(i));
            if i + 1 < evidence.len() {
                law.push_str(".1");
            }
            law
        };
        let mut rows = vec![];
        let mut group = None;
        let mut complete = true;
        for (i, e) in evidence.iter().enumerate() {
            match e {
                Evidence::Invocation {
                    function,
                    method,
                    inputs,
                    post,
                } => {
                    let found = linked.iter().find(|l| l.id == function.index());
                    let replies = |l: &Linked| match l.out {
                        Out::Nothing => 0,
                        Out::Word | Out::Record => 1,
                    };
                    match found {
                        // The claim's invocation has to be tied to the
                        // step the method is held to. The model proves
                        // `functional_retry_N` for that only where the
                        // step repeats: `stable` is its own list of
                        // those methods. A method held to
                        // `Functional.method_N` needs no such theorem.
                        Some(l)
                            if (l.functional || stable.contains(function))
                                && method.fields == l.names
                                && method.arguments.len() == l.arrive.len()
                                && method.reply.len() == replies(l)
                                && *inputs >= l.cells + l.arrive.len() =>
                        {
                            rows.push((l, method, *inputs, post, conjunct(i)))
                        }
                        _ => {
                            complete = false;
                            break;
                        }
                    }
                }
                Evidence::Projection(_) => {}
                Evidence::Refinement {
                    inputs,
                    reference,
                    entries,
                    ..
                } if group.is_none() => {
                    group = Some((*inputs, reference, entries, conjunct(i)));
                }
                _ => {
                    complete = false;
                    break;
                }
            }
        }
        if !complete || rows.is_empty() {
            continue;
        }
        if let Some((arity, _, members, _)) = &group {
            // Every member of the group is a method held to its step,
            // returns a word, and takes exactly the reference's inputs.
            if rows.len() != members.len()
                || members.iter().any(|(f, _, _)| {
                    !rows.iter().any(|(l, _, inputs, _, _)| {
                        l.id == f.index()
                            && l.out == Out::Word
                            && inputs == arity
                            && *inputs == l.cells + l.arrive.len()
                    })
                })
            {
                continue;
            }
            if !text.contains(REFERENCE) {
                text.push_str(REFERENCE);
            }
        }
        for (l, method, inputs, post, law) in rows {
            let id = l.id;
            let symbol = &l.symbol;
            let d = l.cells;
            let k = l.arrive.len();
            let x = |range: std::ops::Range<usize>| range.map(|i| format!("x{i}")).collect::<Vec<_>>();
            let before = x(0..d);
            let request = x(d..d + k);
            let extra = x(d + k..inputs);
            let after = x(inputs..inputs + d);
            let arrive = l.arrive.iter().map(|a| format!("x{}", d + a)).collect::<Vec<_>>();
            let all = before.iter().chain(&arrive).cloned().collect::<Vec<_>>();
            let result = format!("x{}", inputs + d);
            let (reply, model_reply, observation) = match l.out {
                // The observation ignores the reply. The step equation
                // still needs the value used by the invocation theorem.
                Out::Nothing => {
                    let absent = if l.functional && method.reply_fields.is_some() {
                        "()"
                    } else {
                        "none"
                    };
                    ("_".to_owned(), absent.to_owned(), "method-commit")
                }
                Out::Word => (
                    format!(".word {result}"),
                    format!("some {result}"),
                    "method-commit-and-word",
                ),
                Out::Record => (
                    format!(".record [{result}]"),
                    if l.functional {
                        format!("({result}, ())")
                    } else {
                        format!("some {result}")
                    },
                    "method-commit-and-receipt",
                ),
            };
            // The model's theorem is about `Functional.invoke_N`. Where
            // the method is held to `method_N`, `functional_retry_N` is
            // the model's proof that the two are one function. Where it
            // is held to `Functional.method_N`, the invocation is that
            // step by `method_behavior_N`.
            let behavior = if matches!(method.program, MethodSource::Call(_)) {
                format!("method_behavior_{id}.1")
            } else {
                format!("method_behavior_{id}")
            };
            let (step_fn, bridge) = if l.functional {
                (
                    format!("Functional.method_{id}"),
                    format!(
                        "have h := call
      rw [HaleIR.ReturnsStep.at_call {behavior}] at h
      exact Option.some.inj h"
                    ),
                )
            } else {
                (
                    format!("method_{id}"),
                    format!(
                        "have h := functional_retry_{id}.2 {} {}
      rw [call] at h
      exact (Option.some.inj h).symm",
                        tuple(&before),
                        tuple(&request)
                    ),
                )
            };
            let mut obtained = after.clone();
            if l.out != Out::Nothing {
                obtained.push(result.clone());
            }
            obtained.extend(["call".to_owned(), "post".to_owned()]);
            let binders = extra
                .iter()
                .map(|v| format!(" ({v} : W)"))
                .collect::<String>();
            let extras = extra.iter().map(|v| format!(" {v}")).collect::<String>();
            let mut property = replay::condition(post, None);
            let mut close = "exact post".to_owned();
            let mut says = String::new();
            if let Some((_, reference, members, claim)) = &group {
                let index = members.iter().position(|(f, _, _)| f.index() == id).unwrap();
                let code = replay::refinement::word(members[index].1);
                let spec = replay::refinement::word(reference.1);
                let words = before.iter().chain(&request).cloned().collect::<Vec<_>>();
                let rho = format!(
                    "(fun i : Fin {inputs} => {}.getD i.val 0)",
                    lean_list(&words)
                );
                property = format!(
                    "{property} ∧\n      {result} = HaleIR.eval {rho} ({spec} : HaleIR.Expr {inputs} .word)"
                );
                close = format!(
                    "refine ⟨post, ?_⟩
    have agree : HaleIR.eval {rho} ({code} : HaleIR.Expr {inputs} .word) = _ :=
      HaleReference.member {claim} {index} (by decide) (by decide +kernel) (by decide) {rho}
    rw [← agree]
    rw [HaleIR.ReturnsStep.at_call {behavior}] at call
    exact (Option.some.inj (congrArg Prod.snd (Option.some.inj call))).symm"
                );
                says = format!(
                    " The reply is also the value of the group's reference, `{}`, on the state words at entry and the request.",
                    model.entities.functions[reference.0.index()].name
                );
            }
            let label = format!("c_{n}_method_{id}_linked");
            let name = &t.name;
            writeln!(
                text,
                "
/-- The claim `{name}` as a relation on the words of one run of
    `{symbol}`: the state words at entry followed by the inputs, the
    state words after, and the reply. The condition is the claim's own,
    over the same numbered words as the model's theorem `c_{n}`. -/
def hclaim_{n}_{id}{binders} (all after : List W) (r : HaleTrace.Reply W) : Prop :=
  match all, after, r with
  | {}, {}, {reply} =>
      {property}
  | _, _, _ => False

/-- The claim `{name}` on the linked body of `{symbol}`. Every run of
    it leaves the state words and delivers a reply that stand in the
    claim's relation to the state words and the inputs it started
    with.{says} The model proves the relation of the method's step, and
    `handles_{id}` holds the linked method to that step. The premises
    are in `HaleTrace.Upholds`. The statement names no instruction. -/
theorem {label}{binders} :
    HaleTrace.Upholds {} (hclaim_{n}_{id}{extras}) :=
  HaleTrace.Answers.upholds handles_{id} (by
    intro s a hs ha
    replace hs : s.length = {d} := hs
    replace ha : a.length = {k} := ha
    rcases s with {} <;>
      first | (simp at hs; done) | (simp at hs; omega) | skip
    rcases a with {} <;>
      first | (simp at ha; done) | (simp at ha; omega) | skip
    obtain ⟨{}⟩ := {law} {}{extras}
    have step : {step_fn} {} {} = ({}, {model_reply}) := by
      {bridge}
    simp only [hstate_{id}, hreply_{id}, hclaim_{n}_{id}, List.cons_append, List.nil_append, step,
      HaleTrace.Reply.ofOption, HaleTrace.Reply.ofRecord]
    {close})",
                lean_list(&all),
                lean_list(&after),
                l.terms,
                exactly(&before),
                exactly(&arrive),
                obtained.join(", "),
                before.iter().chain(&request).cloned().collect::<Vec<_>>().join(" "),
                l.shape.pack(&before),
                tuple(&request),
                l.shape.pack(&after),
            )
            .unwrap();
            bindings.push(json!({"ordinal":n,"function":id,"symbol":symbol,"theorem":label,
                "observation":observation,"execution":format!("handles_{id}")}));
        }
    }
}
