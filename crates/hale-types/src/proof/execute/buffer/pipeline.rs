//! Sequential two-stage fixed-array pipelines (`stage1(...); stage2(...);`).
//! Pre-state reference bindings execute before the first stage write so their
//! reads coincide with `m0` without extra aliasing assumptions on outer inputs.
use super::*;
use crate::typed_bodies::TypedBodies;
use hale_model::proof::{
    Buffer, BufferPipeline, DeviceCall, PipelineReadSource, PipelineStage1, WordStore,
};

fn ordinary_fn(f: &FnDecl) -> bool {
    f.ffi.is_none()
        && f.fallible.is_none()
        && f.rpc.is_none()
        && f.decorators.is_empty()
        && f.generics.is_empty()
        && matches!(f.ret, Some(TypeExpr::Primitive(PrimType::Int, _)))
        && f.params.iter().all(|p| p.default.is_none())
}

fn call_stmt(stmt: &Stmt) -> Option<(Option<&str>, &Expr, &[Expr], hale_syntax::ast::NodeId)> {
    match stmt {
        Stmt::Expr(Expr::Call {
            callee, args, id, ..
        }) => Some((None, callee, args, *id)),
        Stmt::Let {
            is_mut: false,
            name,
            ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
            value: Expr::Call {
                callee, args, id, ..
            },
            ..
        } => Some((Some(name.name.as_str()), callee, args, *id)),
        _ => None,
    }
}

fn outer_port_arg(
    f: &FnDecl,
    outer_widths: &[Option<usize>],
    scope: &Scope,
    arg: &Expr,
    expected_width: Option<usize>,
) -> Option<usize> {
    let Expr::Ident(id) = arg else {
        return None;
    };
    let port = f.params.iter().position(|p| p.name.name == id.name)?;
    // If a scalar local binding shadowed an array parameter name, reject.
    if expected_width.is_some() && scope.contains_key(&id.name) {
        return None;
    }
    if expected_width.is_none() && scope.get(&id.name) != Some(&Term::Arg(port)) {
        // Check against the actual scalar slot assigned at entry.
        return None;
    }
    (outer_widths[port] == expected_width).then_some(port)
}

impl Evaluator<'_> {
    pub(in crate::proof) fn pipeline(
        &mut self,
        f: &FnDecl,
        devices: &BTreeMap<String, DeviceCall>,
        buffers: &BTreeMap<String, std::result::Result<Buffer, &'static str>>,
        typed: &TypedBodies,
    ) -> Option<BufferPipeline> {
        if !ordinary_fn(f) || f.body.tail.is_some() || self.stack.contains(&f.name.name) {
            return None;
        }
        let outer_widths = f
            .params
            .iter()
            .map(|p| width(&p.ty))
            .collect::<Result<Vec<_>>>()
            .ok()?;
        let mut accesses = Accesses {
            widths: outer_widths.clone(),
            ..Default::default()
        };
        let mut entry_scalar_slots = BTreeMap::new();
        let mut scope = Scope::new();
        for (i, p) in f.params.iter().enumerate() {
            let key = p.name.name.clone();
            if outer_widths[i].is_some() {
                accesses.ports.insert(key, i);
            } else {
                let slot_term = accesses.slot(i, None);
                entry_scalar_slots.insert(i, slot_term.clone());
                scope.insert(key, slot_term);
            }
        }

        // Locate the Stage-1 call: the first statement that calls a resolved multi-word
        // buffer routine or external `DeviceCall` wrapper. Preceding statements must be
        // pure `let` bindings over `m0` (zero stores!).
        let stmts = &f.body.stmts;
        let mut stage1_idx = None;
        for (idx, stmt) in stmts.iter().enumerate() {
            if let Some((_, callee, _, site_id)) = call_stmt(stmt) {
                if let Ok(decl) = self.direct(site_id, callee, &scope) {
                    if program::check_target(site_id, decl.id, typed).is_ok() {
                        let is_stage1_buf = buffers
                            .get(&decl.name.name)
                            .and_then(|r| r.as_ref().ok())
                            .and_then(|b| b.assignment.as_ref())
                            .is_some_and(|u| u.stores.len() >= 2);
                        let is_stage1_dev = devices.get(&decl.name.name).is_some_and(|d| {
                            buffers
                                .get(&d.fallback)
                                .and_then(|r| r.as_ref().ok())
                                .and_then(|b| b.assignment.as_ref())
                                .is_some_and(|u| u.stores.len() >= 2)
                        });
                        if is_stage1_buf || is_stage1_dev {
                            stage1_idx = Some(idx);
                            break;
                        }
                    }
                }
            }
            // Must be an immutable `let` binding before we know `stage1_idx`?
            //Wait: `scope` grows as we evaluate pure pre-stage `let` bindings!
            let Stmt::Let {
                is_mut: false,
                name,
                value,
                ..
            } = stmt
            else {
                return None;
            };
            if f.params.iter().any(|p| p.name.name == name.name) {
                return None;
            }
            self.remaining = WORK;
            self.accesses = Some(accesses);
            let val = self.word(value, &scope, DEPTH).ok()?;
            accesses = self.accesses.take().unwrap();
            if accesses.write.is_some() {
                return None;
            }
            scope.insert(name.name.clone(), val);
        }

        let s1_stmt_idx = stage1_idx?;
        if s1_stmt_idx + 2 >= stmts.len() {
            return None;
        }

        // Parse Stage 1 at `s1_stmt_idx` and Stage 2 immediately at `s1_stmt_idx + 1`.
        let (s1_bind, c1, args1, id1) = call_stmt(&stmts[s1_stmt_idx])?;
        let fn1 = self.direct(id1, c1, &scope).ok()?;
        program::check_target(id1, fn1.id, typed).ok()?;

        let map_arg =
            |arg: &Expr, expected_width: Option<usize>, cur_scope: &Scope| -> Option<usize> {
                let Expr::Ident(id) = arg else {
                    return None;
                };
                let port = f.params.iter().position(|p| p.name.name == id.name)?;
                if outer_widths[port] != expected_width {
                    return None;
                }
                if expected_width.is_some() {
                    if cur_scope.contains_key(&id.name) {
                        return None;
                    }
                } else if cur_scope.get(&id.name) != entry_scalar_slots.get(&port) {
                    return None;
                }
                Some(port)
            };
        let _ = outer_port_arg;

        let (stage1, s1_buf, ports1) = if let Some(dev1) = devices.get(&fn1.name.name) {
            let b1 = buffers.get(&dev1.fallback)?.as_ref().ok()?;
            if b1.assignment.as_ref()?.stores.len() < 2
                || args1.len() != dev1.handle + 1
                || b1.widths.len() != dev1.handle
            {
                return None;
            }
            let mut p1 = Vec::with_capacity(dev1.handle);
            for (arg, expected) in args1[..dev1.handle].iter().zip(&b1.widths) {
                p1.push(map_arg(arg, *expected, &scope)?);
            }
            let handle_port = map_arg(&args1[dev1.handle], None, &scope)?;
            (
                PipelineStage1::Accelerated {
                    wrapper: fn1.name.name.clone(),
                    external: dev1.external.clone(),
                    fallback: dev1.fallback.clone(),
                    handle_port,
                    success: dev1.success,
                },
                b1,
                p1,
            )
        } else {
            let b1 = buffers.get(&fn1.name.name)?.as_ref().ok()?;
            if b1.assignment.as_ref()?.stores.len() < 2 || args1.len() != b1.widths.len() {
                return None;
            }
            let mut p1 = Vec::with_capacity(b1.widths.len());
            for (arg, expected) in args1.iter().zip(&b1.widths) {
                p1.push(map_arg(arg, *expected, &scope)?);
            }
            (PipelineStage1::Direct(fn1.name.name.clone()), b1, p1)
        };

        let u1 = s1_buf.assignment.as_ref()?;
        let mid_port = *ports1.get(u1.port)?;
        // No other Stage-1 port may alias `mid_port` in `ports1`.
        for (q, &p) in ports1.iter().enumerate() {
            if q != u1.port && p == mid_port {
                return None;
            }
        }
        // Pre-stage `let` bindings must not have read `mid_port`? Wait: reading `mid_port` in
        // `m0` would be fine, except `mid_port` is scratch output; reject reading `mid_port`
        // or `out_port` before stages so `outerShape` inputs are strictly read-only inputs!
        if let Some(bind_name) = s1_bind {
            if f.params.iter().any(|p| p.name.name == bind_name) {
                return None;
            }
            // Only `Direct` Stage 1 has a deterministic model return value; for `Accelerated`
            // Stage 1, forbid binding & returning the nondeterministic status if unused, or
            // only allow unused `Stmt::Expr` for `Accelerated` so `expanded` is well-defined!
            match &stage1 {
                PipelineStage1::Direct(_) => {}
                PipelineStage1::Accelerated { .. } => return None,
            }
        }

        let (s2_bind, c2, args2, id2) = call_stmt(&stmts[s1_stmt_idx + 1])?;
        let fn2 = self.direct(id2, c2, &scope).ok()?;
        program::check_target(id2, fn2.id, typed).ok()?;
        let s2_buf = buffers.get(&fn2.name.name)?.as_ref().ok()?;
        let u2 = s2_buf.assignment.as_ref()?;
        if u2.stores.len() < 2 || args2.len() != s2_buf.widths.len() {
            return None;
        }
        let mut ports2 = Vec::with_capacity(s2_buf.widths.len());
        for (arg, expected) in args2.iter().zip(&s2_buf.widths) {
            ports2.push(map_arg(arg, *expected, &scope)?);
        }
        let out_port = *ports2.get(u2.port)?;
        if mid_port == out_port {
            return None;
        }
        for (q, &p) in ports2.iter().enumerate() {
            if q != u2.port && p == out_port {
                return None;
            }
        }
        // Pre-stage `let` reads must not touch `mid_port` or `out_port`.
        if accesses
            .reads
            .iter()
            .any(|(p, _)| *p == mid_port || *p == out_port)
        {
            return None;
        }

        // Map Stage-1 reads into `accesses.reads`.
        let mut map1 = Vec::with_capacity(s1_buf.reads.len());
        for &(q1, idx1) in &s1_buf.reads {
            let outer_p = *ports1.get(q1)?;
            if outer_p == mid_port || outer_p == out_port {
                return None;
            }
            let Term::Arg(slot) = accesses.slot(outer_p, idx1) else {
                unreachable!()
            };
            map1.push(slot);
        }

        if let Some(bind_name) = s1_bind {
            let s1_val = s1_buf
                .value
                .bind(&mut |i| Ok::<_, ()>(Term::Arg(*map1.get(*i).ok_or(())?)))
                .ok()?;
            scope.insert(bind_name.to_owned(), s1_val);
        }

        // Map Stage-1 store indices and lift Stage-1 store expressions into outer slots.
        let mut s1_store_indices = Vec::with_capacity(u1.stores.len());
        let mut s1_lifted_values = Vec::with_capacity(u1.stores.len());
        for cell1 in &u1.stores {
            cell1.index.bind(&mut |_| Err::<Term, ()>(())).ok()?;
            let idx_val = cell1.index.eval(&|_| unreachable!("closed index"));
            let idx_usize = usize::try_from(idx_val).ok()?;
            let lifted = cell1
                .value
                .bind(&mut |i| Ok::<_, ()>(Term::Arg(*map1.get(*i).ok_or(())?)))
                .ok()?;
            s1_store_indices.push(idx_usize);
            s1_lifted_values.push(lifted);
        }

        // Map Stage-2 reads: either from `mid_port` (resolved to a Stage-1 store slot)
        // or from an outer port `!= mid_port && != out_port`.
        let mut src2 = Vec::with_capacity(s2_buf.reads.len());
        let mut s2_read_terms = Vec::with_capacity(s2_buf.reads.len());
        for &(q2, idx2) in &s2_buf.reads {
            let outer_p = *ports2.get(q2)?;
            if outer_p == out_port {
                return None;
            }
            if outer_p == mid_port {
                let j = idx2?;
                let st = s1_store_indices.iter().position(|&k| k == j)?;
                src2.push(PipelineReadSource::Stage1(st));
                s2_read_terms.push(s1_lifted_values[st].clone());
            } else {
                let Term::Arg(slot) = accesses.slot(outer_p, idx2) else {
                    unreachable!()
                };
                src2.push(PipelineReadSource::Outer(slot));
                s2_read_terms.push(Term::Arg(slot));
            }
        }

        // Compose Stage-2 stores over `outerShape` (`accesses.reads`).
        let mut composed_stores = Vec::with_capacity(u2.stores.len());
        for cell2 in &u2.stores {
            cell2.index.bind(&mut |_| Err::<Term, ()>(())).ok()?;
            let idx_val = cell2.index.eval(&|_| unreachable!("closed index"));
            let _ = usize::try_from(idx_val).ok()?;
            let composed_val = cell2
                .value
                .bind(&mut |k| Ok::<_, ()>(s2_read_terms.get(*k).ok_or(())?.clone()))
                .ok()?;
            composed_stores.push(WordStore {
                index: cell2.index.clone(),
                value: composed_val,
                readback: Vec::new(),
            });
        }

        if let Some(bind_name) = s2_bind {
            if f.params.iter().any(|p| p.name.name == bind_name) {
                return None;
            }
            let s2_val = s2_buf
                .value
                .bind(&mut |k| Ok::<_, ()>(s2_read_terms.get(*k).ok_or(())?.clone()))
                .ok()?;
            scope.insert(bind_name.to_owned(), s2_val);
        }

        // Set `accesses.write` to Stage-2's output stores on `out_port`!
        // Now `Accesses::load` automatically:
        // 1. Allows reading written elements `out[j]` (returning `Term::Arg(reads.len() + slot)`),
        // 2. Rejects any post-store read of ANY other array port (soundness under aliasing!),
        // 3. Rejects any further store to another array port!
        let n_reads_before_tail = accesses.reads.len();
        let mut pending_stores = Vec::with_capacity(composed_stores.len());
        for cell2 in &composed_stores {
            let j = usize::try_from(cell2.index.eval(&|_| unreachable!())).ok()?;
            pending_stores.push((j, cell2.clone()));
        }
        accesses.write = Some(Pending {
            port: out_port,
            stores: pending_stores,
        });

        // Evaluate the post-Stage-2 suffix statements (`stmts[s1_stmt_idx + 2..]`),
        // ending with `return <expr>;`.
        let tail_stmts = &stmts[(s1_stmt_idx + 2)..];
        let (last_stmt, mid_lets) = tail_stmts.split_last()?;
        self.remaining = WORK;
        self.accesses = Some(accesses);
        for stmt in mid_lets {
            let Stmt::Let {
                is_mut: false,
                name,
                value,
                ..
            } = stmt
            else {
                self.accesses = None;
                return None;
            };
            if f.params.iter().any(|p| p.name.name == name.name) {
                self.accesses = None;
                return None;
            }
            let prev_store_count = self
                .accesses
                .as_ref()
                .unwrap()
                .write
                .as_ref()
                .unwrap()
                .stores
                .len();
            let Some(val) = self.word(value, &scope, DEPTH).ok() else {
                self.accesses = None;
                return None;
            };
            if self
                .accesses
                .as_ref()
                .unwrap()
                .write
                .as_ref()
                .unwrap()
                .stores
                .len()
                != prev_store_count
            {
                self.accesses = None;
                return None;
            }
            scope.insert(name.name.clone(), val);
        }

        let Stmt::Return(Some(ret_expr), _) = last_stmt else {
            self.accesses = None;
            return None;
        };
        let expected_stores = composed_stores.len();
        let Some(result) = self.word(ret_expr, &scope, DEPTH).ok() else {
            self.accesses = None;
            return None;
        };
        let final_accesses = self.accesses.take().unwrap();
        let final_write = final_accesses.write?;
        if final_accesses.reads.len() != n_reads_before_tail
            || final_write.port != out_port
            || final_write.stores.len() != expected_stores
        {
            return None;
        }
        let updated_stores: Vec<WordStore> =
            final_write.stores.into_iter().map(|(_, c)| c).collect();
        let expanded = result
            .bind(&mut |i| {
                if let Some(slot) = i.checked_sub(n_reads_before_tail) {
                    Ok::<_, ()>(updated_stores.get(slot).ok_or(())?.value.clone())
                } else {
                    Ok(Term::Arg(*i))
                }
            })
            .ok()?;

        Some(BufferPipeline {
            widths: final_accesses.widths,
            reads: final_accesses.reads,
            loads: final_accesses.loads,
            stage1,
            ports1,
            stage2: fn2.name.name.clone(),
            ports2,
            mid_port,
            out_port,
            map1,
            src2,
            composed_stores: updated_stores,
            result,
            expanded,
        })
    }
}
