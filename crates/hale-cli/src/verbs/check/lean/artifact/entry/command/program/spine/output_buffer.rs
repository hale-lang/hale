//! Link physical `[U8; K]` output-buffer writers to bounded structural streams.
//! Discovery reads resolved function meanings and direct `[U8; K]` index
//! assignments without symbol-name heuristics; Lean decodes `artifactBytes`
//! and proves store values, bounds, prefix on failure, frame preservation,
//! and zero-store `-1` refusal on invalid destination spans.
use super::*;
use hale_model::{
    proof::meaning::{Carrier, Meaning, Overflow},
    ApplicationModel, FunctionId, FunctionKind,
};
use hale_syntax::ast::{
    Block, ElseBranch, Expr, FnDecl, IfStmt, LValueSeg, MatchArmBody, MatchStmt, OrDisposition,
    Program as AstProgram, Stmt, TopDecl,
};
use std::{collections::BTreeMap, fmt::Write, path::PathBuf};

const LINKED_OUTPUT: &str =
    include_str!("../../../../../../../../../../../lean/Verification/LinkedOutput.lean");
const WASM_OUTPUT: &str =
    include_str!("../../../../../../../../../../../lean/Verification/WasmOutput.lean");

pub(in super::super) struct WriterCandidate {
    pub(in super::super) function: usize,
    pub(in super::super) symbol: String,
    pub(in super::super) capacity: u64,
    pub(in super::super) xs_slot: usize,
    pub(in super::super) dst_slot: usize,
    pub(in super::super) off_slot: usize,
    pub(in super::super) room_slot: usize,
}

fn library(text: &mut String) {
    if !text.starts_with("import Lean\n") {
        text.insert_str(0, "import Lean\n");
    }
    if !text.contains(LINKED_OUTPUT) {
        text.push_str(LINKED_OUTPUT);
    }
    if !text.contains(WASM_OUTPUT) {
        text.push_str(WASM_OUTPUT);
    }
}

fn expr_mentions(expr: &Expr, target: &str) -> bool {
    match expr {
        Expr::Ident(id) => id.name == target,
        Expr::Path(qn) => qn.segments.len() == 1 && qn.segments[0].name == target,
        Expr::Literal(..) | Expr::KwSelf(_) => false,
        Expr::Binary { left, right, .. }
        | Expr::Range {
            lo: left,
            hi: right,
            ..
        } => expr_mentions(left, target) || expr_mentions(right, target),
        Expr::Unary { operand, .. }
        | Expr::Field {
            receiver: operand, ..
        }
        | Expr::Path2 {
            receiver: operand, ..
        }
        | Expr::Sum(operand, _)
        | Expr::Prod(operand, _)
        | Expr::ArrayRepeat { val: operand, .. } => expr_mentions(operand, target),
        Expr::Call { callee, args, .. } => {
            expr_mentions(callee, target) || args.iter().any(|a| expr_mentions(a, target))
        }
        Expr::Index {
            receiver, index, ..
        } => expr_mentions(receiver, target) || expr_mentions(index, target),
        Expr::Tuple(xs, _) | Expr::Array(xs, _) => xs.iter().any(|x| expr_mentions(x, target)),
        Expr::Struct { inits, .. } => inits.iter().any(|i| expr_mentions(&i.value, target)),
        Expr::Block(b) => block_mentions(b, target),
        Expr::If(i) => if_mentions(i, target),
        Expr::Match(m) => match_mentions(m, target),
        Expr::Approx {
            left,
            right,
            tolerance,
            ..
        } => {
            expr_mentions(left, target)
                || expr_mentions(right, target)
                || expr_mentions(tolerance, target)
        }
        Expr::Or {
            inner, disposition, ..
        } => {
            expr_mentions(inner, target)
                || match disposition {
                    OrDisposition::Substitute(e) | OrDisposition::Fail(e, _) => {
                        expr_mentions(e, target)
                    }
                    _ => false,
                }
        }
    }
}

fn if_mentions(i: &IfStmt, target: &str) -> bool {
    expr_mentions(&i.cond, target)
        || block_mentions(&i.then_block, target)
        || match i.else_block.as_deref() {
            Some(ElseBranch::Else(b)) => block_mentions(b, target),
            Some(ElseBranch::ElseIf(next)) => if_mentions(next, target),
            None => false,
        }
}

fn match_mentions(m: &MatchStmt, target: &str) -> bool {
    expr_mentions(&m.scrutinee, target)
        || m.arms.iter().any(|arm| {
            arm.guard.as_ref().is_some_and(|g| expr_mentions(g, target))
                || match &arm.body {
                    MatchArmBody::Expr(e) => expr_mentions(e, target),
                    MatchArmBody::Block(b) => block_mentions(b, target),
                }
        })
}

fn block_mentions(block: &Block, target: &str) -> bool {
    block.stmts.iter().any(|s| match s {
        Stmt::Let { value, .. } | Stmt::LetTuple { value, .. } | Stmt::Fail { value, .. } => {
            expr_mentions(value, target)
        }
        Stmt::Assign {
            target: lv, value, ..
        } => {
            lv.head.name == target
                || lv.tail.iter().any(|seg| match seg {
                    LValueSeg::Field(_) => false,
                    LValueSeg::Index(e) => expr_mentions(e, target),
                })
                || expr_mentions(value, target)
        }
        Stmt::If(i) => if_mentions(i, target),
        Stmt::Match(m) => match_mentions(m, target),
        Stmt::For { iter, body, .. } => expr_mentions(iter, target) || block_mentions(body, target),
        Stmt::While { cond, body, .. } => {
            expr_mentions(cond, target) || block_mentions(body, target)
        }
        Stmt::Return(Some(e), _) | Stmt::Expr(e) => expr_mentions(e, target),
        Stmt::Block(b) => block_mentions(b, target),
        Stmt::Recovery { args, .. } => args.iter().any(|a| expr_mentions(a, target)),
        Stmt::Violate {
            payload: Some(e), ..
        } => expr_mentions(e, target),
        Stmt::Send { subject, value, .. } => {
            expr_mentions(subject, target) || expr_mentions(value, target)
        }
        Stmt::ShmWrite { max, body, .. } => {
            expr_mentions(max, target) || block_mentions(body, target)
        }
        Stmt::Return(None, _)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Yield(_)
        | Stmt::Terminate(_)
        | Stmt::Violate { payload: None, .. } => false,
    }) || block
        .tail
        .as_deref()
        .is_some_and(|e| expr_mentions(e, target))
}

fn collect_dst_indices<'a>(block: &'a Block, dst_name: &str, out: &mut Vec<Option<&'a Expr>>) {
    for s in &block.stmts {
        match s {
            Stmt::Assign { target, value, .. } => {
                if target.head.name == dst_name {
                    match target.tail.as_slice() {
                        [LValueSeg::Index(idx)] => out.push(Some(idx)),
                        _ => out.push(None),
                    }
                }
                collect_expr_dst_indices(value, dst_name, out);
            }
            Stmt::Let { value, .. } | Stmt::LetTuple { value, .. } | Stmt::Fail { value, .. } => {
                collect_expr_dst_indices(value, dst_name, out);
            }
            Stmt::If(i) => collect_if_dst_indices(i, dst_name, out),
            Stmt::Match(m) => collect_match_dst_indices(m, dst_name, out),
            Stmt::For { iter, body, .. } => {
                collect_expr_dst_indices(iter, dst_name, out);
                collect_dst_indices(body, dst_name, out);
            }
            Stmt::While { cond, body, .. } => {
                collect_expr_dst_indices(cond, dst_name, out);
                collect_dst_indices(body, dst_name, out);
            }
            Stmt::Return(Some(e), _) | Stmt::Expr(e) => {
                collect_expr_dst_indices(e, dst_name, out);
            }
            Stmt::Block(b) => collect_dst_indices(b, dst_name, out),
            Stmt::Recovery { args, .. } => {
                for a in args {
                    collect_expr_dst_indices(a, dst_name, out);
                }
            }
            Stmt::Violate {
                payload: Some(e), ..
            } => collect_expr_dst_indices(e, dst_name, out),
            Stmt::Send { subject, value, .. } => {
                collect_expr_dst_indices(subject, dst_name, out);
                collect_expr_dst_indices(value, dst_name, out);
            }
            Stmt::ShmWrite { max, body, .. } => {
                collect_expr_dst_indices(max, dst_name, out);
                collect_dst_indices(body, dst_name, out);
            }
            Stmt::Return(None, _)
            | Stmt::Break(_)
            | Stmt::Continue(_)
            | Stmt::Yield(_)
            | Stmt::Terminate(_)
            | Stmt::Violate { payload: None, .. } => {}
        }
    }
    if let Some(tail) = block.tail.as_deref() {
        collect_expr_dst_indices(tail, dst_name, out);
    }
}

fn collect_if_dst_indices<'a>(i: &'a IfStmt, dst_name: &str, out: &mut Vec<Option<&'a Expr>>) {
    collect_expr_dst_indices(&i.cond, dst_name, out);
    collect_dst_indices(&i.then_block, dst_name, out);
    match i.else_block.as_deref() {
        Some(ElseBranch::Else(b)) => collect_dst_indices(b, dst_name, out),
        Some(ElseBranch::ElseIf(next)) => collect_if_dst_indices(next, dst_name, out),
        None => {}
    }
}

fn collect_match_dst_indices<'a>(
    m: &'a MatchStmt,
    dst_name: &str,
    out: &mut Vec<Option<&'a Expr>>,
) {
    collect_expr_dst_indices(&m.scrutinee, dst_name, out);
    for arm in &m.arms {
        if let Some(g) = &arm.guard {
            collect_expr_dst_indices(g, dst_name, out);
        }
        match &arm.body {
            MatchArmBody::Expr(e) => collect_expr_dst_indices(e, dst_name, out),
            MatchArmBody::Block(b) => collect_dst_indices(b, dst_name, out),
        }
    }
}

fn collect_expr_dst_indices<'a>(expr: &'a Expr, dst_name: &str, out: &mut Vec<Option<&'a Expr>>) {
    match expr {
        Expr::Block(b) => collect_dst_indices(b, dst_name, out),
        Expr::If(i) => collect_if_dst_indices(i, dst_name, out),
        Expr::Match(m) => collect_match_dst_indices(m, dst_name, out),
        Expr::Binary { left, right, .. }
        | Expr::Range {
            lo: left,
            hi: right,
            ..
        } => {
            collect_expr_dst_indices(left, dst_name, out);
            collect_expr_dst_indices(right, dst_name, out);
        }
        Expr::Unary { operand, .. }
        | Expr::Field {
            receiver: operand, ..
        }
        | Expr::Path2 {
            receiver: operand, ..
        }
        | Expr::Sum(operand, _)
        | Expr::Prod(operand, _)
        | Expr::ArrayRepeat { val: operand, .. } => {
            collect_expr_dst_indices(operand, dst_name, out);
        }
        Expr::Call { callee, args, .. } => {
            collect_expr_dst_indices(callee, dst_name, out);
            for a in args {
                collect_expr_dst_indices(a, dst_name, out);
            }
        }
        Expr::Index {
            receiver, index, ..
        } => {
            collect_expr_dst_indices(receiver, dst_name, out);
            collect_expr_dst_indices(index, dst_name, out);
        }
        Expr::Tuple(xs, _) | Expr::Array(xs, _) => {
            for x in xs {
                collect_expr_dst_indices(x, dst_name, out);
            }
        }
        Expr::Struct { inits, .. } => {
            for i in inits {
                collect_expr_dst_indices(&i.value, dst_name, out);
            }
        }
        Expr::Approx {
            left,
            right,
            tolerance,
            ..
        } => {
            collect_expr_dst_indices(left, dst_name, out);
            collect_expr_dst_indices(right, dst_name, out);
            collect_expr_dst_indices(tolerance, dst_name, out);
        }
        Expr::Or {
            inner, disposition, ..
        } => {
            collect_expr_dst_indices(inner, dst_name, out);
            if let OrDisposition::Substitute(e) | OrDisposition::Fail(e, _) = disposition {
                collect_expr_dst_indices(e, dst_name, out);
            }
        }
        Expr::Literal(..) | Expr::Ident(_) | Expr::Path(_) | Expr::KwSelf(_) => {}
    }
}

fn find_writer_decl<'a>(
    programs: &'a BTreeMap<PathBuf, AstProgram>,
    entity_name: &str,
    param_names: &[&str; 4],
) -> Option<&'a FnDecl> {
    let short = entity_name.rsplit("::").next().unwrap_or(entity_name);
    let mut found = None;
    for prog in programs.values() {
        for item in &prog.items {
            let TopDecl::Fn(decl) = item else {
                continue;
            };
            if !decl.export
                && decl.ffi.is_none()
                && decl.fallible.is_none()
                && (decl.name.name == entity_name || decl.name.name == short)
                && decl.params.len() == 4
                && (0..4).all(|k| decl.params[k].name.name == param_names[k])
            {
                if found.is_some() {
                    return None;
                }
                found = Some(decl);
            }
        }
    }
    found
}

fn identify_scalar_slots(
    decl: &FnDecl,
    dst_name: &str,
    int_a: (usize, &str),
    int_b: (usize, &str),
) -> Option<(usize, usize)> {
    let mut indices = Vec::new();
    collect_dst_indices(&decl.body, dst_name, &mut indices);
    if indices.is_empty() {
        return None;
    }
    let mut winner = None;
    for idx in indices {
        let idx = idx?;
        let has_a = expr_mentions(idx, int_a.1);
        let has_b = expr_mentions(idx, int_b.1);
        let pair = match (has_a, has_b) {
            (true, false) => (int_a.0, int_b.0),
            (false, true) => (int_b.0, int_a.0),
            _ => return None,
        };
        if let Some(prev) = winner {
            if prev != pair {
                return None;
            }
        } else {
            winner = Some(pair);
        }
    }
    winner
}

pub(in super::super) fn discover_writers_with(
    programs: &BTreeMap<PathBuf, AstProgram>,
    model: &ApplicationModel,
    out_record: &str,
    mut present: impl FnMut(&str) -> bool,
) -> Vec<WriterCandidate> {
    let u8_ty = Meaning::Integer(Carrier {
        bits: 8,
        signed: false,
        overflow: Overflow::Violate,
    });
    let mut found = Vec::new();
    for (wf, entity) in model.entities.functions.iter().enumerate() {
        if entity.kind != FunctionKind::Free {
            continue;
        }
        if model
            .analyses
            .proof_bodies
            .functions
            .get(&entity.name)
            .is_some_and(|b| b.export)
        {
            continue;
        }
        let Some(sig) = model
            .analyses
            .proof_bodies
            .meanings
            .functions
            .get(&FunctionId(wf as u32))
        else {
            continue;
        };
        if sig.error.is_some()
            || sig.result.ty != Meaning::Integer(Carrier::INT)
            || sig.params.len() != 4
        {
            continue;
        }
        let mut xs_slot = None;
        let mut dst_slot = None;
        let mut ints = Vec::with_capacity(2);
        let mut valid_params = true;
        for (slot, param) in sig.params.iter().enumerate() {
            match &param.ty {
                Meaning::Record(r) if r == out_record && xs_slot.is_none() => {
                    xs_slot = Some(slot);
                }
                Meaning::Array(elem, Some(cap))
                    if **elem == u8_ty && (1..(1u64 << 31)).contains(cap) && dst_slot.is_none() =>
                {
                    dst_slot = Some((slot, *cap));
                }
                Meaning::Integer(c) if *c == Carrier::INT && ints.len() < 2 => {
                    ints.push(slot);
                }
                _ => {
                    valid_params = false;
                    break;
                }
            }
        }
        let (Some(xs_slot), Some((dst_slot, capacity)), [int_a, int_b]) =
            (xs_slot, dst_slot, ints.as_slice())
        else {
            continue;
        };
        if !valid_params {
            continue;
        }
        let mut has_self_call = false;
        let mut calls_other = false;
        for edge in &model.relations.calls {
            if edge.from.index() == wf {
                if edge.to.index() == wf {
                    has_self_call = true;
                } else {
                    calls_other = true;
                    break;
                }
            }
        }
        if !has_self_call || calls_other {
            continue;
        }
        let param_names = [
            sig.params[0].name.as_str(),
            sig.params[1].name.as_str(),
            sig.params[2].name.as_str(),
            sig.params[3].name.as_str(),
        ];
        let Some(decl) = find_writer_decl(programs, &entity.name, &param_names) else {
            continue;
        };
        let Some((off_slot, room_slot)) = identify_scalar_slots(
            decl,
            &sig.params[dst_slot].name,
            (*int_a, &sig.params[*int_a].name),
            (*int_b, &sig.params[*int_b].name),
        ) else {
            continue;
        };
        if !present(&entity.name) {
            continue;
        }
        found.push(WriterCandidate {
            function: wf,
            symbol: entity.name.clone(),
            capacity,
            xs_slot,
            dst_slot,
            off_slot,
            room_slot,
        });
    }
    found
}

fn discover_writers(
    programs: &BTreeMap<PathBuf, AstProgram>,
    model: &ApplicationModel,
    bytes: &[u8],
    out_record: &str,
) -> Vec<WriterCandidate> {
    discover_writers_with(programs, model, out_record, |name| {
        super::candidate(bytes, name)
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit(
    programs: &BTreeMap<PathBuf, AstProgram>,
    model: &ApplicationModel,
    out: &mut String,
    bytes: &[u8],
    proof: &Proof<'_>,
    n: u32,
    position: usize,
    ready: &str,
    premises: &[usize],
    bind: &str,
    vars: &[String],
    assumptions: &str,
    hypotheses: &str,
    run: &str,
) -> Vec<serde_json::Value> {
    let Some(bound) = &proof.capacity else {
        return Vec::new();
    };
    let Some(cell) = bound.byte_output(proof.program) else {
        return Vec::new();
    };
    let out_family = bound.result;
    let byte_tag = cell.tag;
    let tail_slot = cell.tail;
    let variants = &proof.program.families[out_family].variants;
    if tail_slot > 1 || byte_tag >= variants.len() || variants[byte_tag].1.len() != 2 {
        return Vec::new();
    }
    let out_record = &proof.program.families[out_family].record;
    let writers = discover_writers(programs, model, bytes, out_record);
    if writers.is_empty() {
        return Vec::new();
    }

    library(out);

    let (id, i, _) = &proof.entries[position];
    let f = id.index();
    let label = format!("c_{n}_f{f}");
    let map_ns = format!("LinkedMap{n}_{f}");
    let reference = proof.spec.1;
    let member = ".2".repeat(position);
    let args = vars.join(" ");
    let tuple = vars.join(", ");
    let room_var = &vars[bound.budget];

    writeln!(
        out,
        "
open HaleIR.Equations{n} in
theorem {label}_stream_image :
    HaleTrace.Output.StreamImage stream
      (fun y => HaleWasm.Output.toOutputImage ({map_ns}.Output.image y))
      {byte_tag} {tail_slot} := by
  refine ⟨by decide, by decide, fun y => ?_⟩
  cases y with"
    )
    .unwrap();
    for (tag, (_, fields)) in variants.iter().enumerate() {
        if tag == byte_tag {
            let pat = if tail_slot == 1 { "w rest" } else { "rest w" };
            writeln!(
                out,
                "  | c{tag} {pat} => exact Or.inr ⟨w, rest, rfl, rfl, by simp [stream, span] <;> omega, rfl⟩"
            )
            .unwrap();
        } else {
            let pat = (0..fields.len())
                .map(|j| format!(" a{j}"))
                .collect::<String>();
            writeln!(
                out,
                "  | c{tag}{pat} =>\n    exact Or.inl ⟨rfl, rfl, {tag},\n      match HaleWasm.Output.toOutputImage ({map_ns}.Output.image (.c{tag}{pat})) with | .node _ fs => fs | _ => [],\n      by decide, by decide, rfl⟩"
            )
            .unwrap();
        }
    }

    let writer_requires = if premises.is_empty() {
        json!([
            "validated_wasm32_module",
            "declared_bytes_inside_initial_wasm_memory",
            "live_disjoint_input_image_and_destination_buffer",
            "noninterfering_arena_subregion_operations"
        ])
    } else {
        json!([
            "conditional_word_fit",
            "validated_wasm32_module",
            "declared_bytes_inside_initial_wasm_memory",
            "live_disjoint_input_image_and_destination_buffer",
            "noninterfering_arena_subregion_operations"
        ])
    };

    let mut rows = Vec::with_capacity(writers.len());
    for w in writers {
        let wf = w.function;
        let sym = lean_list(w.symbol.as_bytes());
        let cap = w.capacity;
        let (xs, dst, off, room) = (w.xs_slot, w.dst_slot, w.off_slot, w.room_slot);
        let writer_def = format!("{label}_writer_{wf}");
        let entry_def = format!("{writer_def}_entry");
        let write_root = format!("{label}_write_{wf}");
        writeln!(
            out,
            "
open HaleTrace.Output in
set_option linter.unusedSimpArgs false in
theorem {writer_def}_plans :
    ∃ pt pb,
      HaleWasm.Output.readPlans artifactBytes {sym} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot} =
        some (pt, pb) ∧
      HaleTrace.Output.ValidPlans {cap} pt pb := by
  have hdec := checkedVal
    (HaleWasm.Output.readPlans artifactBytes {sym} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot})
  generalize hb : artifactBytes = b at hdec ⊢
  rw [hdec]
  first
  | refine ⟨_, _, rfl, ?_⟩
  | fail \"the linked Wasm output writer was not accepted\"
  clear hb hdec b
  intro offW roomW
  have hoff := offW.isLt
  have hroom := roomW.isLt
  dsimp only [HaleTrace.Output.WriterPlan.eval, HaleTrace.Output.ScalarTest.holds,
    HaleTrace.Rel.test, HaleTrace.Output.ScalarExpr.eval]
  simp only [HaleTrace.Output.GuardLemmas.mask8_eq,
    HaleTrace.Output.GuardLemmas.beq64_nat,
    HaleTrace.Output.GuardLemmas.slt_toInt,
    HaleTrace.Output.GuardLemmas.sle_toInt,
    HaleTrace.Output.GuardLemmas.toInt_zero64,
    HaleTrace.Output.GuardLemmas.toInt_neg1_64,
    HaleTrace.Output.GuardLemmas.bor_toInt_neg,
    HaleTrace.Output.GuardLemmas.bor_toInt_le_neg1,
    HaleTrace.Output.GuardLemmas.bor_toInt_gt_neg1,
    HaleTrace.Output.GuardLemmas.bor_toInt_nonneg,
    HaleTrace.Output.GuardLemmas.xor_msb_toInt,
    HaleTrace.Output.GuardLemmas.xor_msb_toInt_comm]
  simp (config := {{ground := true}}) only [HaleTrace.Output.GuardLemmas.toInt_eq64,
    HaleTrace.Output.GuardLemmas.toNat_sub64,
    HaleTrace.Output.GuardLemmas.toNat_add64,
    HaleTrace.Output.GuardLemmas.toNat_ofNat64]
  simp only [decide_eq_true_eq]
  repeat' (first | split | split at *)
  all_goals
    first
    | decide
    | (constructor <;> decide)
    | omega
    | fail \"the linked Wasm output writer guards do not enforce capacity bounds\"

theorem {writer_def}_isSome :
    (HaleWasm.Output.readPlans artifactBytes {sym} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).isSome = true := by
  obtain ⟨pt, pb, h, _⟩ := {writer_def}_plans
  simp [h]

def {entry_def} : HaleWasm.Output.OutputEntry :=
  (HaleWasm.Output.readEntry artifactBytes {sym} {xs} {dst} {off} {room}).get
    (HaleWasm.Output.readEntry_isSome_of_readPlans (Option.some_get {writer_def}_isSome).symm)

theorem {writer_def}_entry_eq :
    HaleWasm.Output.readEntry artifactBytes {sym} {xs} {dst} {off} {room} = some {entry_def} :=
  (Option.some_get
    (HaleWasm.Output.readEntry_isSome_of_readPlans (Option.some_get {writer_def}_isSome).symm)).symm

theorem {writer_def}_tree_eq :
    let pair :=
      (HaleWasm.Output.readPlans artifactBytes {sym} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).get
        {writer_def}_isSome
    HaleTrace.Output.readWriterTree
      (HaleWasm.Output.writerCfg {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot})
      {entry_def}.tree = some (pair.1, pair.2) :=
  HaleWasm.Output.readWriterTree_of_readPlans {writer_def}_isSome

theorem {writer_def}_valid :
    let pair :=
      (HaleWasm.Output.readPlans artifactBytes {sym} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).get
        {writer_def}_isSome
    HaleTrace.Output.ValidPlans {cap} pair.1 pair.2 :=
  HaleWasm.Output.validPlans_of_readPlans {writer_def}_plans {writer_def}_isSome

def {writer_def} :
    HaleTrace.Output.LinkedWriter 32 4 {cap}
      HaleIR.Equations{n}.stream
      (fun y => HaleWasm.Output.toOutputImage ({map_ns}.Output.image y)) :=
  HaleWasm.Output.wasmLinkedWriter
    artifactBytes {sym} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}
    {entry_def}
    ((HaleWasm.Output.readPlans artifactBytes {sym} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).get
      {writer_def}_isSome).1
    ((HaleWasm.Output.readPlans artifactBytes {sym} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).get
      {writer_def}_isSome).2
    HaleIR.Equations{n}.stream {map_ns}.Output.image
    {writer_def}_entry_eq
    {label}_stream_image
    {writer_def}_tree_eq
    {writer_def}_valid

open HaleIR.Equations{n} HaleIR.Structural.Output in
theorem {write_root}{bind} :
    {run} ∧
    ({assumptions}∀ (ctx : {writer_def}.Ctx) (Keep : BitVec 64 → Prop)
      (m : HaleMemory.Bytes) (imgSpan : HaleMemory.Span)
      (fuel outPtr dst : Nat) (off : BitVec 64),
      {writer_def}.Ready ctx outPtr dst off {room_var} →
      imgSpan.stop ≤ {writer_def}.limit →
      dst + {cap} ≤ {writer_def}.limit →
      imgSpan.disjoint ⟨dst, {cap}⟩ →
      HaleTrace.Output.StoredImage 4 m imgSpan fuel
        (HaleWasm.Output.toOutputImage ({map_ns}.Output.image (f{reference} {args}))) outPtr →
      (∀ a, HaleTrace.Output.UnionSpan imgSpan ⟨dst, {cap}⟩ a → Keep a) →
      HaleTrace.Output.Published stream
        (fun y => HaleWasm.Output.toOutputImage ({map_ns}.Output.image y))
        {writer_def} ctx Keep m imgSpan fuel outPtr dst off {room_var} (f{reference} {args})) := by
  refine ⟨({label}_bytes {args}).1, ?_⟩
  intro{hypotheses} ctx Keep m imgSpan fuel outPtr dst off hctx himg hdst hdisj hstored hkeep
  have ready := {ready}{member}.1 {args}{hypotheses}
  have same : f{i} {args} = f{reference} {args} := returns_{i} ({tuple}) trivial
  exact {writer_def}.publish (by decide) ready (run_{i} {args}) same
    ctx Keep m imgSpan fuel outPtr dst hctx himg hdst hdisj hstored hkeep"
        )
        .unwrap();

        rows.push(json!({
            "function": wf,
            "symbol": w.symbol,
            "theorem": write_root,
            "writer": writer_def,
            "entry": entry_def,
            "capacity": cap,
            "byte_tag": byte_tag,
            "tail_slot": tail_slot,
            "slots": {
                "input": xs,
                "buffer": dst,
                "offset": off,
                "room": room
            },
            "bits": 32,
            "scope": "linked_stores",
            "evidence": "instruction-semantics",
            "requires": writer_requires
        }));
    }
    rows
}
