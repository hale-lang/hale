//! Channels codegen: fallible(E) value-error protocol + structural-
//! channel routing (resolve_failure_route walks the parent chain for
//! the matching on_failure handler). Closure-assertion lowering
//! shipped in Round 4e at locus/closure.rs.
//!
//! Lifted as inherent `impl<'ctx, 'p> Cx<'ctx, 'p>` blocks — call
//! sites need no `use` import. Round 6 of the codegen model-org
//! refactor.

use hale_syntax::ast::{
    Expr, FnDecl, Ident, LocusDecl, LocusMember, NodeId, OrDisposition, Stmt,
    TopDecl, TypeExpr,
};
use hale_syntax::Span;
use inkwell::types::BasicType;
use inkwell::values::{
    BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue, PointerValue,
};
use inkwell::AddressSpace;

use crate::locus::dissolve::LocusDissolve;
use crate::codegen::{
    bce_receiver_key, view_coerces_to, BlockEnd, CodegenError, CodegenTy,
    Cx, FallibleCallResult, FallibleCtx, FnSig, LocusInfo, Scope, SelfCx,
};

impl<'ctx, 'p> Cx<'ctx, 'p> {
    /// The `on_failure` fn a failing child of locus type `child`
    /// reaches in `parent`: the routing row (the first handler
    /// `parent`'s declaration declares for that type, asked for by the
    /// declaration's identity) and the handler fn the parent's table
    /// holds for the row's site.
    pub(crate) fn failure_handler_for(
        &self,
        parent: &str,
        child: &str,
    ) -> Option<FunctionValue<'ctx>> {
        let info = self.user_loci.get(parent)?;
        // Total: no routing row means `parent` declares no handler for
        // `child`, and the failure takes the unhandled route.
        let row = self.handlers.route_instance(info.decl, parent, child)?;
        info.failure_handlers.get(&row.id?).map(|(_, f)| *f)
    }

    /// The concrete locus `name` as the routing rows key it: its
    /// declaration's site, and a monomorph's specialization
    /// (`HandlerRouting::instance_key`).
    pub(crate) fn routing_key(
        &self,
        name: &str,
    ) -> hale_types::handler_routing::InstanceKey {
        let decl = self
            .user_loci
            .get(name)
            .map_or(hale_syntax::ast::NodeId::NONE, |info| info.decl);
        self.handlers.instance_key(decl, name)
    }

    /// Resolve the (parent_self, on_failure_fn) pair for a child
    /// of `child_locus_name` whose closure may fail at dissolve.
    /// Which parent INSTANCE is the lowering context's (a runtime
    /// pointer, which no snapshot row holds): the supervising parent
    /// of a literal written as another literal's field, matched to
    /// the child by the child's declaration (`routing_key`), else
    /// `current_self` (set while we're in the parent's lifecycle
    /// body), else `params_init_self`. Which handler is the routing
    /// row's (`failure_handler_for`). Otherwise returns (null, null)
    /// — the closure-fail path will fall back to the v0 dprintf+exit
    /// report.
    pub(crate) fn resolve_failure_route(
        &self,
        child_locus_name: &str,
    ) -> (PointerValue<'ctx>, PointerValue<'ctx>) {
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        let null_ptr = ptr_t.const_null();
        // F.31 Phase 3b (2026-05-23): fall back to
        // `params_init_self` when `current_self` is None. This
        // covers placement-pinned children instantiated as
        // main-locus params defaults — they get instantiated
        // INSIDE `lower_locus_instantiation` (during the parent's
        // params-init loop), before any lifecycle method body
        // has been entered, so `current_self` isn't set. The
        // params-init loop sets `params_init_self` to the parent
        // being instantiated for exactly this lookup.
        // GH #1035: a literal written as a field of another literal
        // is supervised by the locus that literal builds, whatever
        // context the override is lowered in.
        let supervisor = self
            .supervising_parent
            .as_ref()
            .filter(|(child, _)| *child == self.routing_key(child_locus_name))
            .map(|(_, cs)| cs);
        let cs = match supervisor.or(self.current_self.as_ref()) {
            Some(cs) => cs,
            None => match self.params_init_self.as_ref() {
                Some(cs) => cs,
                None => return (null_ptr, null_ptr),
            },
        };
        let Some(handler_fn) =
            self.failure_handler_for(&cs.locus_name, child_locus_name)
        else {
            return (null_ptr, null_ptr);
        };
        (
            cs.self_ptr,
            handler_fn.as_global_value().as_pointer_value(),
        )
    }

    /// Call a parent's `on_failure(parent, child, violation)` — unless
    /// the parent's params are still being set, in which case the
    /// runtime holds the failure and delivers it when they settle
    /// (`lotus_failure_hold`; spec/semantics.md § "on_failure(c,
    /// err)"). `hold` is false for a failure that cannot wait: a
    /// dissolve-epoch one (the child's region goes right after).
    ///
    /// Decision L0-1 (F.40 phase 3, L5 4 of 4): the handler runs on the
    /// owner's domain. In a program with a thread besides main, the
    /// runtime is asked next (`lotus_failure_post`): off the owner's
    /// domain it posts the delivery there and returns once the handler
    /// has, and the call here is skipped; on it, the call is in place. A
    /// program with no other thread (wasm32 among them) has one domain
    /// and keeps the in-place call alone.
    pub(crate) fn emit_on_failure_call(
        &mut self,
        handler: PointerValue<'ctx>,
        parent_self: PointerValue<'ctx>,
        child_self: PointerValue<'ctx>,
        viol_ptr: PointerValue<'ctx>,
        hold: bool,
        name: &str,
    ) -> Result<(), CodegenError> {
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        // GH #1592: a failure delivered, for a scrape's
        // `hale_failures_total` and an OTLP backend's record: the failing
        // locus and its closure, from the violation
        if self.observes_metrics() || self.observes_events() {
            let viol_ty = self
                .user_types
                .get("ClosureViolation")
                .expect("ClosureViolation declared at startup")
                .struct_ty;
            let field = |i: u32| -> Result<PointerValue<'ctx>, CodegenError> {
                let p = self
                    .builder
                    .build_struct_gep(viol_ty, viol_ptr, i, &format!("{name}.note.f{i}"))
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(self
                    .builder
                    .build_load(ptr_t, p, &format!("{name}.note.v{i}"))
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_pointer_value())
            };
            let locus = field(0)?;
            let closure = field(1)?;
            self.emit_observe_note(1, child_self, locus, closure)?;
        }
        let void_t = self.context.void_type();
        let handler_callee_ty = void_t.fn_type(
            &[ptr_t.into(), ptr_t.into(), ptr_t.into()],
            false,
        );
        let size = self
            .user_types
            .get("ClosureViolation")
            .expect("ClosureViolation declared at startup")
            .struct_ty
            .size_of()
            .expect("violation struct has known size");
        let func = self
            .builder
            .get_insert_block()
            .and_then(|bb| bb.get_parent())
            .expect("inside a function");
        let join_bb = if hold {
            let hold_fn = self
                .module
                .get_function("lotus_failure_hold")
                .expect("lotus_failure_hold declared");
            let held = self
                .builder
                .build_call(
                    hold_fn,
                    &[
                        parent_self.into(),
                        handler.into(),
                        child_self.into(),
                        viol_ptr.into(),
                        size.into(),
                    ],
                    &format!("{name}.hold"),
                )
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                .try_as_basic_value()
                .left()
                .expect("lotus_failure_hold returns i64")
                .into_int_value();
            let is_held = self
                .builder
                .build_int_compare(
                    inkwell::IntPredicate::NE,
                    held,
                    self.context.i64_type().const_zero(),
                    &format!("{name}.held"),
                )
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            let call_bb = self
                .context
                .append_basic_block(func, &format!("{name}.now"));
            let join_bb = self
                .context
                .append_basic_block(func, &format!("{name}.join"));
            self.builder
                .build_conditional_branch(is_held, join_bb, call_bb)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            self.builder.position_at_end(call_bb);
            Some(join_bb)
        } else {
            None
        };
        let join_bb = if self.program_has_offthread {
            let ptr_t = self.context.ptr_type(AddressSpace::default());
            let i64_t = self.context.i64_type();
            let post_fn = self.module.get_function("lotus_failure_post").unwrap_or_else(|| {
                self.module.add_function(
                    "lotus_failure_post",
                    i64_t.fn_type(&[ptr_t.into(), ptr_t.into(), ptr_t.into(), ptr_t.into(), i64_t.into()], false),
                    None,
                )
            });
            let posted = self
                .builder
                .build_call(
                    post_fn,
                    &[parent_self.into(), handler.into(), child_self.into(), viol_ptr.into(), size.into()],
                    &format!("{name}.post"),
                )
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                .try_as_basic_value()
                .left()
                .expect("lotus_failure_post returns i64")
                .into_int_value();
            let is_posted = self
                .builder
                .build_int_compare(inkwell::IntPredicate::NE, posted, i64_t.const_zero(), &format!("{name}.posted"))
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            let call_bb = self.context.append_basic_block(func, &format!("{name}.here"));
            let join_bb = join_bb.unwrap_or_else(|| self.context.append_basic_block(func, &format!("{name}.join")));
            self.builder
                .build_conditional_branch(is_posted, join_bb, call_bb)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            self.builder.position_at_end(call_bb);
            Some(join_bb)
        } else {
            join_bb
        };
        // The trace: a delivery in place is entered here, on the raising
        // thread, and completes when the handler returns. A held one is
        // reported by the runtime (entered at the hold, completed at the
        // owner's settle), and so is a posted one (both on the owner's
        // domain). The spine is whichever one raised it, which this site
        // cannot name.
        self.lc_in_spine("-", |cx| cx.lc_event("FailureDelivery", "Entered", Some(child_self), None))?;
        self.builder
            .build_indirect_call(
                handler_callee_ty,
                handler,
                &[parent_self.into(), child_self.into(), viol_ptr.into()],
                name,
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.lc_in_spine("-", |cx| cx.lc_event("FailureDelivery", "Completed", Some(child_self), None))?;
        if let Some(join_bb) = join_bb {
            self.builder
                .build_unconditional_branch(join_bb)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            self.builder.position_at_end(join_bb);
        }
        Ok(())
    }

    /// Open-question #24 MVP (2026-05-25): lower a fallible
    /// locus member fn's body. Parallel to `lower_user_fn_body`'s
    /// fallible path but slimmed for the value-only scope-cut:
    /// no `__caller_arena` plumbing, no per-call subregion, no
    /// deep-copy in the exit epilogue. The runtime ABI is:
    ///
    /// ```text
    /// <Locus>.<method>(self_ptr,
    ///                  <user_params...>,
    ///                  [out_val: T* if T != Unit],
    ///                  out_err: E*) -> i1
    /// ```
    ///
    /// `Stmt::Return e;` stores `e` into a local `ret_alloca`,
    /// keeps the path indicator at 0, and br's to the unified
    /// exit. `Stmt::Fail e;` stores `e` into `err_alloca`, flips
    /// the path indicator to 1, and br's to exit. The exit
    /// epilogue branches on the path indicator and stores the
    /// matching local into the caller-provided sret slot.
    /// Value-only payload types (Int / Bool / Decimal / no-
    /// payload Enum / flat struct) survive the sret store
    /// without a deep-copy step. Heap-bearing payloads were
    /// rejected at declare-time by `is_value_only_codegen_ty`.
    pub(crate) fn lower_fallible_locus_method_body(
        &mut self,
        l: &LocusDecl,
        info: &LocusInfo<'ctx>,
        fd: &FnDecl,
    ) -> Result<(), CodegenError> {
        let func = *info
            .user_methods
            .get(&fd.name.name)
            .expect("fallible locus fn declared in pass A2");
        self.lower_fallible_locus_method_body_into(l, info, fd, func)
    }

    /// `lower_fallible_locus_method_body` into `func`: the method itself,
    /// or its fused clone (GH #1530, `fused_dest`).
    pub(crate) fn lower_fallible_locus_method_body_into(
        &mut self,
        l: &LocusDecl,
        info: &LocusInfo<'ctx>,
        fd: &FnDecl,
        func: FunctionValue<'ctx>,
    ) -> Result<(), CodegenError> {
        let name = format!("{}.{}", l.name.name, fd.name.name);
        let stdlib = crate::codegen::stdlib_named(&l.name.name);
        self.with_vec_fn(fd, name, stdlib, |cx| cx.lower_fallible_locus_method_body_at(l, info, fd, func))
    }

    fn lower_fallible_locus_method_body_at(
        &mut self,
        l: &LocusDecl,
        info: &LocusInfo<'ctx>,
        fd: &FnDecl,
        func: FunctionValue<'ctx>,
    ) -> Result<(), CodegenError> {
        let entry = self.context.append_basic_block(func, "entry");
        self.builder.position_at_end(entry);
        self.di_begin_function();
        let self_ptr = func
            .get_nth_param(0)
            .expect("self_ptr param")
            .into_pointer_value();
        self.current_fn = Some(func);
        // A2 (G2): normalize `-> ()` to None — same shape the
        // declare path uses for fallible signatures.
        let ret_te_normalized: Option<&TypeExpr> = match &fd.ret {
            Some(TypeExpr::Tuple(parts, _)) if parts.is_empty() => None,
            other => other.as_ref(),
        };
        let ret_ty: Option<CodegenTy> = match ret_te_normalized {
            None => None,
            Some(t) => Some(self.type_expr_to_codegen_ty(t)?),
        };
        let payload_ty: CodegenTy = self.type_expr_to_codegen_ty(
            fd.fallible.as_ref().expect("called only when fallible"),
        )?;
        self.current_user_fn_ret = Some(ret_ty.clone());
        self.current_self = Some(SelfCx {
            locus_name: l.name.name.clone(),
            struct_ty: info.struct_ty,
            self_ptr,
            fields: info.fields.clone(),
        });
        self.loops.clear();
        self.push_dissolve_frame();
        // Open-question #24 v0.2: open a per-call scratch
        // subregion + snapshot caller_arena via TLS. The body
        // allocates transients into the scratch; the epilogue
        // deep-copies the ok/fail payload out into caller_arena
        // before destroying the scratch. Same shape as non-
        // fallible heap-returning locus methods.
        self.open_method_scratch()?;

        // ret_alloca + err_alloca + path_alloca. `alloca_for`
        // picks the right LLVM type for each.
        let ret_alloca = match &ret_ty {
            None => None,
            Some(rt) => Some(self.alloca_for(rt, "fn.ret.slot")?),
        };
        let err_alloca = self.alloca_for(&payload_ty, "fn.err.slot")?;
        let bool_t = self.context.bool_type();
        let path_alloca = self
            .builder
            .build_alloca(bool_t, "fn.fail.path")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(path_alloca, bool_t.const_int(0, false))
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // Find the sret slot params on the LLVM function. Slot
        // 0 is self_ptr; slots 1..=n are the user params; the
        // tail two (or one, for Unit success) are out_val /
        // out_err. Mirrors `declare_locus_methods`'s fallible
        // signature build above.
        let n_user_params = fd.params.len() as u32;
        let out_val_param = if ret_ty.is_some() {
            Some(
                func.get_nth_param(n_user_params + 1)
                    .expect("out_val sret param")
                    .into_pointer_value(),
            )
        } else {
            None
        };
        let out_err_slot_idx = if ret_ty.is_some() {
            n_user_params + 2
        } else {
            n_user_params + 1
        };
        let out_err_param = func
            .get_nth_param(out_err_slot_idx)
            .expect("out_err sret param")
            .into_pointer_value();

        let exit_bb = self.context.append_basic_block(func, "fn.exit");
        self.current_user_fn_exit_bb = Some(exit_bb);
        self.current_user_fn_ret_alloca = ret_alloca;
        self.current_user_fn_fallible = Some(FallibleCtx {
            err_alloca,
            path_alloca,
            out_val_param,
            out_err_param,
            payload_ty: payload_ty.clone(),
        });

        // Bind user params under their source-level names, marked as a
        // member's own (`Cx::bind_member_params`), as an infallible
        // member's are: a write through a record parameter lands in the
        // caller's arena, not this call's scratch (GH #1832).
        let mut scope = Scope::default();
        self.bind_member_params(&fd.params, func, &mut scope)?;
        self.note_param_len_caches(&fd.params, &fd.body, &scope)?;

        // A body's tail is its return (spec/semantics.md, the definite-
        // return rule takes it as one): lowered as one, as an infallible
        // method's and a free fallible fn's are (GH #1968).
        let end = self.in_body(fd.id, |cx| {
            Ok(match fd.body.tail.as_deref() {
                Some(tail) if ret_ty.is_some() => {
                    let mut stmts_end = BlockEnd::Open;
                    for (i, stmt) in fd.body.stmts.iter().enumerate() {
                        if cx.lower_stmt(stmt, &mut scope)? == BlockEnd::Terminated {
                            stmts_end = BlockEnd::Terminated;
                            break;
                        }
                        cx.note_string_len_cache(&fd.body, i, &scope)?;
                    }
                    match stmts_end {
                        BlockEnd::Open => cx.lower_return(Some(tail), &scope)?,
                        BlockEnd::Terminated => BlockEnd::Terminated,
                    }
                }
                _ => cx.lower_block(&fd.body, &mut scope)?,
            })
        })?;
        if end == BlockEnd::Open {
            // Fall-through. For Unit success (`() fallible(E)`)
            // this is the natural shape: the body fires `fail`
            // on the error paths and otherwise runs to the
            // closing brace. path_alloca defaults to 0, so we
            // just br to exit and the ok arm of the epilogue
            // (which is a no-op store for Unit) takes us out.
            // For typed-return methods the user owes us an
            // explicit `return`.
            if ret_ty.is_some() {
                return Err(CodegenError::Refused(
                    format!(
                        "method `{}.{}` can reach the end of its body without a `return` or a `fail`: \
                         end every path in one",
                        l.name.name, fd.name.name
                    ),
                    fd.name.span,
                ));
            }
            self.builder
                .build_unconditional_branch(exit_bb)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }

        // Emit the epilogue at exit_bb. Both `return` and
        // `fail` paths br to exit_bb (Stmt::Return / Stmt::Fail
        // detect `current_user_fn_exit_bb.is_some()` and route
        // through it). The epilogue branches on path_alloca.
        self.emit_fallible_locus_method_exit_epilogue(
            ret_ty.as_ref(),
            &payload_ty,
            path_alloca,
            ret_alloca,
            err_alloca,
            out_val_param,
            out_err_param,
        )?;

        self.current_user_fn_exit_bb = None;
        self.current_user_fn_ret_alloca = None;
        self.current_user_fn_fallible = None;
        self.current_fn = None;
        self.current_user_fn_ret = None;
        self.current_self = None;
        Ok(())
    }

    pub(crate) fn emit_fallible_locus_method_exit_epilogue(
        &mut self,
        ret_ty: Option<&CodegenTy>,
        payload_ty: &CodegenTy,
        path_alloca: PointerValue<'ctx>,
        ret_alloca: Option<PointerValue<'ctx>>,
        err_alloca: PointerValue<'ctx>,
        out_val_param: Option<PointerValue<'ctx>>,
        out_err_param: PointerValue<'ctx>,
    ) -> Result<(), CodegenError> {
        let bool_t = self.context.bool_type();
        let func = self
            .current_fn
            .expect("current_fn set during fallible method body");
        let exit_bb = self
            .current_user_fn_exit_bb
            .expect("exit_bb set during fallible method body");
        self.builder.position_at_end(exit_bb);
        // Synthesized epilogue (dissolve cascades, deep-copies)
        // must carry a !dbg when the fn has a subprogram — the
        // per-statement location may have been cleared by the
        // body's last statement (DI verifier fix, 2026-07-03).
        self.di_ensure_synthetic_loc(func);

        let ok_bb =
            self.context.append_basic_block(func, "fn.exit.ok");
        let fail_bb =
            self.context.append_basic_block(func, "fn.exit.fail");
        let cleanup_bb =
            self.context.append_basic_block(func, "fn.exit.cleanup");

        let path_v = self
            .builder
            .build_load(bool_t, path_alloca, "fn.fail.path.load")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .into_int_value();
        self.builder
            .build_conditional_branch(path_v, fail_bb, ok_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // OK branch. Load ret_alloca → (deep-copy into caller
        // arena for heap-bearing types) → store into out_val.
        // For Unit success (ret_ty None, out_val_param None)
        // the branch falls through with no store.
        self.builder.position_at_end(ok_bb);
        if let (Some(rt), Some(ret_slot), Some(out_val)) =
            (ret_ty, ret_alloca, out_val_param)
        {
            let llvm_ret_ty = self.llvm_basic_type(rt);
            let raw = self
                .builder
                .build_load(llvm_ret_ty, ret_slot, "fn.ret.load")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            // a fused clone's return filled the caller's storage, its
            // payload already in the caller's arena (GH #1530)
            let copied = if self.fused_dest.is_some() {
                raw
            } else {
                self.emit_method_return_deep_copy(raw, rt)?
            };
            self.builder
                .build_store(out_val, copied)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }
        self.builder
            .build_unconditional_branch(cleanup_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // FAIL branch. Same deep-copy treatment for the err
        // payload — for value-only err types this is a no-op
        // pass-through (scalars / Cells), for heap-bearing
        // payloads it anchors the bytes in caller_arena before
        // the scratch goes away.
        self.builder.position_at_end(fail_bb);
        {
            let llvm_err_ty = self.llvm_basic_type(payload_ty);
            let raw = self
                .builder
                .build_load(llvm_err_ty, err_alloca, "fn.err.load")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            let copied = self.emit_method_return_deep_copy(raw, payload_ty)?;
            self.builder
                .build_store(out_err_param, copied)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }
        self.builder
            .build_unconditional_branch(cleanup_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // CLEANUP: shared flush + scratch-destroy + `ret i1 path`.
        //
        // Order matters twice over. Deep-copy already happened
        // above, so destroying the scratch frees only bytes the
        // caller is no longer reading. And the flush MUST precede
        // the destroy: a fresh-factory locus let-bound in this
        // method's frame is allocated out of the method scratch
        // (the factory allocates in the caller's published arena,
        // and a method publishes its own scratch), so its struct
        // LIVES in the region the destroy reclaims. Dissolving
        // after the destroy loads the locus's `__arena` field out
        // of freed — and, via the subregion freelist, recycled —
        // memory and hands the garbage to `lotus_arena_destroy`.
        //
        // This epilogue had the two the wrong way round while every
        // other one (the non-fallible method epilogues, the second
        // cleanup below) flushed first, so the bug was reachable
        // only from a FALLIBLE locus method that let-binds a
        // factory result: a downstream trainer whose
        // `fit(...) -> () fallible(E)` preallocated two row buffers
        // segfaulted in `lotus_arena_destroy` at method exit after
        // computing entirely correct results.
        self.builder.position_at_end(cleanup_bb);
        self.flush_dissolve_frame()?;
        self.close_method_scratch()?;
        self.builder
            .build_return(Some(&path_v))
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        // The synthetic epilogue location must not leak into the
        // NEXT function's pre-statement instructions ("!dbg
        // attachment points at wrong subprogram").
        self.builder.unset_current_debug_location();
        self.di_current_loc = None;
        Ok(())
    }

    /// v1.x-FORM-2 PR6: fallible-fn exit epilogue. Branches on
    /// the i1 path indicator. Both branches deep-copy their
    /// respective local stage into caller_arena and store the
    /// resulting SSA into the caller-provided sret slot
    /// (`out_val_param` / `out_err_param`). The branches then
    /// converge on a cleanup block that runs the shared
    /// deferred-dissolves flush + subregion destroy + `ret i1
    /// path`.
    pub(crate) fn emit_fallible_fn_exit_epilogue(
        &mut self,
        sig: &FnSig<'ctx>,
        fallible: &FallibleCtx<'ctx>,
        caller_arena_alloca: PointerValue<'ctx>,
        fn_arena_alloca: PointerValue<'ctx>,
    ) -> Result<(), CodegenError> {
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        let bool_t = self.context.bool_type();
        let func = self
            .current_fn
            .expect("current_fn set during fn body lowering");

        let ok_bb = self.context.append_basic_block(func, "fn.exit.ok");
        let fail_bb = self.context.append_basic_block(func, "fn.exit.fail");
        let cleanup_bb =
            self.context.append_basic_block(func, "fn.exit.cleanup");
        // Synthesized epilogue needs a !dbg when the fn has a
        // subprogram (DI verifier fix, 2026-07-03).
        self.di_ensure_synthetic_loc(func);

        // Builder is positioned at exit_bb on entry (caller did so).
        // Load the path indicator and conditional-branch.
        let path_v = self
            .builder
            .build_load(bool_t, fallible.path_alloca, "fn.fail.path.load")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .into_int_value();
        self.builder
            .build_conditional_branch(path_v, fail_bb, ok_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // OK branch: deep-copy ret_alloca → caller_arena, store
        // into out_val. v1 rejects void+fallible at declare time
        // (out_val_param is always Some when fallible).
        self.builder.position_at_end(ok_bb);
        // The locus the ok path hands back: the cleanup's flush skips
        // an entry holding it (`frame_returned_locus`), on the ok path
        // only.
        let mut returned_locus = None;
        if let (Some(ret_ty), Some(out_val_param)) =
            (&sig.ret, fallible.out_val_param)
        {
            let ret_alloca = self
                .current_user_fn_ret_alloca
                .expect("ret_alloca set when ret type is Some");
            let llvm_ret_ty = self.llvm_basic_type(ret_ty);
            let raw_ret = self
                .builder
                .build_load(llvm_ret_ty, ret_alloca, "fn.ret.load")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            returned_locus = self.returned_locus_ptr(ret_ty, raw_ret)?;
            let dest_arena = self
                .builder
                .build_load(ptr_t, caller_arena_alloca, "caller_arena.load")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                .into_pointer_value();
            let copied =
                self.emit_return_value_deep_copy(raw_ret, ret_ty, dest_arena)?;
            self.builder
                .build_store(out_val_param, copied)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }
        let ok_end = self.builder.get_insert_block().expect("ok block positioned");
        self.builder
            .build_unconditional_branch(cleanup_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // FAIL branch: deep-copy err_alloca → caller_arena, store
        // into out_err.
        self.builder.position_at_end(fail_bb);
        {
            let llvm_err_ty = self.llvm_basic_type(&fallible.payload_ty);
            let raw_err = self
                .builder
                .build_load(llvm_err_ty, fallible.err_alloca, "fn.err.load")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            let dest_arena = self
                .builder
                .build_load(ptr_t, caller_arena_alloca, "caller_arena.fail.load")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                .into_pointer_value();
            let copied_err = self.emit_return_value_deep_copy(
                raw_err,
                &fallible.payload_ty,
                dest_arena,
            )?;
            self.builder
                .build_store(fallible.out_err_param, copied_err)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }
        let fail_end = self.builder.get_insert_block().expect("fail block positioned");
        self.builder
            .build_unconditional_branch(cleanup_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // CLEANUP: same shared work the non-fallible epilogue does
        // — drain deferred dissolves and destroy the per-call
        // subregion — then `ret i1 path`. Doing flush exactly
        // once here is why the branches don't run their own
        // cleanup. `path_v` dominates this block (exit_bb is the
        // only predecessor of ok/fail/exit_bb chain).
        self.builder.position_at_end(cleanup_bb);
        self.frame_returned_locus = match returned_locus {
            Some(p) => {
                let phi = self
                    .builder
                    .build_phi(ptr_t, "fn.ret.locus")
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let null = ptr_t.const_null();
                phi.add_incoming(&[(&p, ok_end), (&null, fail_end)]);
                Some(phi.as_basic_value().into_pointer_value())
            }
            None => None,
        };
        let flushed = self.flush_dissolve_frame();
        self.frame_returned_locus = None;
        flushed?;
        let arena_destroy = self
            .module
            .get_function("lotus_arena_destroy")
            .expect("lotus_arena_destroy declared");
        let fn_arena_loaded = self
            .builder
            .build_load(ptr_t, fn_arena_alloca, "fn.arena.load")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_call(
                arena_destroy,
                &[fn_arena_loaded.into()],
                "fn.arena.destroy",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_return(Some(&path_v))
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder.unset_current_debug_location();
        self.di_current_loc = None;
        Ok(())
    }

    /// v1.x-FORM-2 PR6: lower an `inner or disposition` expression
    /// where `inner` resolves to a fallible call. Allocates the
    /// sret slots, emits the call (i1 path return), and branches:
    /// ok branch loads the success slot; err branch either
    /// substitutes per `or <expr>` / `or handler(err)` or
    /// propagates per `or raise` (sret-copy into enclosing
    /// fallible fn OR `lotus_root_panic` if escaping the
    /// implicit main locus). Substitute joins via phi; raise
    /// terminates the err branch, so the join only has the ok
    /// branch as predecessor.
    ///
    /// `value_discarded`: the `or` is a statement, so its value is thrown
    /// away. A substitute is then run for its effect, whatever the call's
    /// success type, as the check reads it (spec/types.md: "In statement
    /// position the substituted value is discarded, so the handler's
    /// success type needn't match the call's"): `f() or { log(err); };`
    /// on an `Int`-returning `f`, or `f() or note(err);` with a handler of
    /// another type.
    pub(crate) fn lower_or_expr(
        &mut self,
        inner: &Expr,
        disposition: &OrDisposition,
        scope: &Scope<'ctx>,
        value_discarded: bool,
    ) -> Result<(Option<BasicValueEnum<'ctx>>, Option<CodegenTy>), CodegenError> {
        // GH #2094: an error this `or` propagates leaves the frame, so the
        // primitive's payload for it is built outside the iteration arenas
        // (`Cx::error_payload`); an `or` nested in the operand decides its
        // own.
        let leaves = matches!(disposition, OrDisposition::Raise(_) | OrDisposition::Fail(..));
        let prev = std::mem::replace(&mut self.or_error_leaves_frame, leaves);
        let out = self.lower_or_expr_in(inner, disposition, scope, value_discarded);
        self.or_error_leaves_frame = prev;
        out
    }

    fn lower_or_expr_in(
        &mut self,
        inner: &Expr,
        disposition: &OrDisposition,
        scope: &Scope<'ctx>,
        value_discarded: bool,
    ) -> Result<(Option<BasicValueEnum<'ctx>>, Option<CodegenTy>), CodegenError> {
        // GH #793 — does this `or` hand back a proven-fresh factory's
        // locus? Decided from the AST BEFORE the inner call is
        // lowered: the value this expression produces is the INNER
        // call's, and the ok branch below is the only place it is
        // unambiguously that.
        //
        // GH #921 A3, commit 1: who owns it is the owner table's
        // answer for the inner call's node. `suppress_fresh_temp`
        // used to carry it and had to be taken HERE rather than at
        // the GH #402 hook, because the one-shot flag would otherwise
        // have been consumed by an ARGUMENT of the inner call. A
        // per-node table has no such ordering to get right.
        let inner_fresh_locus: Option<String> = match inner {
            Expr::Call { callee, .. } => self.fresh_factory_locus(callee, scope),
            _ => None,
        };
        let ok_owned_elsewhere = matches!(
            self.owner_table.temp_verdict(self.owner_table.entry_of(inner)),
            crate::ownership::TempVerdict::SiteOwned
        );
        // GH #1076 (U2, U3): a narrowing `T(x) or …`, `x.in(u) or …`, `q / n
        // or …`, from its row: a clamp, a wrap or a rounding is the value
        // itself; any other discharge is the checked value this `or`'s join
        // takes, as a fallible call's result.
        let narrowing = match self.conversion_operand(inner) {
            Some((row, operand)) => {
                let Some(arg) = operand else {
                    return Err(CodegenError::UnsupportedAt(
                        format!("`{}(…)` converts one value", row.target),
                        inner.span(),
                    ));
                };
                match self.lower_conversion(&row, arg, scope)? {
                    crate::conversion::Converted::Value(v, t) => return Ok((Some(v), Some(t))),
                    crate::conversion::Converted::Checked(call) => Some(call),
                }
            }
            _ => None,
        };
        let call = match narrowing {
            Some(call) => call,
            None => self.lower_fallible_call(inner, scope)?,
        };
        let func = self
            .current_fn
            .ok_or_else(|| {
                CodegenError::Unsupported(
                    "`or` expression outside a fn body".into(),
                )
            })?;
        let ok_bb = self.context.append_basic_block(func, "or.ok");
        let err_bb = self.context.append_basic_block(func, "or.err");
        self.builder
            .build_conditional_branch(call.i1_path, err_bb, ok_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // OK branch: load the success value out of the sret slot
        // when there is one. v1.x-FORM-4: `() fallible(E)` calls
        // (e.g. hashmap.remove) carry `success_ty = None` and no
        // out_val_slot — the ok branch just falls through to the
        // join. A statement `or` reads it only when it is a locus the
        // owner registration below has to reclaim (GH #793): any other
        // value nothing reads, so that branch loads nothing.
        self.builder.position_at_end(ok_bb);
        let ok_v_opt: Option<BasicValueEnum<'ctx>> =
            match (&call.success_ty, call.out_val_slot) {
                (Some(succ_ty), Some(slot))
                    if !value_discarded || matches!(succ_ty, CodegenTy::LocusRef(_)) =>
                {
                    let llvm_succ_ty = self.llvm_basic_type(succ_ty);
                    let v = self
                        .builder
                        .build_load(llvm_succ_ty, slot, "or.ok.val")
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    Some(v)
                }
                _ => None,
            };
        // GH #793: an `or`-wrapped factory call still produces a locus
        // somebody has to reclaim, and nothing did.
        //
        // `let c = std::process::spawn("sleep\n30") or raise;` left the
        // child running with PPID 1 after the program exited, its pipe
        // fds open and its handle's arena abandoned — and the same for
        // any factory-returned locus, because the `or` wrapper hides
        // the call from BOTH rules that hand a factory result an owner:
        // the binding-scoped one at `Stmt::Let` (GH #383) and the
        // unbound-temporary one in `lower_expr` (GH #402), each of
        // which matches on `Expr::Call` and sees an `Expr::Or`.
        //
        // The owner is registered here, on the OK branch, because that
        // is the only place where the value is unambiguously the inner
        // call's. The err branch either diverges (`raise` / `fail`) or
        // substitutes a DIFFERENT value that already has its own owner
        // (an unowned literal registers itself — GH #814; a fresh
        // factory call in that position takes a temp — GH #402), so a
        // slot written only on this branch dissolves exactly the value
        // that was actually produced, exactly once. The slot is
        // NULL-initialized in the entry block, which is what makes the
        // never-stored err path a skip at the flush rather than a
        // teardown of stack garbage.
        if let (Some(CodegenTy::LocusRef(lname)), Some(v), Some(fresh_l)) =
            (&call.success_ty, &ok_v_opt, &inner_fresh_locus)
        {
            if fresh_l == lname
                && !ok_owned_elsewhere
                && !self.deferred_dissolves.is_empty()
                && v.is_pointer_value()
            {
                let lname = lname.clone();
                let ptr = v.into_pointer_value();
                let slot = self.deferred_dissolve_slot_alloca(&lname)?;
                // GH #815: the slot is one alloca per SITE, so a site
                // inside a loop rewrites it every iteration and the
                // scope-exit flush would only ever find the LAST
                // result. Control reaching here again is the proof the
                // previous occupant is dead — reclaim it before the
                // store overwrites the only record of it.
                if !self.loops.is_empty() {
                    self.emit_deferred_slot_reuse_teardown(slot, &lname)?;
                }
                self.builder
                    .build_store(slot, ptr)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.emit_unwind_push(slot, &lname, None)?;
                self.deferred_dissolves
                    .last_mut()
                    .expect("checked non-empty")
                    .push((slot, lname, None));
            }
        }
        let ok_end_bb = self
            .builder
            .get_insert_block()
            .expect("ok branch open");

        // ERR branch.
        self.builder.position_at_end(err_bb);
        let err_join: Option<(Option<BasicValueEnum<'ctx>>, inkwell::basic_block::BasicBlock<'ctx>)> =
            match disposition {
                OrDisposition::Raise(at) => {
                    self.lower_or_raise(&call, *at, scope)?;
                    None
                }
                // GH #255: typecheck rejects `or wait` in
                // expression position; defensive here.
                OrDisposition::Wait(_) => {
                    return Err(CodegenError::Unsupported(
                        "`or wait` is only legal on a bus send to a \
                         transport-bound topic"
                            .to_string(),
                    ));
                }
                OrDisposition::Fail(payload, _) => {
                    // B3 / G6: `or fail X` — evaluate X as the
                    // enclosing fallible fn's declared payload type
                    // and divert to the err-path exit. Symmetric to
                    // `or raise` but the caller picks the payload
                    // (often to translate one error shape into
                    // another), rather than re-emitting the inner
                    // call's payload verbatim.
                    self.lower_or_fail(payload, &call, scope)?;
                    None
                }
                OrDisposition::Discard(_) => {
                    // `or discard`: the err branch is a no-op (no
                    // fallback expr evaluated, err value swallowed).
                    // A value-bearing call is discarded only in
                    // statement position — the checker refuses it
                    // where the value is used — and the join below
                    // hands back no value for it.
                    let sub_end_bb = self
                        .builder
                        .get_insert_block()
                        .expect("discard branch open");
                    Some((None, sub_end_bb))
                }
                OrDisposition::Substitute(rhs) => {
                    // `err` binding implicit on substitute RHS, per
                    // AST docstring (`Expr::Or`). The binding's
                    // alloca is the inner call's out_err_slot, so
                    // reads of `err.field` GEP through it the same
                    // way reads of any locally-bound TypeRef would.
                    let mut sub_scope = Scope {
                        locals: scope.locals.clone(),
                    };
                    sub_scope.locals.insert(
                        "err".to_string(),
                        (call.out_err_slot, call.payload_ty.clone()),
                    );
                    // 2026-07-02 fallible handlers: when the
                    // substitute is itself a fallible call
                    // (`db() or self.convert(err)` with `convert`
                    // declared `fallible(E2)`), its failure
                    // propagates through the ENCLOSING fn's error
                    // path — implicit `or raise`. Lower by rewriting
                    // to the equivalent already-supported nested form
                    // `db() or (self.convert(err) or raise)` and
                    // recursing; the typechecker validated E2 against
                    // the enclosing fallible payload. Closes the pond
                    // stash-bridge idiom (jobs::Queue non-reentrancy).
                    let rhs_wrapped;
                    let rhs: &Expr = if self.expr_is_fallible_call(rhs, scope)
                    {
                        rhs_wrapped = Expr::Or {
                            inner: rhs.clone(),
                            disposition: OrDisposition::Raise(rhs.span()),
                            span: rhs.span(),
                        };
                        &rhs_wrapped
                    } else {
                        rhs
                    };
                    // GH #853: the field owns this branch's value
                    // too, so the substitute does not ALSO become a
                    // frame temporary — it would be dissolved twice,
                    // once by the frame at the enclosing fn's exit
                    // with the owner still pointing at it, and once
                    // by the owner's cascade.
                    //
                    // GH #921 A3, commit 1: nothing has to be armed
                    // for that any more, and `or_field_owner_locus`
                    // — the one-shot that carried the field's locus
                    // into this branch so the substitute could be
                    // recognised — is gone with it. The substitute is
                    // its own node, the table gave it the field's
                    // decision when it walked the initialiser, and
                    // the GH #402 hook reads that decision where the
                    // substitute is lowered. A nested `or` needs no
                    // re-arming for the same reason.
                    let (sub_v, sub_ty) = if call.success_ty.is_none() || value_discarded {
                        // v1.x-FORM-4: Unit-success fallible (e.g.
                        // hashmap.remove / write_file). The substitute RHS
                        // is Unit-typed. A statement `or` on a value-bearing
                        // call is the same: the substitute runs for its
                        // effect and the join below gives no value.
                        let mut sub_mut_scope = Scope {
                            locals: sub_scope.locals.clone(),
                        };
                        match rhs {
                            // A `{ block }` disposer — `… or { println(…); }`
                            // or `… or { return; }`. Lower the block body
                            // directly: `lower_stmt` has no
                            // `Stmt::Expr(Block)` form, so wrapping it as a
                            // statement hits the "expression statement other
                            // than locus literal or builtin call" reject
                            // (this is the `or { block }`-in-statement-
                            // position gap; it bit the `let _: ()` form too).
                            Expr::Block(b) => {
                                self.lower_block(b, &mut sub_mut_scope)?;
                            }
                            // Any other Unit-typed RHS — `ignore(err)`,
                            // `noop()` — lower as a statement so a Unit-
                            // returning fn call works without the
                            // expression-position "fn returns no value"
                            // reject.
                            Expr::Call { .. } | Expr::Or { .. } => {
                                let s = Stmt::Expr(rhs.clone());
                                self.lower_stmt(&s, &mut sub_mut_scope)?;
                            }
                            Expr::If(ifs) => {
                                let s = Stmt::If((**ifs).clone());
                                self.lower_stmt(&s, &mut sub_mut_scope)?;
                            }
                            Expr::Match(m) => {
                                let s = Stmt::Match((**m).clone());
                                self.lower_stmt(&s, &mut sub_mut_scope)?;
                            }
                            // A plain value thrown away (`f() or 0;`):
                            // evaluated, and dropped.
                            _ => {
                                let _ = self.lower_expr_opt(rhs, &sub_mut_scope)?;
                            }
                        }
                        (None, None)
                    } else {
                        match rhs {
                            // A block the checker types `()` where the
                            // call has a value: the check accepted it
                            // because it never ends (`or { return x; }`).
                            // It is built as statements and gives no
                            // value; the join below sees the branch
                            // closed (GH #2111).
                            Expr::Block(b) if self.row_is_unit(rhs) => {
                                let mut sub_mut_scope = Scope {
                                    locals: sub_scope.locals.clone(),
                                };
                                self.lower_block(b, &mut sub_mut_scope)?;
                                (None, None)
                            }
                            _ => self.lower_expr_opt(rhs, &sub_scope)?,
                        }
                    };
                    // A disposer that always diverges — `or { return …; }`
                    // or `or { fail …; }`, built as statements above —
                    // terminates the err branch and produces NO substitute
                    // value. Detect the terminator and treat it like `or
                    // raise`: the err branch is closed, and only the ok
                    // value reaches the join.
                    // A block whose own value lowering ended control
                    // flow (a trailing `match` diverging in every arm)
                    // continued in a dead block: that is the same
                    // divergence, sealed here (`seal_dead`).
                    let diverged = self
                        .builder
                        .get_insert_block()
                        .and_then(|bb| bb.get_terminator())
                        .is_some()
                        || self.seal_dead()?;
                    if diverged {
                        None
                    } else {
                        // Downstream handoff: a `Concrete { }`
                        // substitute for an interface-typed success
                        // coerces to the fat pointer — the same
                        // LocusRef→Interface rule arg-position and
                        // let-ascription sites already apply. The
                        // `@form`-synthesized fallible methods (e.g.
                        // vec `get`) reach this comparison with the
                        // uncoerced LocusRef, so coerce before it.
                        let (sub_v, sub_ty) = if let (
                            Some(v),
                            Some(CodegenTy::LocusRef(l)),
                            Some(CodegenTy::Interface(iface)),
                        ) =
                            (&sub_v, &sub_ty, &call.success_ty)
                        {
                            let fat = self.coerce_to_interface(
                                v.into_pointer_value(),
                                l,
                                iface,
                            )?;
                            (Some(fat.into()), call.success_ty.clone())
                        } else {
                            (sub_v, sub_ty)
                        };
                        // A bare `0` is every quantity's zero (spec/units.md),
                        // so the check admits `1day / 4 or 0`: a Duration (or
                        // a Time's count) is the integer it holds.
                        let sub_ty = match (&sub_ty, &call.success_ty) {
                            (Some(CodegenTy::Int), Some(want @ (CodegenTy::Duration | CodegenTy::Time)))
                                if hale_types::unit_values::int_literal(rhs) == Some(0) =>
                            {
                                Some(want.clone())
                            }
                            _ => sub_ty,
                        };
                        if !value_discarded && sub_ty != call.success_ty {
                            return Err(CodegenError::Invalid(format!(
                                "`or` substitute type mismatch: expected \
                                 {}, got {}",
                                crate::codegen::ty_or_nothing(call.success_ty.as_ref()), crate::codegen::ty_or_nothing(sub_ty.as_ref())
                            )));
                        }
                        // The rhs lowering may have created intermediate
                        // blocks; the current insert block is where we
                        // need to br from for the phi to see the right
                        // predecessor.
                        let sub_end_bb = self
                            .builder
                            .get_insert_block()
                            .expect("substitute branch open");
                        Some((sub_v, sub_end_bb))
                    }
                }
            };

        // JOIN.
        let join_bb = self.context.append_basic_block(func, "or.join");
        self.builder.position_at_end(ok_end_bb);
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        match err_join {
            None => {
                // Raise: err branch terminated. Only ok flows to
                // the join. Result is the ok-branch SSA directly
                // (or None for Unit-success).
                self.builder.position_at_end(join_bb);
                Ok((ok_v_opt, call.success_ty))
            }
            Some((sub_v, sub_end_bb)) => {
                self.builder.position_at_end(sub_end_bb);
                self.builder
                    .build_unconditional_branch(join_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder.position_at_end(join_bb);
                // `or discard` produces Unit whatever the call's
                // success type: its value is thrown away; so does any
                // statement `or`.
                if value_discarded || matches!(disposition, OrDisposition::Discard(_)) {
                    return Ok((None, None));
                }
                match (ok_v_opt, sub_v, &call.success_ty) {
                    (Some(ok_v), Some(sv), Some(succ_ty)) => {
                        let llvm_succ_ty = self.llvm_basic_type(succ_ty);
                        let phi = self
                            .builder
                            .build_phi(llvm_succ_ty, "or.result")
                            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                        phi.add_incoming(&[
                            (&ok_v, ok_end_bb),
                            (&sv, sub_end_bb),
                        ]);
                        Ok((Some(phi.as_basic_value()), call.success_ty))
                    }
                    _ => Ok((None, call.success_ty)),
                }
            }
        }
    }

    /// v1.x-FORM-4: wrapper around `lower_expr` for sub-expressions
    /// whose result may be Unit. `lower_expr` returns
    /// `(BasicValueEnum, CodegenTy)` — for `or`-disposition
    /// substitute RHSs that may evaluate to Unit (matching a
    /// `() fallible(E)` call), we need the option-wrapped variant.
    /// Falls through to `lower_expr` for the value-producing case
    /// and special-cases `Expr::Tuple([])` (the Unit literal `()`)
    /// for the no-value case.
    pub(crate) fn lower_expr_opt(
        &mut self,
        e: &Expr,
        scope: &Scope<'ctx>,
    ) -> Result<(Option<BasicValueEnum<'ctx>>, Option<CodegenTy>), CodegenError> {
        if let Expr::Tuple(parts, _) = e {
            if parts.is_empty() {
                return Ok((None, None));
            }
        }
        let (v, ty) = self.lower_expr(e, scope)?;
        Ok((Some(v), Some(ty)))
    }

    /// v1.x-FORM-2 PR6: lower the inner expression of an `or`,
    /// emitting the fallible-ABI call. Today only handles direct
    /// `Expr::Ident(fn_name)` callees that resolve to a fallible
    /// user fn. Synthesized form-vec methods (`l.get(i)`,
    /// `l.pop()`) lower as-if-fallible inline in commit 4 (PR5
    /// finale); other shapes (path calls, generic-fn callees)
    /// reject with a clear diagnostic.
    /// 2026-07-02 fallible handlers: conservative classifier for
    /// "this substitute expression is a call to a USER-DECLARED
    /// fallible fn" — the shapes the `or <handler>` implicit-raise
    /// sugar rewrites. Free fns (bare + imported-path) resolve via
    /// `user_fns`; method calls resolve the receiver to a locus
    /// (self / local LocusRef / self.<field> LocusRef) and consult
    /// the AST for a `fallible(E)` member fn, mirroring
    /// `try_lower_user_locus_fallible_method`. Deliberately FALSE
    /// for `@form` synthesized methods and stdlib path-calls — for
    /// those, write the explicit nested form
    /// `call() or (handler(err) or raise)`.
    pub(crate) fn expr_is_fallible_call(
        &self,
        e: &Expr,
        scope: &Scope<'ctx>,
    ) -> bool {
        let Expr::Call { callee, .. } = e else {
            return false;
        };
        match callee.as_ref() {
            Expr::Ident(id) => self
                .user_fns
                .get(&id.name)
                .map_or(false, |s| s.fallible.is_some()),
            Expr::Path(qn) => {
                let segs: Vec<&str> =
                    qn.segments.iter().map(|s| s.name.as_str()).collect();
                self.mangled_for_path(&segs)
                    .and_then(|m| self.user_fns.get(&m).cloned())
                    .map_or(false, |s| s.fallible.is_some())
            }
            Expr::Field { receiver, name, .. } => {
                let locus_name: Option<String> = match receiver.as_ref() {
                    Expr::KwSelf(_) => self
                        .current_self
                        .as_ref()
                        .map(|cs| cs.locus_name.clone()),
                    Expr::Ident(v) => {
                        scope.locals.get(&v.name).and_then(|(_, t)| match t {
                            CodegenTy::LocusRef(n) => Some(n.clone()),
                            _ => None,
                        })
                    }
                    Expr::Field {
                        receiver: r2,
                        name: f2,
                        ..
                    } if matches!(r2.as_ref(), Expr::KwSelf(_)) => self
                        .current_self
                        .as_ref()
                        .and_then(|cs| cs.fields.get(&f2.name).cloned())
                        .and_then(|(_, t)| match t {
                            CodegenTy::LocusRef(n) => Some(n),
                            _ => None,
                        }),
                    _ => None,
                };
                let Some(ln) = locus_name else {
                    return false;
                };
                self.program.items.iter().any(|item| {
                    matches!(item,
                        TopDecl::Locus(l) if l.name.name == ln
                            && l.members.iter().any(|m| matches!(m,
                                LocusMember::Fn(fd)
                                    if fd.name.name == name.name
                                        && fd.fallible.is_some())))
                })
            }
            _ => false,
        }
    }

    pub(crate) fn lower_fallible_call(
        &mut self,
        inner: &Expr,
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        let (callee, args) = match inner {
            Expr::Call { callee, args, .. } => (callee.as_ref(), args),
            _ => {
                return Err(CodegenError::Unsupported(format!(
                    "`or` requires a fallible call expression; got {}",
                    crate::codegen::expr_form(inner)
                )));
            }
        };
        // Resolve callee to a free-fn name in `user_fns`. Three
        // shapes route here:
        //   - `Expr::Ident(id)` — bare free-fn call.
        //   - `Expr::Field { receiver, name }` — method call;
        //     dispatched to lower_fallible_method_call.
        //   - `Expr::Path(qn)` — path-qualified call. Two
        //     sub-cases: imported-lib free fns resolve via
        //     `mangled_for_path` into `user_fns` exactly like
        //     bare idents; stdlib path-calls (`std::io::fs::*`,
        //     etc.) route to `try_lower_fallible_stdlib_path_call`
        //     for the per-path synthesis (see #68 / IoError flip).
        let resolved_name: String = match callee {
            Expr::Ident(id) => {
                // bounded[T; N] fallible intrinsics: push/at with a
                // bounded-typed first arg. Falls through to the
                // user-fn path when arg0 isn't bounded.
                let call_id = match inner {
                    Expr::Call { id, .. } => *id,
                    _ => hale_syntax::ast::NodeId::NONE,
                };
                if let Some(result) = self
                    .try_lower_bounded_fallible_intrinsic(
                        &id.name, args, scope, call_id,
                    )?
                {
                    return Ok(result);
                }
                // GH #1966: a generic fallible fn, specialized as a
                // plain call to it is, and called through the fallible
                // ABI like any other fallible fn.
                if self.generic_fn_templates.contains_key(&id.name) && !self.user_fns.contains_key(&id.name) {
                    self.generic_fn_instance(&id.name, call_id, id.span, args.len())?
                } else {
                    id.name.clone()
                }
            }
            Expr::Field { receiver, name, .. } => {
                return self.lower_fallible_method_call(
                    receiver, &name.name, args, scope,
                );
            }
            Expr::Path(qn) => {
                let segs: Vec<&str> =
                    qn.segments.iter().map(|s| s.name.as_str()).collect();
                // Try stdlib fallible synth first — the fs/tcp
                // path-calls that #68 flipped to fallible(IoError)
                // emit their wrappers inline here.
                if let Some(result) =
                    self.try_lower_fallible_stdlib_path_call(&segs, qn.span, args, scope)?
                {
                    return Ok(result);
                }
                // GH #1964 / #1966: an imported seed's generic
                // fallible fn.
                if let Some(name) = self.imported_generic_template(qn) {
                    let call_id = match inner {
                        Expr::Call { id, .. } => *id,
                        _ => hale_syntax::ast::NodeId::NONE,
                    };
                    self.generic_fn_instance(&name, call_id, qn.span, args.len())?
                } else {
                    // Otherwise the path is either an imported-lib free
                    // fn (mangled name lives in `user_fns`) or unknown.
                    match self.mangled_for_path(&segs) {
                        Some(mangled) => mangled,
                        None => {
                            return Err(CodegenError::Unsupported(format!(
                                "`or` over unknown path call `{}`",
                                segs.join("::")
                            )));
                        }
                    }
                }
            }
            _ => {
                return Err(CodegenError::Unsupported(format!(
                    "`or` callee shape not yet supported: {}",
                    crate::codegen::expr_form(callee)
                )));
            }
        };
        let sig = self
            .user_fns
            .get(&resolved_name)
            .cloned()
            .ok_or_else(|| {
                CodegenError::Unsupported(format!(
                    "`or` over call to unknown fn `{}`",
                    resolved_name
                ))
            })?;
        let payload_ty = sig.fallible.clone().ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "`or` applied to non-fallible fn `{}`",
                resolved_name
            ))
        })?;
        // A2 (G2): `-> () fallible(E)` is the Unit-success shape.
        // `success_ty` stays None; out_val sret slot is skipped at
        // call site; FallibleCallResult carries `out_val_slot: None`
        // so the downstream `or` machinery falls through cleanly.
        let success_ty: Option<CodegenTy> = sig.ret.clone();
        if args.len() > sig.params.len() {
            return Err(CodegenError::Unsupported(format!(
                "fallible fn `{}` expects at most {} args, got {}",
                resolved_name,
                sig.params.len(),
                args.len()
            )));
        }
        for (i, default) in sig.defaults.iter().enumerate() {
            if i >= args.len() && default.is_none() {
                return Err(CodegenError::Unsupported(format!(
                    "fallible fn `{}`: required param at position {} not \
                     provided (only {} args given)",
                    resolved_name,
                    i,
                    args.len()
                )));
            }
        }

        // Allocate the sret slots BEFORE lowering args so the
        // alloca lands in the entry block (LLVM's mem2sem treats
        // entry-block allocas specially) and the slot pointers
        // are stable across arg-expression lowering.
        // A2 (G2): Unit-success fallible fns have no out_val slot —
        // skip the alloca + arg push entirely. The callee's ABI is
        // `(__caller_arena, params..., out_err) -> i1`.
        let out_val_slot: Option<PointerValue<'ctx>> = match &success_ty {
            Some(st) => Some(self.alloca_for(st, "or.out_val.slot")?),
            None => None,
        };
        let out_err_slot = self.alloca_for(&payload_ty, "or.out_err.slot")?;

        let caller_arena_at_call = self.call_site_arena(args, scope)?;
        let mut llvm_args: Vec<BasicMetadataValueEnum<'ctx>> =
            Vec::with_capacity(sig.params.len() + 3);
        llvm_args.push(caller_arena_at_call.into());
        for i in 0..sig.params.len() {
            let (v, ty) = if i < args.len() {
                self.lower_arg_for(&args[i], Some(&sig.params[i]), scope)?
            } else {
                let default = sig
                    .defaults[i]
                    .as_ref()
                    .expect("checked above");
                self.lower_default_in_caller(default, scope)?
            };
            // Same arg-coercion shape as lower_user_fn_call.
            let v = if let (CodegenTy::Interface(iface), CodegenTy::LocusRef(l)) =
                (&sig.params[i], &ty)
            {
                let fat = self.coerce_to_interface(
                    v.into_pointer_value(),
                    l,
                    iface,
                )?;
                fat.into()
            } else if ty != sig.params[i] && crate::stdlib::fixed::int_fits(&ty, &sig.params[i]) {
                // GH #2132: a lossless widening (or a fixed-width integer's literal)
                self.fit_int(v, &ty, &sig.params[i])?
            } else if sig.params[i] == CodegenTy::Float && ty == CodegenTy::Int {
                let widened = self.coerce_to_float(
                    v,
                    &ty,
                    &format!("fallible fn `{}` arg {}", resolved_name, i),
                )?;
                widened.into()
            } else if view_coerces_to(&ty, &sig.params[i]) {
                // F.30 / F.30b (5a): BytesView → Bytes / StringView →
                // String at user-defined fallible-fn arg sites.
                // Mirrors the non-fallible fn-arg coercion in
                // lower_user_fn_call. The unpack helper emits the
                // epoch check + extracts the underlying data ptr.
                self.unpack_view_if_needed(v, &ty)?
            } else if ty != sig.params[i] {
                return Err(CodegenError::Unsupported(format!(
                    "fallible fn `{}` arg {} type mismatch: expected {}, \
                     got {}",
                    resolved_name, i, sig.params[i], ty
                )));
            } else {
                v
            };
            llvm_args.push(v.into());
        }
        if let Some(slot) = &out_val_slot {
            llvm_args.push((*slot).into());
        }
        llvm_args.push(out_err_slot.into());

        let call = self
            .builder
            .build_call(
                sig.func,
                &llvm_args,
                &format!("{}.fallible.call", resolved_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let i1_path = call
            .try_as_basic_value()
            .left()
            .expect("fallible fn returns i1")
            .into_int_value();

        Ok(FallibleCallResult {
            i1_path,
            out_val_slot,
            out_err_slot,
            success_ty,
            payload_ty,
        })
    }

    /// Dispatcher for `path or raise` where the path resolves to a
    /// fallible stdlib path-call (`std::io::fs::read_file`, etc.):
    /// [`Cx::lower_std_fallible_call`], from the path's row. Returns:
    ///   - `Ok(Some(result))` — the path is a known fallible stdlib
    ///     surface; the call was lowered.
    ///   - `Ok(None)` — it is not; the caller falls through to other
    ///     resolution paths.
    ///   - `Err(_)` — it is, but lowering failed (arity, type, etc.),
    ///     or it is a stdlib call whose row says it cannot fail.
    pub(crate) fn try_lower_fallible_stdlib_path_call(
        &mut self,
        segs: &[&str],
        at: hale_syntax::Span,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<Option<FallibleCallResult<'ctx>>, CodegenError> {
        self.lower_std_fallible_call(segs, at, args, scope)
    }

    /// Shared completion helper for the IoError-bearing fallible
    /// path-calls. The caller has evaluated args, run the C
    /// primitive, and computed `is_err: i1` from the primitive's
    /// sentinel return. This helper:
    ///   1. Branches on is_err.
    ///   2. On err path: emits the lazy IoError into out_err_slot.
    ///   3. Joins; returns the FallibleCallResult.
    /// `success_value` is Some(value, ty) for value-returning
    /// surfaces (read_file → String, file_size → Int) or None for
    /// Unit-returning surfaces (write_file, mkdir).
    pub(crate) fn complete_io_fallible_call(
        &mut self,
        is_err: IntValue<'ctx>,
        path_str_ptr: BasicValueEnum<'ctx>,
        success_value: Option<(BasicValueEnum<'ctx>, CodegenTy)>,
        label: &str,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        let payload_ty = CodegenTy::TypeRef("IoError".to_string());
        let out_err_slot = self.alloca_for(
            &payload_ty,
            &format!("{}.out_err.slot", label),
        )?;
        let (out_val_slot_opt, success_ty_opt) = match &success_value {
            Some((_, ty)) => (
                Some(self.alloca_for(
                    ty,
                    &format!("{}.out_val.slot", label),
                )?),
                Some(ty.clone()),
            ),
            None => (None, None),
        };

        let func = self
            .current_fn
            .expect("fallible-stdlib-path call inside fn body");
        let lazy_err_bb = self.context.append_basic_block(
            func,
            &format!("{}.lazy_err", label),
        );
        let store_ok_bb = self.context.append_basic_block(
            func,
            &format!("{}.store_ok", label),
        );
        let join_bb = self.context.append_basic_block(
            func,
            &format!("{}.join", label),
        );

        self.builder
            .build_conditional_branch(is_err, lazy_err_bb, store_ok_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // err path: build IoError, store in out_err_slot.
        self.builder.position_at_end(lazy_err_bb);
        // GH #2532: a call that parked answers for the path it was given,
        // which a field may have stopped holding meanwhile.
        let arena = self.current_arena_ptr()?;
        let failed = self.module.get_function("lotus_io_failed_path").expect("lotus_io_failed_path declared");
        let path_str_ptr = self
            .builder
            .build_call(failed, &[arena.into(), path_str_ptr.into()], "io.failed_path")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        let ie_ptr = self.emit_io_error_alloc(path_str_ptr)?;
        self.builder
            .build_store(out_err_slot, ie_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // ok path: store the success value (if any).
        self.builder.position_at_end(store_ok_bb);
        if let (Some(out_val_slot), Some((val, _))) = (out_val_slot_opt, &success_value) {
            self.builder
                .build_store(out_val_slot, *val)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(join_bb);
        Ok(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: out_val_slot_opt,
            out_err_slot,
            success_ty: success_ty_opt,
            payload_ty,
        })
    }

    /// 2026-05-17 — analog of `complete_io_fallible_call` for
    /// `std::str::parse_int` / `parse_float`. Difference: the err
    /// payload is `ParseError { kind, input }` instead of IoError.
    /// Caller provides the kind tag string + input pointer.
    pub(crate) fn complete_parse_fallible_call(
        &mut self,
        is_err: IntValue<'ctx>,
        input_str_ptr: BasicValueEnum<'ctx>,
        kind_tag: &str,
        success_value: Option<(BasicValueEnum<'ctx>, CodegenTy)>,
        label: &str,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        self.complete_parse_fallible_call_with(
            is_err,
            |_| Ok(input_str_ptr),
            kind_tag,
            success_value,
            label,
        )
    }

    /// `complete_parse_fallible_call` whose `input` text is built on the
    /// error path only, by `input`: a caller whose refused value is not
    /// already a String (`std::decimal::from_float`'s Float) formats it
    /// there, so the success path pays nothing for it.
    pub(crate) fn complete_parse_fallible_call_with(
        &mut self,
        is_err: IntValue<'ctx>,
        input: impl FnOnce(&mut Self) -> Result<BasicValueEnum<'ctx>, CodegenError>,
        kind_tag: &str,
        success_value: Option<(BasicValueEnum<'ctx>, CodegenTy)>,
        label: &str,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        let payload_ty = CodegenTy::TypeRef("ParseError".to_string());
        let out_err_slot = self.alloca_for(
            &payload_ty,
            &format!("{}.out_err.slot", label),
        )?;
        let (out_val_slot_opt, success_ty_opt) = match &success_value {
            Some((_, ty)) => (
                Some(self.alloca_for(
                    ty,
                    &format!("{}.out_val.slot", label),
                )?),
                Some(ty.clone()),
            ),
            None => (None, None),
        };

        let func = self
            .current_fn
            .expect("fallible-stdlib-path call inside fn body");
        let lazy_err_bb = self.context.append_basic_block(
            func,
            &format!("{}.lazy_err", label),
        );
        let store_ok_bb = self.context.append_basic_block(
            func,
            &format!("{}.store_ok", label),
        );
        let join_bb = self.context.append_basic_block(
            func,
            &format!("{}.join", label),
        );

        self.builder
            .build_conditional_branch(is_err, lazy_err_bb, store_ok_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // err path: build ParseError, store in out_err_slot.
        self.builder.position_at_end(lazy_err_bb);
        let input_str_ptr = input(self)?;
        let pe_ptr = self.emit_parse_error_alloc(input_str_ptr, kind_tag)?;
        self.builder
            .build_store(out_err_slot, pe_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // ok path: store the success value (if any).
        self.builder.position_at_end(store_ok_bb);
        if let (Some(out_val_slot), Some((val, _))) =
            (out_val_slot_opt, &success_value)
        {
            self.builder
                .build_store(out_val_slot, *val)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(join_bb);
        Ok(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: out_val_slot_opt,
            out_err_slot,
            success_ty: success_ty_opt,
            payload_ty,
        })
    }

    /// Allocate a `ParseError { kind, input }` in the current
    /// arena, populate, return pointer.
    ///
    /// v1.x polish (2026-05-20): converts a user-declared
    /// `type ParseError` that's missing the stdlib's expected
    /// `kind: String` / `input: String` fields from a hard
    /// runtime panic into a clean codegen-time diagnostic.
    /// Users hitting this either rename their type or use the
    /// `std::str::ParseError` path-rename for the stdlib's
    /// shape.
    ///
    /// Built outside the iteration arena when the `or` handling the error
    /// takes it out of the frame ([`Cx::error_payload`]).
    pub(crate) fn emit_parse_error_alloc(&mut self, input_str_ptr: BasicValueEnum<'ctx>, kind_tag: &str) -> Result<PointerValue<'ctx>, CodegenError> {
        self.error_payload(|cx| cx.emit_parse_error_alloc_in(input_str_ptr, kind_tag))
    }

    fn emit_parse_error_alloc_in(
        &mut self,
        input_str_ptr: BasicValueEnum<'ctx>,
        kind_tag: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let info = self
            .user_types
            .get("ParseError")
            .cloned()
            .ok_or_else(|| {
                CodegenError::Unsupported(
                    "ParseError type missing — `declare_builtin_types` \
                     should have injected it; sequencing bug?".to_string(),
                )
            })?;
        let size = info
            .struct_ty
            .size_of()
            .expect("ParseError has known size");
        let alloc_ptr = self.arena_alloc(size, "ParseError.alloc")?;

        let kind_ptr = self.global_string(kind_tag);
        let (kind_idx, _) = info.fields.get("kind").cloned().ok_or_else(|| {
            CodegenError::Unsupported(
                "user-declared `type ParseError` is missing the stdlib's \
                 expected `kind: String` field — std::str::parse_* fns need \
                 to allocate `ParseError { kind, input }` on failure. \
                 Either match the stdlib shape (`type ParseError { kind: \
                 String; input: String; }`), rename your type (e.g. \
                 `MyParseError`), or use the `std::str::ParseError` qualified \
                 path where you need the stdlib's"
                    .to_string(),
            )
        })?;
        let kind_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                alloc_ptr,
                kind_idx,
                "ParseError.kind.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(kind_field_ptr, kind_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let (input_idx, _) = info.fields.get("input").cloned().ok_or_else(|| {
            CodegenError::Unsupported(
                "user-declared `type ParseError` is missing the stdlib's \
                 expected `input: String` field — see the `kind` field \
                 diagnostic above for the fix options"
                    .to_string(),
            )
        })?;
        let input_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                alloc_ptr,
                input_idx,
                "ParseError.input.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(input_field_ptr, input_str_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        Ok(alloc_ptr)
    }

    /// 2026-06-04 — analog of `complete_parse_fallible_call` for the
    /// crypto surface (`std::crypto::ecdsa_p256_sign` flipped to
    /// `fallible(CryptoError)` in `or` context). The err payload is
    /// `CryptoError { kind, detail }`. Caller provides the kind tag
    /// (e.g. "ecdsa_p256_sign") and a `detail` String pointer naming
    /// what failed.
    pub(crate) fn complete_crypto_fallible_call(
        &mut self,
        is_err: IntValue<'ctx>,
        detail_str_ptr: BasicValueEnum<'ctx>,
        kind_tag: &str,
        success_value: Option<(BasicValueEnum<'ctx>, CodegenTy)>,
        label: &str,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        let payload_ty = CodegenTy::TypeRef("CryptoError".to_string());
        let out_err_slot = self.alloca_for(
            &payload_ty,
            &format!("{}.out_err.slot", label),
        )?;
        let (out_val_slot_opt, success_ty_opt) = match &success_value {
            Some((_, ty)) => (
                Some(self.alloca_for(
                    ty,
                    &format!("{}.out_val.slot", label),
                )?),
                Some(ty.clone()),
            ),
            None => (None, None),
        };

        let func = self
            .current_fn
            .expect("fallible-stdlib-path call inside fn body");
        let lazy_err_bb = self.context.append_basic_block(
            func,
            &format!("{}.lazy_err", label),
        );
        let store_ok_bb = self.context.append_basic_block(
            func,
            &format!("{}.store_ok", label),
        );
        let join_bb = self.context.append_basic_block(
            func,
            &format!("{}.join", label),
        );

        self.builder
            .build_conditional_branch(is_err, lazy_err_bb, store_ok_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // err path: build CryptoError, store in out_err_slot.
        self.builder.position_at_end(lazy_err_bb);
        let ce_ptr = self.emit_crypto_error_alloc(detail_str_ptr, kind_tag)?;
        self.builder
            .build_store(out_err_slot, ce_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // ok path: store the success value (if any).
        self.builder.position_at_end(store_ok_bb);
        if let (Some(out_val_slot), Some((val, _))) =
            (out_val_slot_opt, &success_value)
        {
            self.builder
                .build_store(out_val_slot, *val)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(join_bb);
        Ok(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: out_val_slot_opt,
            out_err_slot,
            success_ty: success_ty_opt,
            payload_ty,
        })
    }

    /// Allocate a `CryptoError { kind, detail }` in the current
    /// arena, populate, return pointer. Mirrors
    /// `emit_parse_error_alloc`; converts a user-declared
    /// `type CryptoError` missing the stdlib's expected `kind:
    /// String` / `detail: String` fields into a clean codegen-time
    /// diagnostic instead of a runtime panic.
    ///
    /// Built outside the iteration arena when the `or` handling the error
    /// takes it out of the frame ([`Cx::error_payload`]).
    pub(crate) fn emit_crypto_error_alloc(&mut self, detail_str_ptr: BasicValueEnum<'ctx>, kind_tag: &str) -> Result<PointerValue<'ctx>, CodegenError> {
        self.error_payload(|cx| cx.emit_crypto_error_alloc_in(detail_str_ptr, kind_tag))
    }

    fn emit_crypto_error_alloc_in(
        &mut self,
        detail_str_ptr: BasicValueEnum<'ctx>,
        kind_tag: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let info = self
            .user_types
            .get("CryptoError")
            .cloned()
            .ok_or_else(|| {
                CodegenError::Unsupported(
                    "CryptoError type missing — `declare_builtin_types` \
                     should have injected it; sequencing bug?".to_string(),
                )
            })?;
        let size = info
            .struct_ty
            .size_of()
            .expect("CryptoError has known size");
        let alloc_ptr = self.arena_alloc(size, "CryptoError.alloc")?;

        let kind_ptr = self.global_string(kind_tag);
        let (kind_idx, _) = info.fields.get("kind").cloned().ok_or_else(|| {
            CodegenError::Unsupported(
                "user-declared `type CryptoError` is missing the stdlib's \
                 expected `kind: String` field — std::crypto fns need to \
                 allocate `CryptoError { kind, detail }` on failure. Either \
                 match the stdlib shape (`type CryptoError { kind: String; \
                 detail: String; }`), rename your type (e.g. `MyCryptoError`), \
                 or use the `std::crypto::CryptoError` qualified path where you \
                 need the stdlib's"
                    .to_string(),
            )
        })?;
        let kind_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                alloc_ptr,
                kind_idx,
                "CryptoError.kind.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(kind_field_ptr, kind_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let (detail_idx, _) = info.fields.get("detail").cloned().ok_or_else(|| {
            CodegenError::Unsupported(
                "user-declared `type CryptoError` is missing the stdlib's \
                 expected `detail: String` field — see the `kind` field \
                 diagnostic above for the fix options"
                    .to_string(),
            )
        })?;
        let detail_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                alloc_ptr,
                detail_idx,
                "CryptoError.detail.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(detail_field_ptr, detail_str_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        Ok(alloc_ptr)
    }

    /// v1.x-FORM-2 PR6: lower the err branch of an `or raise`.
    /// Inside a fallible(E) fn: sret-copy the inner payload into
    /// the enclosing fn's err alloca, flip its path indicator to
    /// 1, branch to the enclosing exit. Otherwise (the implicit
    /// main locus's body or any non-fallible frame reachable
    /// from it): call `lotus_root_panic` and emit unreachable.
    /// Either way the err branch terminates — the caller's join
    /// block has only the ok branch as a predecessor.
    /// B3 / G6: `or fail X` shares the err-exit shape of
    /// `or raise` — only the source of the payload differs.
    /// Reject if the enclosing fn isn't fallible (the payload
    /// has no slot to land in), and reject if the payload type
    /// doesn't match the fn's declared error type.
    pub(crate) fn lower_or_fail(
        &mut self,
        payload: &Expr,
        call: &FallibleCallResult<'ctx>,
        scope: &Scope<'ctx>,
    ) -> Result<(), CodegenError> {
        let enclosing = self.current_user_fn_fallible.clone().ok_or_else(|| {
            CodegenError::Invalid(
                "`or fail X` outside a fallible(E) fn (use `or raise` \
                 if you want to propagate the inner call's payload, or \
                 `or <fallback>` to substitute a value)".into(),
            )
        })?;

        // Downstream handoff: `err` is bound in the payload the
        // same way the substitute RHS binds it — the inner call's
        // out_err_slot — so an inline translation
        // `src() or fail DstError { kind: err.kind }` reads the
        // incoming payload without a per-edge `wrap_x(err)` helper.
        let mut fail_scope = Scope {
            locals: scope.locals.clone(),
        };
        fail_scope.locals.insert(
            "err".to_string(),
            (call.out_err_slot, call.payload_ty.clone()),
        );
        let scope = &fail_scope;

        // m67-style rewrite: bare-name struct literals in fail
        // position resolve against the declared payload type,
        // matching the Stmt::Fail and lower_return shapes.
        let payload_ty = enclosing.payload_ty.clone();
        let rewritten;
        let e_to_lower: &Expr = match self.rewrite_generic_literal(payload, &payload_ty) {
            Some(r) => {
                rewritten = r;
                &rewritten
            }
            None => payload,
        };

        let (v, got_ty) = self.lower_expr(e_to_lower, scope)?;
        if got_ty != payload_ty {
            return Err(CodegenError::Unsupported(format!(
                "`or fail` payload type mismatch: enclosing fn declared \
                 fallible({}), got {}",
                payload_ty, got_ty
            )));
        }
        self.builder
            .build_store(enclosing.err_alloca, v)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let bool_t = self.context.bool_type();
        self.builder
            .build_store(enclosing.path_alloca, bool_t.const_int(1, false))
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let exit_bb = self
            .current_user_fn_exit_bb
            .expect("exit_bb set inside a fn body");
        self.builder
            .build_unconditional_branch(exit_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        Ok(())
    }

    pub(crate) fn lower_or_raise(
        &mut self,
        call: &FallibleCallResult<'ctx>,
        at: Span,
        scope: &Scope<'ctx>,
    ) -> Result<(), CodegenError> {
        // GH #1951 (item 2): an error the checker converted at this
        // `raise` (the word's span, or a fallible handler's for its
        // implicit one) is raised as the `or fail` the conversion stands
        // for: `or fail S::P(err)` for a member of the fn's set error type,
        // `or fail conv(err)` for a `@raise fn`.
        let conversion = self.current_body.and_then(|body| {
            let site = self.site(hale_types::typed_bodies::SiteKind::value(at));
            self.typed.raise_in(body, &site).cloned()
        });
        if let (Some(conversion), Some(_)) = (conversion, &self.current_user_fn_fallible) {
            use hale_types::typed_bodies::RaiseConversion;
            let err = Expr::Ident(Ident { name: "err".to_string(), span: at, id: NodeId::NONE });
            match conversion {
                RaiseConversion::Member(inj) => {
                    let enclosing = self.current_user_fn_fallible.clone().expect("checked above");
                    let info = self.user_enums.get(&inj.set).cloned().ok_or_else(|| {
                        CodegenError::UnsupportedAt(format!("the set `{}` has no declaration lowering knows", inj.set), at)
                    })?;
                    let idx = info.variants.iter().position(|v| v.name == inj.member).ok_or_else(|| {
                        CodegenError::UnsupportedAt(format!("the set `{}` has no member `{}`", inj.set, inj.member), at)
                    })?;
                    if info.variants[idx].field_tys.first() != Some(&call.payload_ty) {
                        return Err(CodegenError::UnsupportedAt(
                            format!(
                                "an error of {} raised into the set `{}` as its member `{}`, which holds {}",
                                call.payload_ty,
                                inj.set,
                                inj.member,
                                crate::codegen::ty_list(&info.variants[idx].field_tys)
                            ),
                            at,
                        ));
                    }
                    let llvm_err_ty = self.llvm_basic_type(&call.payload_ty);
                    let v = self
                        .builder
                        .build_load(llvm_err_ty, call.out_err_slot, "or.raise.member.load")
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let ptr = self.lower_enum_variant_alloc(&info, idx as u32, &[(v, call.payload_ty.clone())])?;
                    self.builder
                        .build_store(enclosing.err_alloca, ptr)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let bool_t = self.context.bool_type();
                    self.builder
                        .build_store(enclosing.path_alloca, bool_t.const_int(1, false))
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let exit_bb = self.current_user_fn_exit_bb.expect("exit_bb set inside a fn body");
                    self.builder
                        .build_unconditional_branch(exit_bb)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                }
                RaiseConversion::Convert(name) => {
                    let converted = Expr::Call {
                        callee: Box::new(Expr::Ident(Ident { name, span: at, id: NodeId::NONE })),
                        args: vec![err],
                        span: at,
                        id: NodeId::NONE,
                    };
                    self.lower_or_fail(&converted, call, scope)?;
                }
            }
            return Ok(());
        }
        match self.current_user_fn_fallible.clone() {
            Some(enclosing) => {
                if call.payload_ty != enclosing.payload_ty {
                    return Err(CodegenError::Invalid(format!(
                        "`or raise` payload type mismatch: inner is {}, \
                         enclosing fn declared fallible({})",
                        call.payload_ty, enclosing.payload_ty
                    )));
                }
                let llvm_err_ty = self.llvm_basic_type(&call.payload_ty);
                let v = self
                    .builder
                    .build_load(
                        llvm_err_ty,
                        call.out_err_slot,
                        "or.raise.payload.load",
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_store(enclosing.err_alloca, v)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let bool_t = self.context.bool_type();
                self.builder
                    .build_store(
                        enclosing.path_alloca,
                        bool_t.const_int(1, false),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let exit_bb = self
                    .current_user_fn_exit_bb
                    .expect("exit_bb set inside a fn body");
                self.builder
                    .build_unconditional_branch(exit_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            }
            None => {
                // Implicit-main-locus escape: value error past every
                // fallible frame → panic via the runtime fn. The
                // typename arg is the discriminator a future
                // routing-through-main-locus-on_failure extension
                // would key on; today the runtime fn just dprintf
                // + exit(1).
                let typename_ptr =
                    self.payload_typename_global(&call.payload_ty);
                let llvm_err_ty = self.llvm_basic_type(&call.payload_ty);
                let payload_size = llvm_err_ty
                    .size_of()
                    .expect("payload type has known size");
                let root_panic_fn = self
                    .module
                    .get_function("lotus_root_panic")
                    .expect("lotus_root_panic declared in declare_builtins");
                self.builder
                    .build_call(
                        root_panic_fn,
                        &[
                            call.out_err_slot.into(),
                            payload_size.into(),
                            typename_ptr.into(),
                        ],
                        "or.raise.root_panic",
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_unreachable()
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            }
        }
        Ok(())
    }

    /// v1.x-FORM-2 PR6 (PR5 finale): lower a fallible method call
    /// inside `Expr::Or` — `l.get(i) or ...` or `self.pop() or
    /// ...`. Resolves the receiver to a locus + self_ptr, then
    /// dispatches to `try_lower_form_vec_fallible_method` for
    /// the synthesized @form(vec) get/pop. User-declared
    /// fallible locus methods are not yet wired (see PR6 commit
    /// 1's note about declare_locus_struct).
    /// GH #1984: the field an element chain's cursor walks when its
    /// source was anchored on `.items` / `.entries`
    /// (`hale_syntax::chains::cursor_anchor`) and the receiver the
    /// desugar stripped it to is no form: a record's field, or a locus
    /// param, of the anchor's name. A form locus, or a locus that
    /// declares the accessor itself, keeps the pseudo-field reading.
    /// Returns the field read and the accessor to call on it: `get` for
    /// a collection, the chain's own for a form locus held in the field.
    fn chain_anchor_field(
        &self,
        receiver: &Expr,
        method_name: &str,
        args: &[Expr],
    ) -> Option<(Expr, &'static str)> {
        let anchor = hale_syntax::chains::cursor_anchor(args)?;
        let field_ty = match self.ty_required(receiver, "the checker's type of this chain's receiver")? {
            CodegenTy::TypeRef(n) => self.user_types.get(&n)?.fields.get(anchor)?.1.clone(),
            CodegenTy::LocusRef(n) => {
                let info = self.user_loci.get(&n)?;
                let declares = self.locus_declaration(&n).is_some_and(|d| {
                    d.members.iter().any(|m| matches!(m, LocusMember::Fn(fd) if fd.name.name == method_name))
                });
                if declares || info.capacity_slots.iter().any(|s| s.form.is_some()) {
                    return None;
                }
                info.fields.get(anchor)?.1.clone()
            }
            _ => return None,
        };
        let accessor = match field_ty {
            CodegenTy::Bounded(..) | CodegenTy::Array(..) => "get",
            CodegenTy::LocusRef(_) if method_name == "entry_at" => "entry_at",
            CodegenTy::LocusRef(_) => "get",
            _ => return None,
        };
        let span = receiver.span();
        Some((
            Expr::Field {
                receiver: Box::new(receiver.clone()),
                name: Ident { name: anchor.to_string(), span, id: NodeId::NONE },
                span,
            },
            accessor,
        ))
    }

    pub(crate) fn lower_fallible_method_call(
        &mut self,
        receiver: &Expr,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        // GH #1984: an element chain anchored on `.items` / `.entries`
        // over a receiver that is no form but has a real field of that
        // name walks the field, as the checker typed it.
        if let Some((field, accessor)) = self.chain_anchor_field(receiver, method_name, args) {
            return self.lower_fallible_method_call(&field, accessor, args, scope);
        }
        // `src.get(i)` where src is a type-level collection (a fixed
        // array or a `bounded[T; N]`) rather than a form locus. This
        // is what the element-chain desugar emits, and it is checked
        // before the locus resolution below because these receivers
        // have no locus to resolve to — they used to fall straight
        // into "fallible method call on non-locus value".
        if let Some(result) =
            self.try_lower_collection_get(receiver, method_name, args, scope)?
        {
            return Ok(result);
        }
        let (info, self_ptr, locus_name) =
            if matches!(receiver, Expr::KwSelf(_)) {
                let cs = self.current_self.as_ref().cloned().ok_or_else(
                    || {
                        CodegenError::Unsupported(
                            "`self.{method}` fallible call outside a locus \
                             method"
                                .into(),
                        )
                    },
                )?;
                let info = self
                    .user_loci
                    .get(&cs.locus_name)
                    .cloned()
                    .expect("current_self points to a declared locus");
                let locus_name = cs.locus_name.clone();
                (info, cs.self_ptr, locus_name)
            } else {
                let (recv_val, recv_ty) =
                    self.lower_expr(receiver, scope)?;
                // GH #732: a fallible method called through an
                // interface dispatches through its vtable slot.
                if let CodegenTy::Interface(iface_name) = &recv_ty {
                    // GH #1566: the backstop on the locus behind it
                    self.emit_iface_cross_pool_check(recv_val.into_pointer_value(), iface_name, method_name, receiver, scope)?;
                    return self.lower_iface_fallible_method_call(
                        recv_val.into_pointer_value(),
                        iface_name,
                        method_name,
                        args,
                        scope,
                    );
                }
                let locus_name = match recv_ty {
                    CodegenTy::LocusRef(n) => n,
                    other => {
                        return Err(CodegenError::Unsupported(format!(
                            "fallible method call on non-locus value of \
                             type {}",
                            other
                        )));
                    }
                };
                let info = self
                    .user_loci
                    .get(&locus_name)
                    .cloned()
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "fallible method call: unknown locus `{}`",
                            locus_name
                        ))
                    })?;
                // GH #1566: F.31's runtime backstop
                let what = format!("method call `{}.{}`", locus_name.rsplit("__").next().unwrap_or(&locus_name), method_name);
                self.emit_cross_pool_check(recv_val.into_pointer_value(), Some(receiver), &locus_name.clone(), &what, receiver.span(), scope)?;
                self.emit_stdlib_call_site(&locus_name, receiver.span())?;
                (info, recv_val.into_pointer_value(), locus_name)
            };

        // BCE: the receiver's canonical vec key — `Local(name)` for a
        // local vec instance (`v.get(i)`, the common `@form(vec)`
        // shape), `SelfLocus` for `self.get(i)`, or `SelfField(f)` for
        // `self.data.get(i)`. Matched against the enclosing-loop
        // registry in the vec `.get` arm; `None` for deeper receiver
        // shapes, which never BCE.
        let recv_bce_key = bce_receiver_key(receiver);
        if let Some(result) = self
            .try_lower_form_vec_fallible_method(
                &info,
                self_ptr,
                &locus_name,
                method_name,
                args,
                scope,
                recv_bce_key,
            )?
        {
            return Ok(result);
        }
        if let Some(result) = self
            .try_lower_form_hashmap_fallible_method(
                &info,
                self_ptr,
                &locus_name,
                method_name,
                args,
                scope,
            )?
        {
            return Ok(result);
        }
        if let Some(result) = self
            .try_lower_form_ring_buffer_fallible_method(
                &info,
                self_ptr,
                &locus_name,
                method_name,
                args,
                scope,
            )?
        {
            return Ok(result);
        }
        if let Some(result) = self
            .try_lower_form_lru_cache_fallible_method(
                &info,
                self_ptr,
                &locus_name,
                method_name,
                args,
                scope,
            )?
        {
            return Ok(result);
        }
        // Open-question #24 MVP (2026-05-25): user-declared
        // fallible locus member fns. The declare-time path
        // emitted the LLVM fn with the fallible ABI (i1 ret +
        // sret slots); we look it up here, build the call with
        // the same shape, and return a FallibleCallResult so
        // the surrounding `or` machinery dispatches the same
        // way it does for free-fn fallibles.
        if let Some(result) = self.try_lower_user_locus_fallible_method(
            &info,
            self_ptr,
            &locus_name,
            method_name,
            args,
            scope,
        )? {
            return Ok(result);
        }
        // An interface `accept` / `release` monomorph: the checker typed
        // the child as the interface, whose method is fallible, and the
        // concrete method is infallible (conformance admits it). The call
        // keeps the interface's contract: a direct call that always takes
        // the success path, the adapter an interface's vtable slot holds
        // in front of the same method.
        if let Some(result) = self.try_lower_known_success_iface_call(
            self_ptr,
            &info,
            &locus_name,
            method_name,
            args,
            scope,
        )? {
            return Ok(result);
        }
        Err(CodegenError::Unsupported(format!(
            "fallible method `{}.{}` — not a synthesized @form(vec) \
             get/pop, @form(hashmap) get/remove/key_at/entry_at, \
             @form(ring_buffer) pop, or a user-declared `fn` member \
             with `fallible(E)`",
            locus_name, method_name
        )))
    }

    /// Allocate an `IoError` struct in the current arena and
    /// populate its three fields (kind / errno / path). Used by
    /// every fallible stdlib I/O wrapper (`std::io::fs::*`,
    /// `std::io::tcp::*`). The errno is fetched via the runtime
    /// helper `lotus_get_errno` and the kind tag via
    /// `lotus_io_error_kind(errno)` — both immediately after the
    /// failing primitive call (POSIX errno is sticky until the
    /// next syscall sets it).
    ///
    /// Built outside the iteration arena when the `or` handling the error
    /// takes it out of the frame ([`Cx::error_payload`]).
    pub(crate) fn emit_io_error_alloc(&mut self, path_str_ptr: BasicValueEnum<'ctx>) -> Result<PointerValue<'ctx>, CodegenError> {
        self.error_payload(|cx| cx.emit_io_error_alloc_in(path_str_ptr))
    }

    fn emit_io_error_alloc_in(
        &mut self,
        path_str_ptr: BasicValueEnum<'ctx>,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let info = self
            .user_types
            .get("IoError")
            .cloned()
            .expect("IoError injected by hale-types resolver");
        let size = info
            .struct_ty
            .size_of()
            .expect("IoError has known size");
        let alloc_ptr = self.arena_alloc(size, "IoError.alloc")?;

        // Fetch errno + kind from the runtime.
        let get_errno_fn = self
            .module
            .get_function("lotus_get_errno")
            .expect("lotus_get_errno declared");
        let errno_i32 = self
            .builder
            .build_call(get_errno_fn, &[], "ioerr.errno.i32")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("lotus_get_errno returns i32")
            .into_int_value();
        let i64_t = self.context.i64_type();
        let errno_i64 = self
            .builder
            .build_int_s_extend(errno_i32, i64_t, "ioerr.errno.i64")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let kind_fn = self
            .module
            .get_function("lotus_io_error_kind")
            .expect("lotus_io_error_kind declared");
        let kind_ptr = self
            .builder
            .build_call(kind_fn, &[errno_i32.into()], "ioerr.kind.ptr")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("lotus_io_error_kind returns ptr");

        // Store fields. Order matches the `IoError` row of `hale_types::builtin_types`:
        // kind (0), errno (1), path (2), detail (3).
        let (kind_idx, _) = info
            .fields
            .get("kind")
            .cloned()
            .expect("IoError.kind field");
        let kind_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                alloc_ptr,
                kind_idx,
                "IoError.kind.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(kind_field_ptr, kind_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let (errno_idx, _) = info
            .fields
            .get("errno")
            .cloned()
            .expect("IoError.errno field");
        let errno_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                alloc_ptr,
                errno_idx,
                "IoError.errno.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(errno_field_ptr, errno_i64)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let (path_idx, _) = info
            .fields
            .get("path")
            .cloned()
            .expect("IoError.path field");
        let path_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                alloc_ptr,
                path_idx,
                "IoError.path.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(path_field_ptr, path_str_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // detail: the platform's message for the errno, copied into the
        // arena. A user's own `type IoError` (the shadow rule holds it to
        // the row's fields) has the field too.
        if let Some((detail_idx, _)) = info.fields.get("detail").cloned() {
            let arena_ptr = self.current_arena_ptr()?;
            let detail_fn = self
                .module
                .get_function("lotus_io_error_detail")
                .expect("lotus_io_error_detail declared");
            let detail_ptr = self
                .builder
                .build_call(detail_fn, &[arena_ptr.into(), errno_i64.into()], "ioerr.detail.ptr")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                .try_as_basic_value()
                .left()
                .expect("lotus_io_error_detail returns ptr");
            let detail_field_ptr = self
                .builder
                .build_struct_gep(info.struct_ty, alloc_ptr, detail_idx, "IoError.detail.ptr")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            self.builder
                .build_store(detail_field_ptr, detail_ptr)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }

        Ok(alloc_ptr)
    }

    /// v1.x-FORM-2 PR6: lower `fail <expr>;` inside a fallible(E)
    /// fn. Symmetric to `return e;` but writes the payload into
    /// the local err stage + flips the path indicator to i1 1,
    /// then branches to the unified fn.exit block. The fail
    /// branch of the epilogue deep-copies the payload into the
    /// caller-provided out_err sret slot.
    pub(crate) fn lower_fail(
        &mut self,
        value: &Expr,
        scope: &Scope<'ctx>,
    ) -> Result<BlockEnd, CodegenError> {
        let fallible = self
            .current_user_fn_fallible
            .clone()
            .ok_or_else(|| {
                CodegenError::Unsupported(
                    "`fail` outside a fallible(E) fn".into(),
                )
            })?;
        let exit_bb = self.current_user_fn_exit_bb.ok_or_else(|| {
            CodegenError::Unsupported(
                "`fail` outside a free-fn body".into(),
            )
        })?;

        // m67-style rewrite: a bare-name struct literal in fail
        // position resolves against the declared payload type, so
        // `fail Foo { ... }` lowers as `fail Foo_T_U { ... }` when
        // the payload is `Foo<T, U>`. Mirrors the lower_return shape.
        let rewritten;
        let payload_ty = fallible.payload_ty.clone();
        let e_to_lower: &Expr = match self.rewrite_generic_literal(value, &payload_ty) {
            Some(r) => {
                rewritten = r;
                &rewritten
            }
            None => value,
        };

        let (v, got_ty) = self.lower_expr(e_to_lower, scope)?;
        if got_ty != payload_ty {
            return Err(CodegenError::Unsupported(format!(
                "`fail` payload type mismatch: fallible declared {}, \
                 got {}",
                payload_ty, got_ty
            )));
        }

        self.builder
            .build_store(fallible.err_alloca, v)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let bool_t = self.context.bool_type();
        self.builder
            .build_store(fallible.path_alloca, bool_t.const_int(1, false))
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder
            .build_unconditional_branch(exit_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        Ok(BlockEnd::Terminated)
    }

}
