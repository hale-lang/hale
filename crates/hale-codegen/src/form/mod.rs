//! `@form(...)` synthesized-method dispatchers: per-form method
//! call lowering for vec / hashmap / ring_buffer. Round 7b of the
//! codegen model-org refactor — corresponds to what the original
//! plan called Round 2 (form/) before that scope got absorbed into
//! Round 4's locus/instantiation.rs (where slot allocation lives).
//!
//! Lifted as inherent `impl<'ctx, 'p> Cx<'ctx, 'p>` blocks — call
//! sites need no `use` import.

pub(crate) mod bounded;

use crate::codegen::SyncMode;
use hale_syntax::ast::Expr;
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::AddressSpace;

/// Does this cell type tree contain any heap-pointer leaf (a String,
/// Bytes, or a field pointing at a block of its own)? The cell single-owner
/// machinery — the stack snapshot before the anchor walk and the
/// owned-clone variants during it — exists solely to keep heap
/// pointers un-aliased; a cell of pure scalars has nothing to
/// protect, and emitting the snapshot anyway serializes the hot set
/// loop through a store-to-load round trip (measured +30% on the
/// Int-keyed 1M-insert microbench — the v0.11.12/13 regression the
/// stale v0.11.3 baselines were hiding). Conservative: any type this
/// doesn't positively recognize as scalar counts as heap-bearing, so
/// new variants fail SAFE (keep the snapshot).
///
/// A field of record type is a pointer to a block of its own, so it
/// is a heap leaf whatever the record holds. It used to count only if
/// the record carried a String or Bytes, so a cell with a nested
/// record of scalars skipped the walk and stored the pointer it was
/// handed — into the caller's method scratch, freed when the method
/// returned (a later `get` read the dead block).
pub(crate) fn cell_tree_has_heap_leaves(
    ty: &CodegenTy,
    user_types: &std::collections::BTreeMap<String, crate::codegen::TypeInfo<'_>>,
    depth: u32,
) -> bool {
    if depth > 8 {
        return true; // recursion guard: assume the worst
    }
    match ty {
        CodegenTy::Int
        | CodegenTy::U64 | CodegenTy::Narrow(_)
        | CodegenTy::Float
        | CodegenTy::Bool
        | CodegenTy::Duration
        | CodegenTy::Decimal(_)
        | CodegenTy::U256
        | CodegenTy::I256 => false,
        CodegenTy::TypeRef(name) if depth == 0 => match user_types.get(name) {
            Some(info) => info.fields.values().any(|(_, fty)| {
                cell_tree_has_heap_leaves(fty, user_types, depth + 1)
            }),
            None => true,
        },
        // String, Bytes, Time (pointer-repr'd), views, loci,
        // everything else: heap-bearing or unknown.
        _ => true,
    }
}

/// Lower a form-method value argument, building a struct LITERAL of
/// the cell type on the STACK instead of the arena (2026-08-03 —
/// same pattern `lower_send` has used for publish payloads since
/// m67). Sound because every consumer of the value copies out of it
/// before the statement ends: hashmap set / lru put / ring push /
/// vec push memcpy the bytes (and the heap-leaf walk clones what it
/// keeps), so the shell never escapes. Before this, EVERY
/// `m.set(Entry { ... })` in a hot loop bump-allocated the shell
/// into the enclosing scope's lifetime arena — 16 MB of dead shells
/// per million sets on the insert microbench, and the allocation
/// call itself on the hot path. Anything that is not a
/// single-segment literal of the exact cell type falls through to
/// the ordinary lowering.
fn lower_form_value_arg<'ctx>(
    cx: &mut Cx<'ctx, '_>,
    arg: &Expr,
    cell_name: &str,
    scope: &Scope<'ctx>,
) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
    if let Expr::Struct { path, inits, id: literal, .. } = arg {
        if path.segments.len() == 1
            && path.segments[0].name == cell_name
        {
            if let Some(info) = cx.user_types.get(cell_name).cloned() {
                let slot = cx.alloca_in_entry(
                    info.struct_ty.into(),
                    &format!("{}.cellarg", cell_name),
                )?;
                cx.populate_user_type_fields(
                    *literal,
                    cell_name, &info, inits, slot, scope,
                )?;
                return Ok((
                    slot.into(),
                    CodegenTy::TypeRef(cell_name.to_string()),
                ));
            }
        }
    }
    cx.lower_expr(arg, scope)
}

/// The retire descriptor's entry tags (`lotus_arena.c`, beside
/// `lotus_form_retire_replaced`): an entry's word is a slot's offset in
/// its block, or'd with these. The runtime's `LOTUS_RETIRE_OFF_MASK`
/// strips all four.
const LOTUS_RETIRE_OFF_BYTES: u32 = 1 << 30;
const LOTUS_RETIRE_OFF_NESTED: u32 = 1 << 29;
const LOTUS_RETIRE_OFF_ENUM: u32 = 1 << 28;
const LOTUS_RETIRE_OFF_BOUNDED: u32 = 1 << 27;

use crate::codegen::{
    BceVecKey, CapacitySlotLayout, CodegenError, CodegenTy, Cx,
    FallibleCallResult, LocusInfo, Scope, SlotForm, TypeInfo,
};

impl<'ctx, 'p> Cx<'ctx, 'p> {
    /// The copy a `@form(vec)` `set` or `push` stores: the element's own,
    /// down to its String and Bytes fields. A field whose block already
    /// lives in the vec's arena — the locus's own String param, another
    /// slot's — is copied too (the cell single-owner clone, as a
    /// hashmap cell's store does), not shared: the slot's retire frees
    /// what it holds when it is replaced or popped, which freed the
    /// param's block under it (`push(Row { id: self.a })`, then a `set`).
    /// A value from another arena, the common case, clones as before.
    pub(crate) fn emit_vec_cell_copy_ptr(
        &mut self,
        value: BasicValueEnum<'ctx>,
        elem_ty: &CodegenTy,
        dest_arena: PointerValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let prev = std::mem::replace(&mut self.cell_owned_clone, true);
        let res = self.emit_owned_store_copy_ptr(value, elem_ty, dest_arena);
        self.cell_owned_clone = prev;
        res
    }

    /// GH #577: what `get` hands back is OWNED. A vec slot holds a
    /// pointer to the element (a String's blob, a struct with its
    /// blobs), and `set` retires the replaced element; a `get` that
    /// returned that same pointer left the caller holding memory a
    /// later `set` freed — two items swapped through `get` and `set`
    /// segfaulted. So a heap-bearing element is deep-copied into the
    /// caller's current arena on read (the same clone-on-read a
    /// serialized hashmap does); scalars and locus refs pass through.
    pub(crate) fn emit_vec_get_owned(
        &mut self,
        loaded: BasicValueEnum<'ctx>,
        elem_ty: &CodegenTy,
        locus_name: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if !matches!(elem_ty, CodegenTy::String | CodegenTy::Bytes | CodegenTy::TypeRef(_)) {
            return Ok(loaded);
        }
        let dest = self.current_arena_ptr()?;
        let _ = locus_name;
        // always a copy: a child form's arena can be the caller's own,
        // and a same-arena pass-through would hand the slot's pointer back
        self.emit_owned_store_copy_ptr(loaded, elem_ty, dest)
    }

    /// The retire descriptor of a block of type `ty` (a record, a tuple,
    /// a fixed array's block): its size and the flat entries
    /// `emit_vec_retire` documents — a String field's offset, a Bytes
    /// field's tagged `LOTUS_RETIRE_OFF_BYTES`, and a field pointing at
    /// a block of its own tagged `LOTUS_RETIRE_OFF_NESTED`, followed by
    /// that block's size, its descriptor's length, and its descriptor.
    /// `None` for a type that is not such a block. Each slot is read as
    /// it is stored: a record field of a scalar fixed-array type inline
    /// (no entry), while an array in a tuple or in another array is a
    /// pointer to its own block (an entry with that block's size, and an
    /// empty descriptor for scalar elements). A field holding a
    /// payload-bearing enum points at the enum's storage block; its
    /// entry is tagged `LOTUS_RETIRE_OFF_NESTED | LOTUS_RETIRE_OFF_ENUM`
    /// and its descriptor is a variant table the walk indexes by the
    /// block's tag (the enum arm below). A unit-only enum is an inline
    /// `i32` tag and has no entry. Depth-capped, as a guard: a value type
    /// cannot contain itself.
    pub(crate) fn retire_desc_for(&self, ty: &CodegenTy, depth: u32) -> Option<(u64, Vec<u32>)> {
        if depth > 16 {
            return None;
        }
        // (offset, type, inline) of every slot of the block. A record
        // field of a scalar fixed-array type is laid out inline (its
        // `[N x T]` bytes are the field's own, `llvm_field_storage_type`);
        // a tuple element and an array element are always the value's
        // SSA representation, `llvm_basic_type` — for an array, a pointer
        // to its own block, whatever its element type.
        let (size, slots): (u64, Vec<(u64, CodegenTy, bool)>) = match ty {
            CodegenTy::TypeRef(tn) => {
                let ti = self.user_types.get(tn)?;
                let mut slots = Vec::new();
                for fname in &ti.field_order {
                    let Some((idx, fty)) = ti.fields.get(fname) else { continue };
                    if let Some(o) = self.target_data.offset_of_element(&ti.struct_ty, *idx) {
                        let inline = Self::array_inline_spec(fty).is_some();
                        slots.push((o, fty.clone(), inline));
                    }
                }
                (self.target_data.get_abi_size(&ti.struct_ty), slots)
            }
            CodegenTy::Tuple(elems) => {
                let st = self.llvm_tuple_storage_type(elems);
                let mut slots = Vec::new();
                for (i, ety) in elems.iter().enumerate() {
                    if let Some(o) = self.target_data.offset_of_element(&st, i as u32) {
                        slots.push((o, ety.clone(), false));
                    }
                }
                (self.target_data.get_abi_size(&st), slots)
            }
            // The block an array pointer points at: `[N x T]`, its slots
            // `T`'s SSA representation. A scalar element's block has no
            // slots to walk, but is a block of its own all the same.
            CodegenTy::Array(elem, n) => {
                let at = self.llvm_array_storage_type(elem, *n);
                let stride = self.target_data.get_abi_size(&self.llvm_basic_type(elem));
                ((self.target_data.get_abi_size(&at)), (0..*n).map(|i| (i * stride, (**elem).clone(), false)).collect())
            }
            // A payload-bearing enum's storage block, `{ i32 tag, [N x
            // i8] body }`: what it owns depends on the variant it holds,
            // so its descriptor is a variant table — the variant count,
            // then per variant (in tag order) its descriptor's length
            // and the descriptor over the block. Each variant's payload
            // fields sit in the body at the strides
            // `lower_enum_variant_alloc` stores them at, each its SSA
            // representation (an array a pointer to its own block).
            CodegenTy::Enum(name) => {
                let info = self.user_enums.get(name.as_str())?;
                if !info.has_payload {
                    return None;
                }
                let st = self.enum_storage_struct(info);
                let body = self.target_data.offset_of_element(&st, 1)?;
                let mut table = vec![info.variants.len() as u32];
                for v in &info.variants {
                    let mut off = body;
                    let mut slots = Vec::new();
                    for fty in &v.field_tys {
                        slots.push((off, fty.clone(), false));
                        off += crate::codegen::codegen_ty_size_bytes(self.context, fty);
                    }
                    let sub = self.retire_slots_desc(slots, depth);
                    table.push(sub.len() as u32);
                    table.extend(sub);
                }
                return Some((self.target_data.get_abi_size(&st), table));
            }
            _ => return None,
        };
        Some((size, self.retire_slots_desc(slots, depth)))
    }

    /// The retire descriptor a compound `self.<field> = value` store of
    /// type `ty` walks after the replace (`lotus_self_field_retire_replaced`),
    /// over the field's block: for a record, its fields that point at a
    /// block of their own (a nested record, a tuple, an out-of-line
    /// array, a payload enum — with everything under them), leaving out
    /// its top-level String and Bytes fields, which the per-field
    /// fixups retire; for a tuple or an out-of-line array, every slot;
    /// for a payload enum, its variant table
    /// (`lotus_self_field_retire_replaced_enum`). A record's
    /// `bounded[T; N]` field of Strings, Bytes or records is inline
    /// storage, not a block, but its live elements are the record's to
    /// retire: it has an entry too (`retire_slots_desc`), so a replaced
    /// value's elements no longer stay in the locus's arena.
    /// `None` when the store retires nothing beyond those fixups: a
    /// record of scalars, Strings and Bytes, or a type that is not such
    /// a block. A tuple or array of scalars answers `Some(vec![])`: it
    /// owns nothing nested, but its store still builds a fresh copy to
    /// retire.
    pub(crate) fn self_field_retire_desc(&self, ty: &CodegenTy) -> Option<Vec<u32>> {
        match ty {
            CodegenTy::TypeRef(tn) => {
                let ti = self.user_types.get(tn)?;
                let mut slots = Vec::new();
                for fname in &ti.field_order {
                    let Some((idx, fty)) = ti.fields.get(fname) else { continue };
                    if !self.record_field_owns_block(fty) && !self.bounded_field_owns_elems(fty) {
                        continue;
                    }
                    if let Some(o) = self.target_data.offset_of_element(&ti.struct_ty, *idx) {
                        slots.push((o, fty.clone(), false));
                    }
                }
                let desc = self.retire_slots_desc(slots, 0);
                (!desc.is_empty()).then_some(desc)
            }
            CodegenTy::Tuple(_) => self.retire_desc_for(ty, 0).map(|(_, d)| d),
            CodegenTy::Array(_, _) if Self::array_inline_spec(ty).is_none() => {
                self.retire_desc_for(ty, 0).map(|(_, d)| d)
            }
            // A payload enum's variant table (`retire_desc_for`), which
            // the enum entry of the runtime walk indexes by each value's
            // tag. A unit-only enum is an inline tag: `None`.
            CodegenTy::Enum(_) => self.retire_desc_for(ty, 0).map(|(_, d)| d),
            _ => None,
        }
    }

    /// The LLVM type of the block a compound locus field of type `ty`
    /// points at (a record's struct, a tuple's storage, an array's
    /// `[N x T]`): what `emit_self_field_inplace_assign` snapshots the
    /// replaced value into.
    pub(crate) fn self_field_block_type(
        &self,
        ty: &CodegenTy,
    ) -> Result<inkwell::types::BasicTypeEnum<'ctx>, CodegenError> {
        match ty {
            CodegenTy::TypeRef(tn) => self
                .user_types
                .get(tn)
                .map(|t| t.struct_ty.into())
                .ok_or_else(|| CodegenError::Unsupported(format!("unknown type `{}`", tn))),
            CodegenTy::Tuple(elems) => Ok(self.llvm_tuple_storage_type(elems).into()),
            CodegenTy::Array(elem, n) => Ok(self.llvm_array_storage_type(elem, *n).into()),
            CodegenTy::Enum(name) => self
                .user_enums
                .get(name.as_str())
                .map(|info| self.enum_storage_struct(info).into())
                .ok_or_else(|| CodegenError::Unsupported(format!("unknown enum `{}`", name))),
            other => Err(CodegenError::Unsupported(format!("no field block for {}", other))),
        }
    }

    /// The constant global holding `desc` (`self_field_retire_desc`),
    /// one per distinct descriptor: named by its words, so two field
    /// types with the same layout share it.
    pub(crate) fn self_field_retire_desc_global(
        &mut self,
        desc: &[u32],
    ) -> inkwell::values::GlobalValue<'ctx> {
        let words: Vec<String> = desc.iter().map(|w| format!("{:x}", w)).collect();
        let gname = format!("__self_field_retire_desc.{}", words.join("_"));
        if let Some(g) = self.module.get_global(&gname) {
            return g;
        }
        let i32_t = self.context.i32_type();
        let vals: Vec<_> = desc.iter().map(|o| i32_t.const_int(*o as u64, false)).collect();
        let arr = i32_t.const_array(&vals);
        let g = self.module.add_global(arr.get_type(), None, &gname);
        g.set_initializer(&arr);
        g.set_constant(true);
        g.set_linkage(inkwell::module::Linkage::Internal);
        g
    }

    /// Can a store into a locus field of type `ty` retire a block into
    /// the locus's arena — a String or Bytes field, a record carrying
    /// one or a nested block, a tuple or an out-of-line array, a
    /// `bounded` of pointer elements (or a record holding one)? Such a
    /// locus flushes its arena's pending retires at each method's
    /// activation boundary.
    pub(crate) fn self_field_type_retires(&self, ty: &CodegenTy) -> bool {
        match ty {
            CodegenTy::String | CodegenTy::Bytes => true,
            // `set` on the field's elements retires the one it replaces
            // (`emit_bounded_set_retire`).
            CodegenTy::Bounded(_, _) => self.bounded_field_owns_elems(ty),
            CodegenTy::TypeRef(tn) => {
                self.user_types.get(tn).is_some_and(|t| {
                    t.fields.values().any(|(_, f)| matches!(f, CodegenTy::String | CodegenTy::Bytes))
                }) || self.self_field_retire_desc(ty).is_some()
            }
            _ => self.self_field_retire_desc(ty).is_some(),
        }
    }

    /// The descriptor words over a block's `(offset, type, inline)`
    /// slots (`retire_desc_for`).
    pub(crate) fn retire_slots_desc(&self, slots: Vec<(u64, CodegenTy, bool)>, depth: u32) -> Vec<u32> {
        let mut desc = Vec::new();
        if depth > 16 {
            return desc;
        }
        for (off, fty, inline) in slots {
            let off = off as u32;
            match &fty {
                CodegenTy::String => desc.push(off),
                CodegenTy::Bytes => desc.push(off | LOTUS_RETIRE_OFF_BYTES),
                // An inline fixed array (a record field's) is the slot's
                // own bytes.
                CodegenTy::Array(_, _) if inline => {}
                // A bounded field is inline storage too, `{ i64 len,
                // [N x T] }` (`llvm_bounded_storage_type`), but its live
                // slots of a pointer element (a String, a Bytes, a
                // record) point at blocks the field owns: an entry
                // tagged `LOTUS_RETIRE_OFF_BOUNDED` at the storage,
                // followed by slot 0's offset within it, the capacity,
                // the slot stride, and one slot's descriptor (its length,
                // then the words), relative to the slot. The runtime
                // walks it over [0, len) only: slots past `len` may hold
                // stale pointers (`clear` leaves them).
                CodegenTy::Bounded(elem, cap) if self.bounded_elem_is_ptr(elem) => {
                    let st = self.llvm_bounded_storage_type(elem, *cap);
                    let Some(data_off) = self.target_data.offset_of_element(&st, 1) else { continue };
                    let stride = self.target_data.get_abi_size(&self.llvm_basic_type(elem));
                    let sub = self.retire_slots_desc(vec![(0, (**elem).clone(), false)], depth + 1);
                    if sub.is_empty() {
                        continue;
                    }
                    desc.push(off | LOTUS_RETIRE_OFF_BOUNDED);
                    desc.push(data_off as u32);
                    desc.push(*cap as u32);
                    desc.push(stride as u32);
                    desc.push(sub.len() as u32);
                    desc.extend(sub);
                }
                // A slot holding a pointer to a block of its own.
                CodegenTy::TypeRef(_) | CodegenTy::Tuple(_) | CodegenTy::Array(_, _) => {
                    if let Some((sub_size, sub)) = self.retire_desc_for(&fty, depth + 1) {
                        desc.push(off | LOTUS_RETIRE_OFF_NESTED);
                        desc.push(sub_size as u32);
                        desc.push(sub.len() as u32);
                        desc.extend(sub);
                    }
                }
                // A payload enum's block: its descriptor is the variant
                // table the walk picks from by the block's tag. A
                // unit-only enum is an inline i32 tag (`None` here).
                CodegenTy::Enum(_) => {
                    if let Some((sub_size, sub)) = self.retire_desc_for(&fty, depth + 1) {
                        desc.push(off | LOTUS_RETIRE_OFF_NESTED | LOTUS_RETIRE_OFF_ENUM);
                        desc.push(sub_size as u32);
                        desc.push(sub.len() as u32);
                        desc.extend(sub);
                    }
                }
                _ => {}
            }
        }
        desc
    }

    /// Does a `@form(hashmap)` cell with these fields own anything its
    /// retire descriptor reaches — a String or Bytes field, a field
    /// pointing at a block of its own (a nested record, a tuple, an
    /// out-of-line fixed array), or a `bounded` field whose elements are
    /// Strings, Bytes or records? Such a cell retires what it owned when
    /// it is replaced or removed, so a synced map's reads must copy it
    /// out (`lotus_hashmap_*_cloned`).
    pub(crate) fn hashmap_cell_owns_blocks(
        &self,
        fields: &std::collections::BTreeMap<String, (u32, CodegenTy)>,
    ) -> bool {
        fields.values().any(|(_, t)| {
            matches!(t, CodegenTy::String | CodegenTy::Bytes)
                || self.record_field_owns_block(t)
                || self.bounded_field_owns_elems(t)
        })
    }

    /// Does the locus `name` hold form cells whose nested blocks are
    /// retired from its own arena — a `@form(vec)` (`set` and `pop`
    /// free a replaced or removed element), or a `@form(hashmap)` that
    /// installs a retire descriptor (a record cell, under any
    /// discipline)? Such a locus's own field stores must not share a
    /// block with a cell (`emit_self_field_inplace_assign`).
    pub(crate) fn locus_retires_cell_blocks(&self, name: &str) -> bool {
        self.user_loci.get(name).is_some_and(|info| {
            info.capacity_slots.iter().any(|sl| match sl.form {
                Some(SlotForm::Vec) => true,
                // GH #2024: `pop` retires the cell it hands out.
                Some(SlotForm::RingBuffer) => matches!(
                    sl.elem_ty,
                    CodegenTy::String | CodegenTy::Bytes | CodegenTy::TypeRef(_)
                ),
                Some(SlotForm::LruCache) => matches!(sl.elem_ty, CodegenTy::TypeRef(_)),
                Some(SlotForm::Hashmap) => matches!(sl.elem_ty, CodegenTy::TypeRef(_)),
                _ => false,
            })
        })
    }

    /// Is a record field of type `fty` a pointer to a block the retire
    /// descriptor frees (a nested record, a tuple, a fixed array stored
    /// out of line)? A scalar fixed array is the field's own inline
    /// bytes, not a block (`array_inline_spec`), as `retire_desc_for`
    /// reads a record's slots.
    /// Is a record field of type `fty` a `bounded[T; N]` whose live
    /// elements point at blocks the record owns (a String, a Bytes, a
    /// record element)? Not a block itself — the storage is the field's
    /// own inline bytes, so `record_field_owns_block` answers false and
    /// nothing loads it as a pointer — but the retire descriptor walks
    /// its live slots (`retire_slots_desc`).
    pub(crate) fn bounded_field_owns_elems(&self, fty: &CodegenTy) -> bool {
        matches!(fty, CodegenTy::Bounded(elem, _) if self.bounded_elem_is_ptr(elem))
    }

    pub(crate) fn record_field_owns_block(&self, fty: &CodegenTy) -> bool {
        matches!(
            fty,
            CodegenTy::TypeRef(_) | CodegenTy::Tuple(_) | CodegenTy::Array(_, _) | CodegenTy::Enum(_)
        ) && Self::array_inline_spec(fty).is_none()
            && self.retire_desc_for(fty, 1).is_some()
    }

    /// The retire arguments of a `@form(vec)` element type, as
    /// `lotus_form_retire_replaced` (and `lotus_vec_truncate`) take
    /// them: the size sentinel (-1 a String, -2 a Bytes, else the
    /// struct block's size), the descriptor global (null when it is
    /// empty) and its word count. `None` for an element stored inline
    /// (a scalar, an enum tag, a locus ref), which owns no block.
    pub(crate) fn vec_retire_args(
        &mut self,
        elem_ty: &CodegenTy,
    ) -> Option<(i64, PointerValue<'ctx>, i64)> {
        self.vec_retire_args_nested(elem_ty).map(|(size, desc, n, _)| (size, desc, n))
    }

    /// `vec_retire_args`, plus whether the descriptor has a nested entry
    /// (`LOTUS_RETIRE_OFF_NESTED`) or a bounded one
    /// (`LOTUS_RETIRE_OFF_BOUNDED`): without either the element is retired
    /// by `lotus_form_retire_replaced_flat`, which skips the nested
    /// walk's block lists.
    fn vec_retire_args_nested(
        &mut self,
        elem_ty: &CodegenTy,
    ) -> Option<(i64, PointerValue<'ctx>, i64, bool)> {
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        let i32_t = self.context.i32_type();
        let (size_sentinel, offs): (i64, Vec<u32>) = match elem_ty {
            CodegenTy::String => (-1, Vec::new()),
            CodegenTy::Bytes => (-2, Vec::new()),
            CodegenTy::TypeRef(tn) => {
                let ti = self.user_types.get(tn)?;
                let sz = self.target_data.get_abi_size(&ti.struct_ty) as i64;
                (sz, self.retire_desc_for(elem_ty, 0).map(|(_, d)| d).unwrap_or_default())
            }
            _ => return None,
        };
        if offs.is_empty() {
            return Some((size_sentinel, ptr_t.const_null(), 0, false));
        }
        // A bounded field's entry is not a field offset the flat path
        // could read: it takes the nested walk too.
        let nested = offs.iter().any(|w| w & (LOTUS_RETIRE_OFF_NESTED | LOTUS_RETIRE_OFF_BOUNDED) != 0);
        let gname = match elem_ty {
            CodegenTy::TypeRef(tn) => format!("__vec_retire_desc.{}", tn),
            _ => unreachable!("only a struct element has field offsets"),
        };
        let g = match self.module.get_global(&gname) {
            Some(g) => g,
            None => {
                let vals: Vec<_> = offs.iter().map(|o| i32_t.const_int(*o as u64, false)).collect();
                let arr = i32_t.const_array(&vals);
                let g = self.module.add_global(arr.get_type(), None, &gname);
                g.set_initializer(&arr);
                g.set_constant(true);
                g.set_linkage(inkwell::module::Linkage::Internal);
                g
            }
        };
        Some((size_sentinel, g.as_pointer_value(), offs.len() as i64, nested))
    }

    /// Free a vec element the vec no longer holds — the one `set`
    /// replaces (iris handoff P1, 2026-07-27) or the one `pop` removes
    /// (GH #1037). Pointer-storage elements (structs / String / Bytes)
    /// each own an arena block, plus a block per String / Bytes field
    /// of a struct; scalar-repr elements (Int / Float / Bool / enum
    /// tag) store inline and have nothing to free. `slot` is the
    /// element's slot, read here before the caller overwrites it or
    /// shrinks past it; `new_val` is what replaces it (for `pop`, the
    /// caller's owned copy) — a block or field it still points at
    /// survives. All guards (NULL, old == new, containment, field
    /// survival, intra-element aliasing) live in the C helper.
    ///
    /// The descriptor lists the struct's heap fields by offset, a
    /// Bytes field tagged with `LOTUS_RETIRE_OFF_BYTES` (bit 30) so it
    /// is freed at its length-prefixed size rather than by strlen.
    /// GH #1037: it used to list String fields only, so `set` over a
    /// struct carrying Bytes kept the old Bytes (~47 B a set).
    ///
    /// A field that points at a block of its own — a nested record, a
    /// tuple, a fixed array that is not a record's inline field — is an
    /// entry tagged
    /// `LOTUS_RETIRE_OFF_NESTED` (bit 29) followed by the block's size
    /// and the length of its own descriptor, then that descriptor, so
    /// the walk frees the nested block and everything it owns, at any
    /// depth. It used to be skipped: a replaced or popped element left
    /// its nested record's block, and that record's String and Bytes,
    /// in the vec's arena for good (~260 B a replace in a pending
    /// table, worked around by flattening the record).
    fn emit_vec_retire(
        &mut self,
        locus_name: &str,
        elem_ty: &CodegenTy,
        dest_arena: PointerValue<'ctx>,
        slot: PointerValue<'ctx>,
        new_val: BasicValueEnum<'ctx>,
        tag: &str,
    ) -> Result<(), CodegenError> {
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        let i64_t = self.context.i64_type();
        let Some((size_sentinel, desc_ptr, n_offs, nested)) = self.vec_retire_args_nested(elem_ty) else {
            return Ok(());
        };
        let old_ptr = self
            .builder
            .build_load(ptr_t, slot, &format!("{}.vec.{}.old", locus_name, tag))
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        // An element with no nested block pays only the flat compare.
        let retire_name = if nested { "lotus_form_retire_replaced" } else { "lotus_form_retire_replaced_flat" };
        let retire_fn = self.module.get_function(retire_name).expect("form retire declared");
        // GH #2421: a set (not a pop or a ring pop, which retire through the
        // same helper with the popped value as the survivor) begins the
        // arena's size-class reuse, as a map's first replace does, so the
        // vec's Strings take blocks of their class from here on and a text
        // grown by a few bytes a set reuses its class's blocks. A drained
        // vec's refill reuses what the near-exact freelist holds and must
        // not pay for class blocks (#2456 review).
        if tag == "set" {
            let begin = self.module.get_function("lotus_slot_reuse_begin").expect("lotus_slot_reuse_begin declared");
            self.builder
                .build_call(begin, &[dest_arena.into()], &format!("{}.vec.set.reuse_begin", locus_name))
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }
        self.builder
            .build_call(
                retire_fn,
                &[
                    dest_arena.into(),
                    old_ptr.into(),
                    new_val.into(),
                    i64_t.const_int(size_sentinel as u64, true).into(),
                    desc_ptr.into(),
                    i64_t.const_int(n_offs as u64, false).into(),
                ],
                &format!("{}.vec.{}.retire", locus_name, tag),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        Ok(())
    }

    /// Call one of the `@form(heap)` order primitives
    /// (`lotus_heap_sift_up` after a push, `lotus_heap_pop_prep` before
    /// a pop) on the vec storage at `vec_field_ptr`. The elements are
    /// pointers to `elem_ty` records; `order` names the key field and
    /// whether the largest key is the root. The key's offset in the
    /// record and its kind (0 an i64 — Int, Time, Duration; 1 a Float;
    /// 2 a String, compared by bytes) are constants here.
    fn emit_heap_call(
        &mut self,
        name: &str,
        vec_field_ptr: PointerValue<'ctx>,
        elem_ty: &CodegenTy,
        order: &(String, bool),
        locus_name: &str,
    ) -> Result<(), CodegenError> {
        let CodegenTy::TypeRef(tn) = elem_ty else {
            return Err(CodegenError::Unsupported(format!(
                "@form(heap) `{}`: the cell type must be a record with the `ordered_by` field, got {}",
                locus_name, elem_ty
            )));
        };
        let ti = self.user_types.get(tn).cloned().ok_or_else(|| {
            CodegenError::Unsupported(format!("@form(heap) `{}`: cell type `{}` unregistered", locus_name, tn))
        })?;
        let (idx, kty) = ti.fields.get(&order.0).cloned().ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "@form(heap) `{}`: `ordered_by` field `{}` not on `{}`",
                locus_name, order.0, tn
            ))
        })?;
        let kind: u64 = match kty {
            CodegenTy::Int | CodegenTy::Time | CodegenTy::Duration => 0,
            CodegenTy::Float => 1,
            CodegenTy::String => 2,
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "@form(heap) `{}`: `ordered_by` field `{}` is {}; a heap orders by an Int, Float, \
                     String, Time or Duration field",
                    locus_name, order.0, other
                )))
            }
        };
        let off = self
            .target_data
            .offset_of_element(&ti.struct_ty, idx)
            .expect("ordered_by field has an offset");
        let i64_t = self.context.i64_type();
        let f = self.module.get_function(name).expect("heap primitive declared");
        self.builder
            .build_call(
                f,
                &[
                    vec_field_ptr.into(),
                    i64_t.const_int(off, false).into(),
                    i64_t.const_int(kind, false).into(),
                    i64_t.const_int(u64::from(order.1), false).into(),
                ],
                &format!("{}.{}", locus_name, name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        Ok(())
    }

    /// `@form(vec)` `truncate(n)` / `clear()` (and `@form(heap)`'s
    /// `clear()`): shrink the vec at `vec_field_ptr` to `new_len`
    /// elements through `lotus_vec_truncate`, which retires each
    /// removed element as `pop` does (`emit_vec_retire`, against no
    /// surviving value) — so a hoisted scratch vec cleared per message
    /// holds its arena flat. An element stored inline passes a null
    /// arena: only `len` moves. Capacity is kept for reuse.
    pub(crate) fn emit_vec_truncate(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        elem_ty: &CodegenTy,
        vec_field_ptr: PointerValue<'ctx>,
        new_len: inkwell::values::IntValue<'ctx>,
    ) -> Result<(), CodegenError> {
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        let i64_t = self.context.i64_type();
        let (arena, size_sentinel, desc_ptr, n_offs) = match self.vec_retire_args(elem_ty) {
            Some((size, desc, n)) => {
                let arena_field_ptr = self
                    .builder
                    .build_struct_gep(
                        info.struct_ty,
                        locus_self_ptr,
                        info.arena_field_idx,
                        &format!("{}.__arena.for_truncate.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let arena = self
                    .builder
                    .build_load(ptr_t, arena_field_ptr, &format!("{}.__arena.for_truncate", locus_name))
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_pointer_value();
                (arena, size, desc, n)
            }
            None => (ptr_t.const_null(), 0, ptr_t.const_null(), 0),
        };
        let new_len = self
            .builder
            .build_int_s_extend_or_bit_cast(new_len, i64_t, &format!("{}.vec.truncate.n", locus_name))
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let f = self
            .module
            .get_function("lotus_vec_truncate")
            .expect("lotus_vec_truncate declared");
        self.builder
            .build_call(
                f,
                &[
                    vec_field_ptr.into(),
                    new_len.into(),
                    arena.into(),
                    i64_t.const_int(size_sentinel as u64, true).into(),
                    desc_ptr.into(),
                    i64_t.const_int(n_offs as u64, false).into(),
                ],
                &format!("{}.vec.truncate", locus_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        Ok(())
    }

    /// v1.x-FORM-2 PR6 (PR5 finale): inline-lower a synthesized
    /// @form(vec) fallible method (get, pop) as-if it were a
    /// fallible-ABI call. The C runtime returns 1=OK / 0=err;
    /// codegen inverts that to Hale's i1 path indicator
    /// (1=err / 0=ok) and writes a typed `IndexError` payload
    /// into the caller-provided out_err slot.
    ///
    /// **Performance shape (FORM-3, 2026-05-13):** the
    /// IndexError is constructed LAZILY in a dedicated err
    /// basic block — only when the operation fails — so the
    /// happy path pays no `arena_alloc` + payload-field stores.
    /// Earlier eager construction made `form_vec_get` 62× slower
    /// than hand-written C on the bench; lazy construction
    /// removes that overhead. The error semantics are the
    /// canonical `@form(vec)` contract
    /// (kind = "out_of_bounds" / "empty"; pop's err carries
    /// index=0, len=0; get's err carries index=i, len=current
    /// len at the bad access). `len` for get is read directly
    /// from the inline vec struct's `len` field via GEP — no
    /// function-call ABI on the hot path.
    pub(crate) fn try_lower_form_vec_fallible_method(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
        // BCE: canonical key of the receiver this call was made on
        // (`self` / `self.<field>`), or `None` for a non-self-rooted
        // receiver. Matched against the enclosing-loop registry so a
        // `V.get(loop_var)` over the same `V` skips its bounds check.
        recv_bce_key: Option<BceVecKey>,
    ) -> Result<Option<FallibleCallResult<'ctx>>, CodegenError> {
        let Some(slot) = info
            .capacity_slots
            .iter()
            .find(|s| s.form == Some(SlotForm::Vec))
            .cloned()
        else {
            return Ok(None);
        };
        // `@form(heap)` lowers to this same vec storage: its `pop` is the
        // vec's after `lotus_heap_pop_prep` moved the root to the end,
        // its `peek` the vec's `get(0)`, and both fail with `EmptyError`.
        let heap = slot.heap_order.clone();
        let handled = match heap {
            Some(_) => matches!(method_name, "pop" | "peek"),
            None => matches!(method_name, "get" | "set" | "pop"),
        };
        if !handled {
            return Ok(None);
        }
        let peek = method_name == "peek";
        let op = if peek { "get" } else { method_name };
        let elem_ty = slot.elem_ty.clone();
        let payload_ty = CodegenTy::TypeRef(
            if heap.is_some() { "EmptyError" } else { "IndexError" }.to_string(),
        );

        let vec_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!(
                    "{}.__vec_{}.fallible.ptr",
                    locus_name, slot.name
                ),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // `set` is Unit-success — only get/pop need an out_val_slot.
        let out_val_slot_opt = if op == "set" {
            None
        } else {
            Some(self.alloca_for(
                &elem_ty,
                &format!("vec.{}.out_val.slot", method_name),
            )?)
        };
        let out_err_slot = self.alloca_for(
            &payload_ty,
            &format!("vec.{}.out_err.slot", method_name),
        )?;

        let llvm_elem_ty = self.llvm_basic_type(&elem_ty);
        // get/set/pop are now fully inlined (typed GEP + load/store),
        // so no `elem_size` (the byte-stride the C `lotus_vec_*` ABI
        // took) is needed here — the element stride is implicit in the
        // `llvm_elem_ty`-typed GEPs below.
        let i32_t = self.context.i32_type();
        let i64_t = self.context.i64_type();
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        let zero_i32 = i32_t.const_int(0, false);

        let (c_ret, index_ssa) = match op {
            "get" => {
                if args.len() != usize::from(!peek) {
                    return Err(CodegenError::Unsupported(format!(
                        "@form({}) `{}`.{}: expects {} arg, got {}",
                        if peek { "heap" } else { "vec" },
                        locus_name,
                        method_name,
                        usize::from(!peek),
                        args.len()
                    )));
                }
                let idx_i64 = if peek {
                    i64_t.const_int(0, false)
                } else {
                    let (idx_val, idx_ty) = self.lower_expr(&args[0], scope)?;
                    if idx_ty != CodegenTy::Int {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(vec) `{}`.get: index must be Int, got {}",
                            locus_name, idx_ty
                        )));
                    }
                    idx_val.into_int_value()
                };
                // BCE (counted-loop bounds-check elimination): when
                // this get's index is the bare loop var of an
                // enclosing `for VAR in 0..V.len()` proven safe over
                // THIS same vec, `VAR < len(V)` holds by construction
                // — emit the branch-free load and a CONSTANT
                // `c_ret = 1`. The topmost (innermost) registered
                // frame whose `index_var` matches shadows outer
                // frames; BCE fires only if that frame is over this
                // exact vec. Downstream `is_err = (c_ret == 0)` folds
                // to const-false, so the lazy-IndexError block and any
                // enclosing `or` handler become statically dead and
                // LLVM removes them; the loop body vectorizes.
                let do_bce = !peek && matches!(&args[0], Expr::Ident(id)
                    if self
                        .bce_loops
                        .iter()
                        .rev()
                        .find(|f| f.index_var == id.name)
                        .map(|f| Some(&f.vec_key) == recv_bce_key.as_ref())
                        .unwrap_or(false));
                if do_bce {
                    let usize_t = self.usize_type();
                    let vec_struct_ty = self.context.struct_type(
                        &[usize_t.into(), usize_t.into(), ptr_t.into()],
                        false,
                    );
                    let buf_field_ptr = self
                        .builder
                        .build_struct_gep(
                            vec_struct_ty,
                            vec_field_ptr,
                            2,
                            &format!("{}.vec.get.bce.buf.ptr", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let buf = self
                        .builder
                        .build_load(
                            ptr_t,
                            buf_field_ptr,
                            &format!("{}.vec.get.bce.buf", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                        .into_pointer_value();
                    let elem_ptr = unsafe {
                        self.builder
                            .build_gep(
                                llvm_elem_ty,
                                buf,
                                &[idx_i64],
                                &format!(
                                    "{}.vec.get.bce.elem.ptr",
                                    locus_name
                                ),
                            )
                            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    };
                    let loaded = self
                        .builder
                        .build_load(
                            llvm_elem_ty,
                            elem_ptr,
                            &format!("{}.vec.get.bce.elem", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let loaded = self.emit_vec_get_owned(loaded, &elem_ty, locus_name)?;
                    self.builder
                        .build_store(out_val_slot_opt.unwrap(), loaded)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    // The get cannot fail: c_ret = const 1.
                    (i32_t.const_int(1, false), idx_i64)
                } else {
                // FORM-vec hot-path inline (replaces the opaque
                // lotus_vec_get C call). The vec slot is the inline
                // struct `{ i64 cap, i64 len, ptr buf }`; on the
                // common (in-bounds) path this is a bounds-check +
                // GEP + typed load with no call. Produces the same
                // `c_ret` the downstream fallible/IndexError code
                // expects: 1 = ok, 0 = out-of-bounds (downstream
                // computes `is_err = (c_ret == 0)`). The unsigned
                // compare folds negative indices into the OOB path
                // exactly like the C `i < 0 || (size_t)i >= len`.
                let func = self
                    .current_fn
                    .expect("vec.get inside fn body");
                // The slot's cap/len are C `size_t` (i64 native,
                // i32 wasm32 — matching `usize_t`), so the struct
                // type and the len/cap loads MUST use `usize_t` or
                // the field offsets diverge from what the C runtime
                // (init / grow) wrote on wasm32.
                let usize_t = self.usize_type();
                let vec_struct_ty = self.context.struct_type(
                    &[usize_t.into(), usize_t.into(), ptr_t.into()],
                    false,
                );
                let len_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        1,
                        &format!("{}.vec.get.len.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let len_usize = self
                    .builder
                    .build_load(
                        usize_t,
                        len_field_ptr,
                        &format!("{}.vec.get.len", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_int_value();
                // Widen to i64 so the unsigned bounds-compare lines
                // up with the i64 index (no-op bitcast on native).
                let len_i64 = self
                    .builder
                    .build_int_z_extend_or_bit_cast(
                        len_usize,
                        i64_t,
                        &format!("{}.vec.get.len.i64", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let inbounds = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::ULT,
                        idx_i64,
                        len_i64,
                        &format!("{}.vec.get.inbounds", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let load_bb = self
                    .context
                    .append_basic_block(func, "vec.get.load");
                let oob_bb = self
                    .context
                    .append_basic_block(func, "vec.get.oob");
                let cont_bb = self
                    .context
                    .append_basic_block(func, "vec.get.cont");
                self.builder
                    .build_conditional_branch(inbounds, load_bb, oob_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // load_bb: buf[idx] -> out_val_slot, c_ret = 1
                self.builder.position_at_end(load_bb);
                let buf_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        2,
                        &format!("{}.vec.get.buf.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let buf = self
                    .builder
                    .build_load(
                        ptr_t,
                        buf_field_ptr,
                        &format!("{}.vec.get.buf", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_pointer_value();
                let elem_ptr = unsafe {
                    self.builder
                        .build_gep(
                            llvm_elem_ty,
                            buf,
                            &[idx_i64],
                            &format!("{}.vec.get.elem.ptr", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                };
                let loaded = self
                    .builder
                    .build_load(
                        llvm_elem_ty,
                        elem_ptr,
                        &format!("{}.vec.get.elem", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let loaded = self.emit_vec_get_owned(loaded, &elem_ty, locus_name)?;
                self.builder
                    .build_store(out_val_slot_opt.unwrap(), loaded)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                // The owned copy may have added blocks (a payload enum
                // field's copy switches on the variant): the phi below
                // takes this edge from wherever the builder now stands,
                // as `pop`'s does. Naming `load_bb` there handed the phi
                // an edge from a block that no longer branched to
                // `cont_bb`, and every `get` of an element with a payload
                // enum field came back as an error.
                let load_end = self
                    .builder
                    .get_insert_block()
                    .expect("builder positioned in vec.get");
                self.builder
                    .build_unconditional_branch(cont_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // oob_bb: nothing, fall through to cont with c_ret = 0
                self.builder.position_at_end(oob_bb);
                self.builder
                    .build_unconditional_branch(cont_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // cont_bb: c_ret = phi [1 from load, 0 from oob]
                self.builder.position_at_end(cont_bb);
                let one_i32 = i32_t.const_int(1, false);
                let cret_phi = self
                    .builder
                    .build_phi(i32_t, &format!("{}.vec.get.cret", locus_name))
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                cret_phi.add_incoming(&[
                    (&one_i32, load_end),
                    (&zero_i32, oob_bb),
                ]);
                let c_ret = cret_phi.as_basic_value().into_int_value();
                (c_ret, idx_i64)
                }
            }
            "set" => {
                if args.len() != 2 {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.set: expects 2 args (idx, value), got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let (idx_val, idx_ty) = self.lower_expr(&args[0], scope)?;
                if idx_ty != CodegenTy::Int {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.set: index must be Int, got {}",
                        locus_name, idx_ty
                    )));
                }
                let idx_i64 = idx_val.into_int_value();
                let (val, val_ty) = self.lower_expr(&args[1], scope)?;
                // A10 (G20): locus → interface coercion on set.
                let val = if let (
                    CodegenTy::Interface(iface),
                    CodegenTy::LocusRef(l),
                ) = (&elem_ty, &val_ty)
                {
                    self.coerce_to_interface(
                        val.into_pointer_value(),
                        l,
                        iface,
                    )?
                    .into()
                } else if val_ty != elem_ty && crate::stdlib::fixed::int_fits(&val_ty, &elem_ty) {
                    self.fit_int(val, &val_ty, &elem_ty)?
                } else if val_ty != elem_ty && !crate::codegen::int_literal_as_u64(&val_ty, &elem_ty) {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.set: value type mismatch: expected \
                         {}, got {}",
                        locus_name, elem_ty, val_ty
                    )));
                } else {
                    val
                };
                // Bus-arena reclaim follow-up (2026-05-21):
                // mirror the @form(vec).push deep-copy at the
                // set-from-method-body site. lotus_vec_set
                // memcpys the value into the slot, so any heap
                // fields inside `val` need to anchor in the
                // receiver's __arena instead of aliasing the
                // caller's per-method scratch.
                let ptr_t_for_arena =
                    self.context.ptr_type(AddressSpace::default());
                let dest_arena_field_ptr = self
                    .builder
                    .build_struct_gep(
                        info.struct_ty,
                        locus_self_ptr,
                        info.arena_field_idx,
                        &format!("{}.__arena.for_set.ptr", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?;
                let dest_arena = self
                    .builder
                    .build_load(
                        ptr_t_for_arena,
                        dest_arena_field_ptr,
                        &format!("{}.__arena.for_set", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?
                    .into_pointer_value();
                // GH #577: the vec owns what it stores — always a copy, so
                // no two slots share a struct the retire below could free
                let val = self.emit_vec_cell_copy_ptr(val, &elem_ty, dest_arena)?;
                // FORM-vec hot-path inline (replaces the opaque
                // lotus_vec_set C call). The vec slot is the inline
                // struct `{ usize cap, usize len, ptr buf }`. The
                // (already deep-copied) `val` SSA is stored straight
                // into `buf[idx]` on the in-bounds path — no call, no
                // alloca round-trip. Produces the same `c_ret` the
                // downstream fallible/IndexError code expects: 1 = ok,
                // 0 = out-of-bounds (downstream computes `is_err =
                // (c_ret == 0)`). The unsigned compare folds negative
                // indices into the OOB path exactly like the C
                // `i < 0 || (size_t)i >= len`.
                let func = self
                    .current_fn
                    .expect("vec.set inside fn body");
                // cap/len are C `size_t` (i64 native, i32 wasm32 —
                // matching `usize_t`); use that width so the field
                // offsets agree with the C runtime (init / grow) on
                // every target.
                let usize_t = self.usize_type();
                let vec_struct_ty = self.context.struct_type(
                    &[usize_t.into(), usize_t.into(), ptr_t.into()],
                    false,
                );
                let len_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        1,
                        &format!("{}.vec.set.len.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let len_usize = self
                    .builder
                    .build_load(
                        usize_t,
                        len_field_ptr,
                        &format!("{}.vec.set.len", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_int_value();
                // Widen to i64 so the unsigned bounds-compare lines up
                // with the i64 index (no-op bitcast on native).
                let len_i64 = self
                    .builder
                    .build_int_z_extend_or_bit_cast(
                        len_usize,
                        i64_t,
                        &format!("{}.vec.set.len.i64", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let inbounds = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::ULT,
                        idx_i64,
                        len_i64,
                        &format!("{}.vec.set.inbounds", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let store_bb = self
                    .context
                    .append_basic_block(func, "vec.set.store");
                let oob_bb = self
                    .context
                    .append_basic_block(func, "vec.set.oob");
                let cont_bb = self
                    .context
                    .append_basic_block(func, "vec.set.cont");
                self.builder
                    .build_conditional_branch(inbounds, store_bb, oob_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // store_bb: buf[idx] = val, c_ret = 1
                self.builder.position_at_end(store_bb);
                let buf_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        2,
                        &format!("{}.vec.set.buf.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let buf = self
                    .builder
                    .build_load(
                        ptr_t,
                        buf_field_ptr,
                        &format!("{}.vec.set.buf", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_pointer_value();
                let elem_ptr = unsafe {
                    self.builder
                        .build_gep(
                            llvm_elem_ty,
                            buf,
                            &[idx_i64],
                            &format!("{}.vec.set.elem.ptr", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                };
                // iris handoff P1 (2026-07-27): retire the REPLACED
                // element before the overwrite. Pointer-storage
                // elements (structs / String / Bytes) each own an
                // arena block that the old code simply orphaned in
                // the form owner's program-lifetime arena — ~33B
                // and one arena chunk-walk per set at fuse-hl's
                // rates. All guards (NULL, old==new, containment,
                // field-survival, intra-call aliasing dedup) live
                // in the C helper; here it is one load + one call
                // on the in-bounds path. Scalar-repr elements
                // (Int/Float/Bool/enum-tag) store inline — nothing
                // to retire.
                self.emit_vec_retire(
                    locus_name, &elem_ty, dest_arena, elem_ptr, val, "set",
                )?;
                self.builder
                    .build_store(elem_ptr, val)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_unconditional_branch(cont_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // oob_bb: nothing, fall through to cont with c_ret = 0
                self.builder.position_at_end(oob_bb);
                self.builder
                    .build_unconditional_branch(cont_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // cont_bb: c_ret = phi [1 from store, 0 from oob]
                self.builder.position_at_end(cont_bb);
                let one_i32 = i32_t.const_int(1, false);
                let cret_phi = self
                    .builder
                    .build_phi(i32_t, &format!("{}.vec.set.cret", locus_name))
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                cret_phi.add_incoming(&[
                    (&one_i32, store_bb),
                    (&zero_i32, oob_bb),
                ]);
                let c_ret = cret_phi.as_basic_value().into_int_value();
                (c_ret, idx_i64)
            }
            "pop" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.pop: takes no args, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                // FORM-vec hot-path inline (replaces the opaque
                // lotus_vec_pop C call). The vec slot is the inline
                // struct `{ usize cap, usize len, ptr buf }`. On the
                // non-empty path: decrement `len` (in usize width),
                // load `buf[new_len]` into the caller-provided out
                // slot — no call. Produces the same `c_ret` the
                // downstream code expects: 1 = ok, 0 = empty
                // (downstream computes `is_err = (c_ret == 0)`).
                let func = self
                    .current_fn
                    .expect("vec.pop inside fn body");
                if let Some(order) = &heap {
                    self.emit_heap_call("lotus_heap_pop_prep", vec_field_ptr, &elem_ty, order, locus_name)?;
                }
                // cap/len are C `size_t` (i64 native, i32 wasm32 —
                // matching `usize_t`); use that width so the field
                // offsets and the len decrement agree with the C
                // runtime on every target.
                let usize_t = self.usize_type();
                let vec_struct_ty = self.context.struct_type(
                    &[usize_t.into(), usize_t.into(), ptr_t.into()],
                    false,
                );
                let len_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        1,
                        &format!("{}.vec.pop.len.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let len_usize = self
                    .builder
                    .build_load(
                        usize_t,
                        len_field_ptr,
                        &format!("{}.vec.pop.len", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_int_value();
                let nonempty = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::NE,
                        len_usize,
                        usize_t.const_int(0, false),
                        &format!("{}.vec.pop.nonempty", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let do_bb = self
                    .context
                    .append_basic_block(func, "vec.pop.do");
                let empty_bb = self
                    .context
                    .append_basic_block(func, "vec.pop.empty");
                let cont_bb = self
                    .context
                    .append_basic_block(func, "vec.pop.cont");
                self.builder
                    .build_conditional_branch(nonempty, do_bb, empty_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // do_bb: len -= 1 (usize); out = buf[new_len]; c_ret = 1
                self.builder.position_at_end(do_bb);
                let new_len_usize = self
                    .builder
                    .build_int_sub(
                        len_usize,
                        usize_t.const_int(1, false),
                        &format!("{}.vec.pop.new_len", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_store(len_field_ptr, new_len_usize)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                // GEP index can be any int width; widen new_len to i64
                // for a consistent index type (no-op on native).
                let new_len_i64 = self
                    .builder
                    .build_int_z_extend_or_bit_cast(
                        new_len_usize,
                        i64_t,
                        &format!("{}.vec.pop.new_len.i64", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let buf_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        2,
                        &format!("{}.vec.pop.buf.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let buf = self
                    .builder
                    .build_load(
                        ptr_t,
                        buf_field_ptr,
                        &format!("{}.vec.pop.buf", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_pointer_value();
                let elem_ptr = unsafe {
                    self.builder
                        .build_gep(
                            llvm_elem_ty,
                            buf,
                            &[new_len_i64],
                            &format!("{}.vec.pop.elem.ptr", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                };
                let popped = self
                    .builder
                    .build_load(
                        llvm_elem_ty,
                        elem_ptr,
                        &format!("{}.vec.pop.elem", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                // GH #1037: the popped element leaves the vec, so its
                // blocks must too. Hand the caller an OWNED copy (the
                // clone-on-read `get` makes, GH #577), then free the
                // vec's element against it — a block the copy still
                // points at (none, unless no copy was made) survives.
                // Before this, pop returned the slot's own pointer and
                // freed nothing: a vec used as a queue grew by one
                // payload per message for the locus's lifetime.
                let owned = self.emit_vec_get_owned(popped, &elem_ty, locus_name)?;
                if matches!(
                    elem_ty,
                    CodegenTy::String | CodegenTy::Bytes | CodegenTy::TypeRef(_)
                ) {
                    let arena_field_ptr = self
                        .builder
                        .build_struct_gep(
                            info.struct_ty,
                            locus_self_ptr,
                            info.arena_field_idx,
                            &format!("{}.__arena.for_pop.ptr", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let vec_arena = self
                        .builder
                        .build_load(
                            ptr_t,
                            arena_field_ptr,
                            &format!("{}.__arena.for_pop", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                        .into_pointer_value();
                    self.emit_vec_retire(
                        locus_name, &elem_ty, vec_arena, elem_ptr, owned, "pop",
                    )?;
                }
                self.builder
                    .build_store(out_val_slot_opt.unwrap(), owned)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                // The copy may have added blocks; the phi below takes
                // this edge from wherever the builder now stands.
                let do_end = self
                    .builder
                    .get_insert_block()
                    .expect("builder positioned in vec.pop");
                self.builder
                    .build_unconditional_branch(cont_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // empty_bb: nothing, fall through to cont with c_ret = 0
                self.builder.position_at_end(empty_bb);
                self.builder
                    .build_unconditional_branch(cont_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // cont_bb: c_ret = phi [1 from do, 0 from empty]
                self.builder.position_at_end(cont_bb);
                let one_i32 = i32_t.const_int(1, false);
                let cret_phi = self
                    .builder
                    .build_phi(i32_t, &format!("{}.vec.pop.cret", locus_name))
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                cret_phi.add_incoming(&[
                    (&one_i32, do_end),
                    (&zero_i32, empty_bb),
                ]);
                let c_ret = cret_phi.as_basic_value().into_int_value();
                let zero_i64 = i64_t.const_int(0, false);
                (c_ret, zero_i64)
            }
            _ => unreachable!("matched above"),
        };

        let is_err = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                c_ret,
                zero_i32,
                &format!("{}.{}.is_err", locus_name, method_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let kind_str = match op {
            "get" | "set" => "out_of_bounds",
            "pop" => "empty",
            _ => unreachable!(),
        };

        // FORM-3 (2026-05-13): lazy IndexError construction. The
        // happy path branches over the alloc + stores entirely.
        // Two consecutive cond_brs on `is_err` (here + the
        // enclosing `or` in `lower_or_expr`) collapse to one
        // under SimplifyCFG.
        let func = self
            .current_fn
            .expect("fallible-method call inside fn body");
        let lazy_err_bb = self.context.append_basic_block(
            func,
            &format!("vec.{}.lazy_err", method_name),
        );
        let join_bb = self.context.append_basic_block(
            func,
            &format!("vec.{}.lazy_join", method_name),
        );
        self.builder
            .build_conditional_branch(is_err, lazy_err_bb, join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(lazy_err_bb);
        let len_ssa: IntValue<'ctx> = match op {
            "get" | "set" => {
                // GEP into the inline vec struct's `len` field
                // (index 1 of `{ usize cap, usize len, ptr buf }`)
                // and load it directly — no function-call ABI. cap/len
                // are C `size_t` (i64 native, i32 wasm32 — matching
                // `usize_t`); use that width so the field offset and
                // load agree with the C runtime on every target, then
                // widen to i64 for the IndexError ctor.
                let usize_t = self.usize_type();
                let vec_struct_ty = self.context.struct_type(
                    &[usize_t.into(), usize_t.into(), ptr_t.into()],
                    false,
                );
                let len_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        1,
                        &format!("{}.vec.len.field.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let len_usize = self
                    .builder
                    .build_load(
                        usize_t,
                        len_field_ptr,
                        &format!("{}.vec.len.lazy", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_int_value();
                self.builder
                    .build_int_z_extend_or_bit_cast(
                        len_usize,
                        i64_t,
                        &format!("{}.vec.len.lazy.i64", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            }
            "pop" => i64_t.const_int(0, false),
            _ => unreachable!(),
        };
        let ie_ptr = if heap.is_some() {
            self.emit_empty_error_alloc("empty")?
        } else {
            self.emit_index_error_alloc(kind_str, index_ssa, len_ssa)?
        };
        self.builder
            .build_store(out_err_slot, ie_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(join_bb);

        let success_ty = if op == "set" {
            None
        } else {
            Some(elem_ty)
        };
        Ok(Some(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: out_val_slot_opt,
            out_err_slot,
            success_ty,
            payload_ty,
        }))
    }

    /// v1.x-FORM-5: inline-lower a synthesized `@form(ring_buffer)`
    /// fallible method (`pop`). Same shape as
    /// `try_lower_form_vec_fallible_method` for `pop`: the C
    /// runtime returns i32 (1=OK / 0=empty), codegen inverts to
    /// i1 (1=err / 0=ok) and writes an `EmptyError { kind:
    /// "empty" }` payload lazily in the err basic block.
    pub(crate) fn try_lower_form_ring_buffer_fallible_method(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        method_name: &str,
        _args: &[Expr],
        _scope: &Scope<'ctx>,
    ) -> Result<Option<FallibleCallResult<'ctx>>, CodegenError> {
        let Some(slot) = info
            .capacity_slots
            .iter()
            .find(|s| s.form == Some(SlotForm::RingBuffer))
            .cloned()
        else {
            return Ok(None);
        };
        if method_name != "pop" {
            return Ok(None);
        }
        let elem_ty = slot.elem_ty.clone();
        let payload_ty = CodegenTy::TypeRef("EmptyError".to_string());

        let rb_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!(
                    "{}.__rb_{}.fallible.ptr",
                    locus_name, slot.name
                ),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let out_val_slot =
            self.alloca_for(&elem_ty, "rb.pop.out_val.slot")?;
        let out_err_slot =
            self.alloca_for(&payload_ty, "rb.pop.out_err.slot")?;

        let i32_t = self.context.i32_type();
        let zero_i32 = i32_t.const_int(0, false);

        let pop_fn = self
            .module
            .get_function("lotus_ring_buffer_pop")
            .expect("lotus_ring_buffer_pop declared");
        let c_ret = self
            .builder
            .build_call(
                pop_fn,
                &[rb_field_ptr.into(), out_val_slot.into()],
                &format!("{}.pop.call", locus_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("lotus_ring_buffer_pop returns i32")
            .into_int_value();

        let is_err = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                c_ret,
                zero_i32,
                &format!("{}.pop.is_err", locus_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // Lazy EmptyError construction on the err path.
        let func = self
            .current_fn
            .expect("fallible-method call inside fn body");
        let lazy_err_bb = self
            .context
            .append_basic_block(func, "rb.pop.lazy_err");
        let join_bb = self
            .context
            .append_basic_block(func, "rb.pop.lazy_join");
        // GH #2024: the popped cell leaves the ring, so its blocks do
        // too. Hand the caller an OWNED copy (`@form(vec).pop`'s
        // clone-on-read, GH #1037) and retire the ring's block against
        // it, so the next push reuses it instead of growing the arena.
        let owns_blocks = matches!(
            elem_ty,
            CodegenTy::String | CodegenTy::Bytes | CodegenTy::TypeRef(_)
        );
        if owns_blocks {
            let ok_bb = self.context.append_basic_block(func, "rb.pop.ok");
            self.builder
                .build_conditional_branch(is_err, lazy_err_bb, ok_bb)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            self.builder.position_at_end(ok_bb);
            let ptr_t = self.context.ptr_type(AddressSpace::default());
            let llvm_elem_ty = self.llvm_basic_type(&elem_ty);
            let popped = self
                .builder
                .build_load(llvm_elem_ty, out_val_slot, &format!("{}.pop.elem", locus_name))
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            let owned = self.emit_vec_get_owned(popped, &elem_ty, locus_name)?;
            let arena_field_ptr = self
                .builder
                .build_struct_gep(
                    info.struct_ty,
                    locus_self_ptr,
                    info.arena_field_idx,
                    &format!("{}.__arena.for_pop.ptr", locus_name),
                )
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            let ring_arena = self
                .builder
                .build_load(ptr_t, arena_field_ptr, &format!("{}.__arena.for_pop", locus_name))
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                .into_pointer_value();
            // `out_val_slot` still holds the ring's pointer: the retire
            // reads it there before the owned copy replaces it.
            self.emit_vec_retire(locus_name, &elem_ty, ring_arena, out_val_slot, owned, "rbpop")?;
            self.builder
                .build_store(out_val_slot, owned)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            self.builder
                .build_unconditional_branch(join_bb)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        } else {
            self.builder
                .build_conditional_branch(is_err, lazy_err_bb, join_bb)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }

        self.builder.position_at_end(lazy_err_bb);
        let ee_ptr = self.emit_empty_error_alloc("empty")?;
        self.builder
            .build_store(out_err_slot, ee_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(join_bb);

        Ok(Some(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: Some(out_val_slot),
            out_err_slot,
            success_ty: Some(elem_ty),
            payload_ty,
        }))
    }

    /// v1.x-FORM-4: inline-lower a synthesized `@form(hashmap)`
    /// fallible method (`get`, `remove`) as-if it were a
    /// fallible-ABI call. Parallel to
    /// `try_lower_form_vec_fallible_method` but with:
    ///   - the C ABI bakes key/value sizes at init time, so per-
    ///     call sites pass raw key/value pointers without size
    ///     args;
    ///   - the key is materialized into an alloca matching the
    ///     indexed-by field's type;
    ///   - `remove()` returns `() fallible(KeyError)` (Unit
    ///     success), so the FallibleCallResult carries
    ///     `success_ty = None` and no out_val_slot.
    pub(crate) fn try_lower_form_hashmap_fallible_method(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<Option<FallibleCallResult<'ctx>>, CodegenError> {
        let Some(slot) = info
            .capacity_slots
            .iter()
            .find(|s| s.form == Some(SlotForm::Hashmap))
            .cloned()
        else {
            return Ok(None);
        };
        if !matches!(method_name, "get" | "remove" | "key_at" | "entry_at") {
            return Ok(None);
        }

        // Look up the cell type + indexed-by field's CodegenTy
        // (codegen-side mirror of the typecheck synthesis at
        // resolve.rs:form_hashmap_value_and_key_ty).
        let cell_name = match &slot.elem_ty {
            CodegenTy::TypeRef(n) => n.clone(),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "@form(hashmap) `{}`.{}: slot `{}` cell type must be a \
                     user-declared struct; got {}",
                    locus_name, method_name, slot.name, other
                )));
            }
        };
        let cell_info = self
            .user_types
            .get(&cell_name)
            .cloned()
            .ok_or_else(|| CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: cell type `{}` not registered",
                locus_name, method_name, cell_name
            )))?;
        let field_name = slot
            .indexed_by
            .as_ref()
            .ok_or_else(|| CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: slot `{}` missing indexed_by",
                locus_name, method_name, slot.name
            )))?
            .clone();
        let (_field_idx, key_codegen_ty) = cell_info
            .fields
            .get(&field_name)
            .cloned()
            .ok_or_else(|| CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: indexed-by field `{}` not on \
                 cell `{}`",
                locus_name, method_name, field_name, cell_name
            )))?;
        if !matches!(key_codegen_ty, CodegenTy::Int | CodegenTy::String) {
            return Err(CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: key type {} unsupported; v1 \
                 supports Int and String keys only",
                locus_name, method_name, key_codegen_ty
            )));
        }
        let value_codegen_ty = CodegenTy::TypeRef(cell_name.clone());

        let hashmap_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!(
                    "{}.__hashmap_{}.fallible.ptr",
                    locus_name, slot.name
                ),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // 2026-05-16: key_at(i) / entry_at(i) — index-based
        // iteration. Takes Int, fails with IndexError. Walks the
        // hashmap slots in hash-table order (O(cap) per call;
        // O(len * cap) for a full sweep — fine at small/medium
        // scale, agents iterating 100k+ entries should populate a
        // parallel @form(vec) instead).
        if matches!(method_name, "key_at" | "entry_at") {
            return self
                .lower_form_hashmap_index_method(
                    info,
                    &slot,
                    &cell_info,
                    cell_name.clone(),
                    key_codegen_ty.clone(),
                    value_codegen_ty.clone(),
                    locus_name,
                    method_name,
                    args,
                    scope,
                    hashmap_field_ptr,
                )
                .map(Some);
        }

        // Downstream handoff P1 (2026-08-03): a synced map's cell
        // (`serialized`, and `striped` / `lockfree` under the cell's
        // claim) is copied out into the reader's arena at every read
        // (its String and Bytes fields and nested blocks), which is
        // what lets the writer retire the blocks it replaces. Only
        // cells that own any pay for it; everything else keeps the
        // plain read.
        let synced_clone_reads = slot.sync_mode != SyncMode::None
            && self.hashmap_cell_owns_blocks(&cell_info.fields);

        let payload_ty = CodegenTy::TypeRef("KeyError".to_string());

        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: expects 1 arg, got {}",
                locus_name,
                method_name,
                args.len()
            )));
        }
        let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
        if key_ty != key_codegen_ty {
            return Err(CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: key arg type mismatch: expected \
                 {}, got {}",
                locus_name, method_name, key_codegen_ty, key_ty
            )));
        }
        let key_alloca = self
            .alloca_for(&key_codegen_ty, &format!("hm.{}.key.slot", method_name))?;
        self.builder
            .build_store(key_alloca, key_val)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let out_err_slot = self.alloca_for(
            &payload_ty,
            &format!("hm.{}.out_err.slot", method_name),
        )?;
        let i32_t = self.context.i32_type();
        let zero_i32 = i32_t.const_int(0, false);

        let (c_ret, out_val_slot_opt, success_ty_opt) = match method_name {
            "get" => {
                // `out_val_slot` holds the surface-level success
                // value, which for a TypeRef cell is a *pointer
                // to* the struct (matching how `lower_or_expr`
                // loads it via `llvm_basic_type(TypeRef) = ptr`).
                // Arena-allocate a fresh buffer for the runtime
                // to memcpy `value_size` bytes into, then store
                // its pointer in the surface slot.
                let cell_struct_size = cell_info
                    .struct_ty
                    .size_of()
                    .expect("cell struct has known size");
                let value_buf_ptr = self.arena_alloc(
                    cell_struct_size,
                    "hm.get.value_buf",
                )?;
                let out_val_slot = self.alloca_for(
                    &value_codegen_ty,
                    "hm.get.out_val.slot",
                )?;
                self.builder
                    .build_store(out_val_slot, value_buf_ptr)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                // Synced map: clone the cell's Strings out into the
                // arena that already owns `value_buf_ptr`, inside
                // the lock that read the cell, so the writer may
                // retire its own blobs (downstream handoff P1).
                let c_ret = if synced_clone_reads {
                    let dest = self.current_arena_ptr()?;
                    let get_fn = self
                        .module
                        .get_function("lotus_hashmap_get_cloned")
                        .expect("lotus_hashmap_get_cloned declared");
                    self.builder
                        .build_call(
                            get_fn,
                            &[
                                hashmap_field_ptr.into(),
                                key_alloca.into(),
                                value_buf_ptr.into(),
                                dest.into(),
                            ],
                            &format!("{}.get.cloned.call", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                        .try_as_basic_value()
                        .left()
                        .expect("lotus_hashmap_get_cloned returns i32")
                        .into_int_value()
                } else {
                    let get_fn = self
                        .module
                        .get_function("lotus_hashmap_get")
                        .expect("lotus_hashmap_get declared");
                    self.builder
                        .build_call(
                            get_fn,
                            &[
                                hashmap_field_ptr.into(),
                                key_alloca.into(),
                                value_buf_ptr.into(),
                            ],
                            &format!("{}.get.call", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                        .try_as_basic_value()
                        .left()
                        .expect("lotus_hashmap_get returns i32")
                        .into_int_value()
                };
                (c_ret, Some(out_val_slot), Some(value_codegen_ty.clone()))
            }
            "remove" => {
                let remove_fn = self
                    .module
                    .get_function("lotus_hashmap_remove")
                    .expect("lotus_hashmap_remove declared");
                let c_ret = self
                    .builder
                    .build_call(
                        remove_fn,
                        &[hashmap_field_ptr.into(), key_alloca.into()],
                        &format!("{}.remove.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_hashmap_remove returns i32")
                    .into_int_value();
                (c_ret, None, None)
            }
            _ => unreachable!("matched above"),
        };

        let is_err = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                c_ret,
                zero_i32,
                &format!("{}.{}.is_err", locus_name, method_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // FORM-3 (2026-05-13): lazy KeyError construction. The
        // happy path branches over the arena_alloc + store
        // entirely — same pattern as the vec.get/pop fallible
        // shape above. Two consecutive cond_brs on `is_err`
        // (here + the enclosing `or` in `lower_or_expr`) collapse
        // to one under SimplifyCFG.
        //
        // Note: `hm.get`'s value-buffer arena_alloc (above) is
        // still eager because the C ABI takes the buffer pointer
        // at call time and the buffer must outlive the call so
        // the caller can read fields off it. That's a separate
        // optimization (e.g. caller-frame alloca + memcpy-on-bind)
        // beyond this fix.
        let func = self
            .current_fn
            .expect("fallible-method call inside fn body");
        let lazy_err_bb = self.context.append_basic_block(
            func,
            &format!("hm.{}.lazy_err", method_name),
        );
        let join_bb = self.context.append_basic_block(
            func,
            &format!("hm.{}.lazy_join", method_name),
        );
        self.builder
            .build_conditional_branch(is_err, lazy_err_bb, join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(lazy_err_bb);
        let ke_ptr = self.emit_key_error_alloc("missing_key")?;
        self.builder
            .build_store(out_err_slot, ke_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(join_bb);

        Ok(Some(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: out_val_slot_opt,
            out_err_slot,
            success_ty: success_ty_opt,
            payload_ty,
        }))
    }

    pub(crate) fn lower_form_hashmap_index_method(
        &mut self,
        _info: &LocusInfo<'ctx>,
        slot_decl: &CapacitySlotLayout,
        cell_info: &TypeInfo<'ctx>,
        _cell_name: String,
        key_codegen_ty: CodegenTy,
        value_codegen_ty: CodegenTy,
        locus_name: &str,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
        hashmap_field_ptr: PointerValue<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: expects 1 arg (index), got {}",
                locus_name,
                method_name,
                args.len()
            )));
        }
        let (idx_val, idx_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(idx_ty, CodegenTy::Int) {
            return Err(CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: index arg must be Int, got {}",
                locus_name, method_name, idx_ty
            )));
        }
        let idx_int = idx_val.into_int_value();
        let payload_ty = CodegenTy::TypeRef("IndexError".to_string());
        let i32_t = self.context.i32_type();
        let i64_t = self.context.i64_type();

        // Output slot type + buffer: key_at writes the raw key
        // (Int = 8 bytes, String = ptr-to-cstr = 8 bytes); entry_at
        // writes the full cell struct.
        let (success_ty, out_val_slot, out_buf_ptr, c_fn_name) = match method_name {
            "key_at" => {
                let buf_size = self
                    .llvm_basic_type(&key_codegen_ty)
                    .size_of()
                    .expect("key type has known size");
                let buf_ptr = self.arena_alloc(buf_size, "hm.key_at.buf")?;
                let slot = self.alloca_for(&key_codegen_ty, "hm.key_at.out")?;
                // For pointer-shaped keys (String), the C primitive
                // memcpys the 8-byte pointer into buf_ptr; the
                // surface value is whatever's loaded from buf_ptr.
                // For Int, same — buf holds the i64 directly.
                (key_codegen_ty.clone(), slot, buf_ptr, "lotus_hashmap_key_at")
            }
            "entry_at" => {
                let cell_size = cell_info
                    .struct_ty
                    .size_of()
                    .expect("cell struct has known size");
                let buf_ptr = self.arena_alloc(cell_size, "hm.entry_at.buf")?;
                let slot = self.alloca_for(&value_codegen_ty, "hm.entry_at.out")?;
                // TypeRef cells are pointer-shaped at the surface;
                // store buf_ptr in the alloca so the load path sees
                // a pointer to the struct.
                self.builder
                    .build_store(slot, buf_ptr)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                (value_codegen_ty.clone(), slot, buf_ptr, "lotus_hashmap_value_at")
            }
            _ => unreachable!("matched by caller"),
        };

        // Downstream handoff P1 (2026-08-03): `entry_at` on a
        // synced map whose cell owns blocks takes the cloning variant, for
        // the same reason `get` does — a raw cell pointer handed
        // off-thread would be freed under the reader once the
        // writer's retirement is enabled.
        let synced_clone_reads = c_fn_name == "lotus_hashmap_value_at"
            && slot_decl.sync_mode != SyncMode::None
            && self.hashmap_cell_owns_blocks(&cell_info.fields);
        // A String key of such a map is retired when its cell is
        // removed, so `key_at` copies it out under the same lock
        // (lotus_hashmap_key_at_cloned) rather than hand out the
        // map's pointer to another pool.
        let synced_key_clone = c_fn_name == "lotus_hashmap_key_at"
            && slot_decl.sync_mode != SyncMode::None
            && key_codegen_ty == CodegenTy::String
            && self.hashmap_cell_owns_blocks(&cell_info.fields);
        let c_ret = if synced_clone_reads || synced_key_clone {
            let dest = self.current_arena_ptr()?;
            let cloned_name = if synced_key_clone {
                "lotus_hashmap_key_at_cloned"
            } else {
                "lotus_hashmap_value_at_cloned"
            };
            let c_fn = self
                .module
                .get_function(cloned_name)
                .expect("hashmap cloned index primitive declared");
            self.builder
                .build_call(
                    c_fn,
                    &[
                        hashmap_field_ptr.into(),
                        idx_int.into(),
                        out_buf_ptr.into(),
                        dest.into(),
                    ],
                    &format!("{}.{}.cloned.call", locus_name, method_name),
                )
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                .try_as_basic_value()
                .left()
                .expect("hashmap index primitive returns i32")
                .into_int_value()
        } else {
            let c_fn = self
                .module
                .get_function(c_fn_name)
                .expect("hashmap index primitive declared");
            self.builder
                .build_call(
                    c_fn,
                    &[
                        hashmap_field_ptr.into(),
                        idx_int.into(),
                        out_buf_ptr.into(),
                    ],
                    &format!("{}.{}.call", locus_name, method_name),
                )
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                .try_as_basic_value()
                .left()
                .expect("hashmap index primitive returns i32")
                .into_int_value()
        };

        // For key_at, we need to materialize the surface value
        // from the buffer (the C primitive memcpyd into it but
        // the alloca'd surface slot is still uninitialized).
        if method_name == "key_at" {
            let loaded = self
                .builder
                .build_load(self.llvm_basic_type(&key_codegen_ty), out_buf_ptr, "key_at.val")
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
            self.builder
                .build_store(out_val_slot, loaded)
                .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        }

        let is_err = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                c_ret,
                i32_t.const_int(0, false),
                &format!("{}.{}.is_err", locus_name, method_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // Lazy IndexError emission on the miss side. The C primitive
        // already knows the table's len (we don't pass it back), so
        // populate IndexError.len with a lotus_hashmap_len call only
        // on the err path. Use the supplied index as IndexError.index.
        let func = self
            .current_fn
            .expect("hashmap index method inside fn body");
        let lazy_err_bb = self.context.append_basic_block(
            func,
            &format!("hm.{}.lazy_err", method_name),
        );
        let join_bb = self.context.append_basic_block(
            func,
            &format!("hm.{}.lazy_join", method_name),
        );
        let out_err_slot = self.alloca_for(
            &payload_ty,
            &format!("hm.{}.out_err.slot", method_name),
        )?;
        self.builder
            .build_conditional_branch(is_err, lazy_err_bb, join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(lazy_err_bb);
        let len_fn = self
            .module
            .get_function("lotus_hashmap_len")
            .expect("lotus_hashmap_len declared");
        let len_val = self
            .builder
            .build_call(
                len_fn,
                &[hashmap_field_ptr.into()],
                &format!("{}.{}.err.len", locus_name, method_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("lotus_hashmap_len returns i64")
            .into_int_value();
        let ie_ptr = self.emit_index_error_alloc(
            "out_of_bounds",
            idx_int,
            len_val,
        )?;
        self.builder
            .build_store(out_err_slot, ie_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(join_bb);

        let _ = i64_t;
        Ok(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: Some(out_val_slot),
            out_err_slot,
            success_ty: Some(success_ty),
            payload_ty,
        })
    }

    /// v1.x-FORM-2 PR5: dispatch synthesized `@form(vec)` methods.
    /// Receiver must be a `@form(vec)` locus instance (or `self`
    /// inside such a locus). Routes to the `lotus_vec_*` C runtime
    /// on the inline `{ cap, len, buf }` slot.
    ///
    /// Returns:
    ///   Ok(None)        — receiver is not a form-vec locus, fall through
    ///   Ok(Some(None))  — handled, void return (push)
    ///   Ok(Some(Some))  — handled, value return (len, is_empty)
    ///
    /// `get` and `pop` are fallible; they land in PR6 once the
    /// sret + i1 ABI is wired. Until then this helper emits a
    /// "PR6 pending" diagnostic for those names.
    pub(crate) fn try_lower_form_vec_method(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<
        Option<Option<(BasicValueEnum<'ctx>, CodegenTy)>>,
        CodegenError,
    > {
        let Some(slot) = info
            .capacity_slots
            .iter()
            .find(|s| s.form == Some(SlotForm::Vec))
            .cloned()
        else {
            return Ok(None);
        };
        let is_synth = match slot.heap_order {
            // `@form(heap)`'s infallible surface on the vec storage.
            Some(_) => matches!(method_name, "push" | "len" | "is_empty" | "clear"),
            None => matches!(
                method_name,
                "push" | "get" | "pop" | "len" | "is_empty"
                | "sort" | "sort_by" | "sort_desc_by" | "clear" | "truncate"
            ),
        };
        if !is_synth {
            return Ok(None);
        }

        let ptr_t = self.context.ptr_type(AddressSpace::default());
        let i64_t = self.context.i64_type();
        let i32_t = self.context.i32_type();
        let vec_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!("{}.__vec_{}.ptr", locus_name, slot.name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        match method_name {
            "push" => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.push: expects 1 arg, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let (arg_val, arg_ty) =
                    self.lower_expr(&args[0], scope)?;
                // A10 (G20): if the cell type is an interface and
                // the arg is a concrete locus that satisfies it,
                // coerce locus → interface here the same way
                // `lower_user_fn_call` does. The cell stores the
                // 8-byte ptr to the fat-pointer struct (data +
                // vtable), arena-allocated.
                let arg_val = if let (
                    CodegenTy::Interface(iface),
                    CodegenTy::LocusRef(l),
                ) = (&slot.elem_ty, &arg_ty)
                {
                    self.coerce_to_interface(
                        arg_val.into_pointer_value(),
                        l,
                        iface,
                    )?
                    .into()
                } else if arg_ty != slot.elem_ty {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.push arg type mismatch: \
                         expected {}, got {}",
                        locus_name, slot.elem_ty, arg_ty
                    )));
                } else {
                    arg_val
                };
                // Bus-arena reclaim (2026-05-21) follow-up:
                // when the push happens from a method body whose
                // scratch is destroyed at method-exit, the
                // freshly-built struct literal (arg_val) lives in
                // scratch. lotus_vec_push memcpys the struct
                // bytes into the vec's buffer in the receiver
                // locus's arena — but if the struct's fields are
                // heap pointers (String, Bytes, nested struct,
                // ...) those pointers still aim at scratch and
                // dangle after method exit. Deep-copy the elem
                // into the receiver's __arena BEFORE the push so
                // the heap fields are anchored in the vec's
                // owning arena, surviving every caller's scratch
                // destroy. Scalars / view types / loci /
                // fn-pointers pass through identically via
                // `emit_return_value_deep_copy`. For pushes from
                // main (scratch_active is false), the dest arena
                // is the same as the source — the deep-copy is a
                // wasted memcpy (matching the same trade-off
                // accepted for free-fn epilogues post the
                // Bytes-arm fix). Catches the regression pinned
                // by tests/cross_locus_from_method.rs.
                let dest_arena_field_ptr = self
                    .builder
                    .build_struct_gep(
                        info.struct_ty,
                        locus_self_ptr,
                        info.arena_field_idx,
                        &format!("{}.__arena.for_push.ptr", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?;
                let dest_arena = self
                    .builder
                    .build_load(
                        ptr_t,
                        dest_arena_field_ptr,
                        &format!("{}.__arena.for_push", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?
                    .into_pointer_value();
                // GH #577: the vec owns what it stores — always a copy (see set)
                let arg_val = self.emit_vec_cell_copy_ptr(arg_val, &slot.elem_ty, dest_arena)?;
                // Materialize the (now arena-anchored) arg in an
                // alloca so we can hand its address to
                // lotus_vec_push. The runtime memcpys elem_size
                // bytes from this address. Entry-block hoist so
                // a push call in a loop body doesn't grow the
                // frame per iteration (1M pushes × 8 bytes = 8
                // MB → SIGSEGV).
                let llvm_elem_ty =
                    self.llvm_basic_type(&slot.elem_ty);
                let arg_alloca = self.alloca_in_entry(
                    llvm_elem_ty,
                    &format!("{}.push.arg", locus_name),
                )?;
                self.builder
                    .build_store(arg_alloca, arg_val)
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?;
                let elem_size = self.size_to_usize(
                    llvm_elem_ty.size_of().expect("cell type has known size"),
                )?;
                // FORM-vec hot-path inline (replaces the opaque
                // lotus_vec_push C call). The vec slot is the inline
                // struct `{ i64 cap, i64 len, ptr buf }`. When
                // `len < cap` we have room: store the (already
                // arena-anchored) element into `buf[len]` and bump
                // `len` — no call, no memcpy machinery. Only the
                // grow case (len == cap) keeps the cold C call,
                // which reallocs, stores, and bumps len itself. The
                // deep-copy above ran on both paths, so heap fields
                // are anchored either way.
                let func = self
                    .current_fn
                    .expect("vec.push inside fn body");
                // cap/len are C `size_t` (i64 native, i32 wasm32 —
                // matching `usize_t`); use that width so the field
                // offsets and the len bump agree with the C runtime
                // (init / grow) on every target.
                let usize_t = self.usize_type();
                let vec_struct_ty = self.context.struct_type(
                    &[usize_t.into(), usize_t.into(), ptr_t.into()],
                    false,
                );
                let len_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        1,
                        &format!("{}.vec.push.len.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let len_usize = self
                    .builder
                    .build_load(
                        usize_t,
                        len_field_ptr,
                        &format!("{}.vec.push.len", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_int_value();
                let cap_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        0,
                        &format!("{}.vec.push.cap.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let cap_usize = self
                    .builder
                    .build_load(
                        usize_t,
                        cap_field_ptr,
                        &format!("{}.vec.push.cap", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_int_value();
                let has_room = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::ULT,
                        len_usize,
                        cap_usize,
                        &format!("{}.vec.push.has_room", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let fast_bb = self
                    .context
                    .append_basic_block(func, "vec.push.fast");
                let grow_bb = self
                    .context
                    .append_basic_block(func, "vec.push.grow");
                let cont_bb = self
                    .context
                    .append_basic_block(func, "vec.push.cont");
                self.builder
                    .build_conditional_branch(has_room, fast_bb, grow_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // fast_bb: buf[len] = *arg_alloca; len += 1
                self.builder.position_at_end(fast_bb);
                let buf_field_ptr = self
                    .builder
                    .build_struct_gep(
                        vec_struct_ty,
                        vec_field_ptr,
                        2,
                        &format!("{}.vec.push.buf.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let buf = self
                    .builder
                    .build_load(
                        ptr_t,
                        buf_field_ptr,
                        &format!("{}.vec.push.buf", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_pointer_value();
                let dst = unsafe {
                    self.builder
                        .build_gep(
                            llvm_elem_ty,
                            buf,
                            &[len_usize],
                            &format!("{}.vec.push.dst", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                };
                // Typed whole-value copy of the element. Equivalent
                // to the C path's `memcpy(buf+len*es, elem, es)` for
                // any elem type (scalar, ptr, struct); LLVM lowers an
                // aggregate load/store to the right move.
                let elem_val = self
                    .builder
                    .build_load(
                        llvm_elem_ty,
                        arg_alloca,
                        &format!("{}.vec.push.elem", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_store(dst, elem_val)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let new_len = self
                    .builder
                    .build_int_add(
                        len_usize,
                        usize_t.const_int(1, false),
                        &format!("{}.vec.push.new_len", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_store(len_field_ptr, new_len)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_unconditional_branch(cont_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // grow_bb: cold path — realloc + store + len++ in C.
                self.builder.position_at_end(grow_bb);
                let push_fn = self
                    .module
                    .get_function("lotus_vec_push")
                    .expect("lotus_vec_push extern declared");
                self.builder
                    .build_call(
                        push_fn,
                        &[
                            vec_field_ptr.into(),
                            elem_size.into(),
                            arg_alloca.into(),
                        ],
                        &format!("{}.push.call", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?;
                self.builder
                    .build_unconditional_branch(cont_bb)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                self.builder.position_at_end(cont_bb);
                // `@form(heap)`: the new element entered at the end;
                // sift it up to restore the heap order.
                if let Some(order) = &slot.heap_order {
                    self.emit_heap_call("lotus_heap_sift_up", vec_field_ptr, &slot.elem_ty, order, locus_name)?;
                }
                Ok(Some(None))
            }
            "clear" | "truncate" => {
                let new_len = if method_name == "clear" {
                    if !args.is_empty() {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(vec) `{}`.clear: takes no args, got {}",
                            locus_name,
                            args.len()
                        )));
                    }
                    i64_t.const_int(0, false)
                } else {
                    if args.len() != 1 {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(vec) `{}`.truncate: expects 1 arg, got {}",
                            locus_name,
                            args.len()
                        )));
                    }
                    self.lower_expr(&args[0], scope)?.0.into_int_value()
                };
                self.emit_vec_truncate(info, locus_self_ptr, locus_name, &slot.elem_ty, vec_field_ptr, new_len)?;
                Ok(Some(None))
            }
            "len" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.len: takes no args, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let len_fn = self
                    .module
                    .get_function("lotus_vec_len")
                    .expect("lotus_vec_len extern declared");
                let result = self
                    .builder
                    .build_call(
                        len_fn,
                        &[vec_field_ptr.into()],
                        &format!("{}.len.call", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_vec_len returns i64");
                let _ = i64_t;
                Ok(Some(Some((result, CodegenTy::Int))))
            }
            "is_empty" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.is_empty: takes no args, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let is_empty_fn = self
                    .module
                    .get_function("lotus_vec_is_empty")
                    .expect("lotus_vec_is_empty extern declared");
                let result_i32 = self
                    .builder
                    .build_call(
                        is_empty_fn,
                        &[vec_field_ptr.into()],
                        &format!("{}.is_empty.call", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_vec_is_empty returns i32")
                    .into_int_value();
                // Convert C i32 (1=true, 0=false) to Hale i1 bool.
                let zero = i32_t.const_int(0, false);
                let result_i1 = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::NE,
                        result_i32,
                        zero,
                        &format!("{}.is_empty.bool", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?;
                let _ = ptr_t;
                Ok(Some(Some((result_i1.into(), CodegenTy::Bool))))
            }
            "sort" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.sort takes no args, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let sort_fn_name = match slot.elem_ty {
                    CodegenTy::Int => "lotus_vec_sort_int",
                    CodegenTy::Float => "lotus_vec_sort_float",
                    CodegenTy::String => "lotus_vec_sort_string",
                    ref other => {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(vec) `{}`.sort: cell type {} has no \
                             default ordering — use `sort_by(less_than)` \
                             with a user comparator instead.",
                            locus_name, other
                        )));
                    }
                };
                let sort_fn = self
                    .module
                    .get_function(sort_fn_name)
                    .expect("lotus_vec_sort_<prim> declared");
                self.builder
                    .build_call(
                        sort_fn,
                        &[vec_field_ptr.into()],
                        &format!("{}.sort.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(Some(None))
            }
            "sort_by" | "sort_desc_by" => {
                let reverse = method_name == "sort_desc_by";
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.{}: expects 1 arg (cmp), got {}",
                        locus_name,
                        method_name,
                        args.len()
                    )));
                }
                let (cmp_val, cmp_ty) = self.lower_expr(&args[0], scope)?;
                let (cmp_params, cmp_ret) = match &cmp_ty {
                    CodegenTy::FnPtr { args: params, ret } => {
                        (params.clone(), ret.clone())
                    }
                    other => {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(vec) `{}`.{}: cmp must be a fn-pointer \
                             `fn(T, T) -> Bool`, got {}",
                            locus_name, method_name, other
                        )));
                    }
                };
                if cmp_params.len() != 2
                    || cmp_params[0] != slot.elem_ty
                    || cmp_params[1] != slot.elem_ty
                {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.{}: cmp parameter types must \
                         both be {}, got {}",
                        locus_name, method_name, slot.elem_ty, crate::codegen::ty_list(&cmp_params)
                    )));
                }
                if cmp_ret.as_deref() != Some(&CodegenTy::Bool) {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(vec) `{}`.{}: cmp must return Bool, got {}",
                        locus_name, method_name, crate::codegen::ty_or_nothing(cmp_ret.as_deref())
                    )));
                }
                let cmp_fn_ptr = cmp_val.into_pointer_value();
                let tramp_fn = self.emit_or_get_sort_trampoline(
                    &slot.elem_ty,
                    reverse,
                )?;
                // Cookie: { arena: ptr, cmp: ptr }. Hoist to the
                // entry block — a raw build_alloca at the call site
                // would leak ~16 bytes/iter when sort_by runs inside
                // a hot loop (same pattern the cliff-lift session
                // fixed for locus instantiation).
                let cookie_ty = self.context.struct_type(
                    &[ptr_t.into(), ptr_t.into()],
                    false,
                );
                let cookie_alloca = self.alloca_in_entry(
                    cookie_ty.into(),
                    "sort.cookie",
                )?;
                let arena_at_call = self.current_arena_ptr()?;
                let arena_field = self
                    .builder
                    .build_struct_gep(cookie_ty, cookie_alloca, 0, "cookie.arena.ptr")
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_store(arena_field, arena_at_call)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let cmp_field = self
                    .builder
                    .build_struct_gep(cookie_ty, cookie_alloca, 1, "cookie.cmp.ptr")
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                self.builder
                    .build_store(cmp_field, cmp_fn_ptr)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let llvm_elem_ty = self.llvm_basic_type(&slot.elem_ty);
                let elem_size = self.size_to_usize(
                    llvm_elem_ty.size_of().expect("cell type has known size"),
                )?;
                let sort_by_fn = self
                    .module
                    .get_function("lotus_vec_sort_by")
                    .expect("lotus_vec_sort_by declared");
                let tramp_ptr = tramp_fn.as_global_value().as_pointer_value();
                self.builder
                    .build_call(
                        sort_by_fn,
                        &[
                            vec_field_ptr.into(),
                            elem_size.into(),
                            tramp_ptr.into(),
                            cookie_alloca.into(),
                        ],
                        &format!("{}.{}.call", locus_name, method_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(Some(None))
            }
            "get" | "pop" => Err(CodegenError::Unsupported(format!(
                "@form(vec) `{}`.{}: fallible method must be addressed via \
                 `or raise` / `or <expr>` / `or handler(err)`",
                locus_name, method_name
            ))),
            _ => unreachable!("is_synth guard"),
        }
    }

    /// v1.x-FORM-4: dispatcher for the infallible synth methods on
    /// `@form(hashmap)` loci — `set`, `has`, `len`, `is_empty`.
    /// `get` and `remove` are fallible and handled by
    /// `try_lower_form_hashmap_fallible_method`.
    ///
    /// Returns `Ok(None)` if the receiver isn't a hashmap-form
    /// locus or the method name isn't a synth. Otherwise
    /// `Ok(Some(...))` with the inner result: `Some` for
    /// value-producing methods, `None` for Unit-returning ones.
    /// Errors only for genuine codegen problems (arg-arity / type
    /// mismatch).
    pub(crate) fn try_lower_form_hashmap_method(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<
        Option<Option<(BasicValueEnum<'ctx>, CodegenTy)>>,
        CodegenError,
    > {
        let Some(slot) = info
            .capacity_slots
            .iter()
            .find(|s| s.form == Some(SlotForm::Hashmap))
            .cloned()
        else {
            return Ok(None);
        };
        // #353: `@form(set)` shares this slot and this runtime — only
        // its surface differs. `insert(k)` is `set(k, true)` with the
        // value never surfaced, and `contains` is `has`. Which of the
        // two surfaces a locus actually exposes is settled in
        // `resolve.rs`, which synthesizes only one of them, so a
        // hashmap cannot reach the set names or vice versa.
        let method_name = match method_name {
            "insert" => "set",
            "contains" => "has",
            other => other,
        };
        let is_synth = matches!(
            method_name,
            "set" | "has" | "len" | "is_empty" | "get" | "remove"
            | "key_at" | "entry_at" | "bump"
        );
        if !is_synth {
            return Ok(None);
        }

        let i32_t = self.context.i32_type();
        let hashmap_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!("{}.__hashmap_{}.ptr", locus_name, slot.name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        match method_name {
            "set" => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.set: expects 1 arg, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                // Cell type + indexed-by field — needed to GEP the
                // key out of the value at this call site.
                let cell_name = match &slot.elem_ty {
                    CodegenTy::TypeRef(n) => n.clone(),
                    other => {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(hashmap) `{}`.set: slot cell type must \
                             be a user-declared struct; got {}",
                            locus_name, other
                        )));
                    }
                };
                let cell_info = self
                    .user_types
                    .get(&cell_name)
                    .cloned()
                    .ok_or_else(|| CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.set: cell type `{}` \
                         unregistered",
                        locus_name, cell_name
                    )))?;
                let field_name = slot
                    .indexed_by
                    .as_ref()
                    .ok_or_else(|| CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.set: slot missing indexed_by",
                        locus_name
                    )))?
                    .clone();
                let (key_field_idx, _key_ty) = cell_info
                    .fields
                    .get(&field_name)
                    .cloned()
                    .ok_or_else(|| CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.set: indexed-by field `{}` \
                         not on cell `{}`",
                        locus_name, field_name, cell_name
                    )))?;

                let (arg_val, arg_ty) =
                    lower_form_value_arg(self, &args[0], &cell_name, scope)?;
                let expected_value_ty = CodegenTy::TypeRef(cell_name.clone());
                if arg_ty != expected_value_ty {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.set arg type mismatch: \
                         expected {}, got {}",
                        locus_name, expected_value_ty, arg_ty
                    )));
                }

                // Bus-arena reclaim follow-up (2026-05-21): when
                // set() runs from inside a method body, the struct
                // literal lives in the caller's per-call scratch.
                // hashmap_set memcpys the struct bytes into the
                // slot — but heap-pointer fields (String / Bytes
                // / TypeRef / Tuple / Array) still alias scratch
                // and dangle on method exit. Deep-copy into the
                // receiver locus's __arena BEFORE the set so
                // those fields anchor where the map lives. Same
                // shape as the @form(vec).push deep-copy from
                // 5300071.
                let dest_arena_field_ptr = self
                    .builder
                    .build_struct_gep(
                        info.struct_ty,
                        locus_self_ptr,
                        info.arena_field_idx,
                        &format!("{}.__arena.for_set.ptr", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?;
                let ptr_t_for_arena =
                    self.context.ptr_type(AddressSpace::default());
                let dest_arena = self
                    .builder
                    .build_load(
                        ptr_t_for_arena,
                        dest_arena_field_ptr,
                        &format!("{}.__arena.for_set", locus_name),
                    )
                    .map_err(|e| {
                        CodegenError::LlvmEmit(e.to_string())
                    })?
                    .into_pointer_value();
                // Cell single-owner (2026-07-18): the walk's
                // String/Bytes leaves must not skip-share a
                // same-arena pointer into the cell — a value read
                // out of another cell (or a self-storage field)
                // would alias it, and anchor retirement frees
                // aliased blobs (UAF) while in-place self-field
                // overwrites mutate them. Toggle the owned-clone
                // variants for the duration of this walk.
                // Cell single-owner, part 2 (2026-07-18): walk a
                // stack SNAPSHOT of the value struct, not the
                // source. The anchor walk rewrites heap-pointer
                // fields in place; when the source is a
                // self-storage struct (`m.set(self.rec)`), the
                // store-back would re-point the locus field at the
                // very blob the cell is about to own — the two
                // alias again (in-place field overwrites then
                // mutate the cell, and a later retire of either
                // dangles the other). Snapshotting first leaves the
                // source untouched; entry-block alloca so a hot
                // loop reuses one slot.
                // Scalar-cell fast path (2026-08-03): both the
                // snapshot and the walk protect HEAP-POINTER
                // leaves. A cell of pure scalars has none — the
                // set below memcpys the bytes and the aliasing
                // hazard cannot arise — so skip both. (This
                // restores the pre-single-owner codegen for the
                // Int-keyed/Int-valued shape: the snapshot's
                // store-to-load round trip measured +30% on the
                // 1M-insert microbench.)
                let arg_val = if cell_tree_has_heap_leaves(
                    &expected_value_ty,
                    &self.user_types,
                    0,
                ) {
                    let snap = self.alloca_in_entry(
                        cell_info.struct_ty.into(),
                        &format!("{}.set.snap", locus_name),
                    )?;
                    let snap_size = cell_info
                        .struct_ty
                        .size_of()
                        .expect("cell struct has known size");
                    self.builder
                        .build_memcpy(
                            snap,
                            8,
                            arg_val.into_pointer_value(),
                            8,
                            snap_size,
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let arg_val: BasicValueEnum = snap.into();
                    // A map that retires its cells (the descriptor
                    // instantiation installs) frees a replaced cell's
                    // nested blocks too, so the cell must own them:
                    // see `cell_compound_owner`. On a `sync = none`
                    // map the value the key's cell holds now is read
                    // first, so a nested block carried over from it
                    // is kept rather than copied.
                    // Only a cell with such a field pays for the peek.
                    let retiring = cell_info
                        .fields
                        .values()
                        .any(|(_, t)| self.record_field_owns_block(t));
                    let owner = if !retiring {
                        None
                    } else if slot.sync_mode == SyncMode::None {
                        let snap_key = self
                            .builder
                            .build_struct_gep(
                                cell_info.struct_ty,
                                snap,
                                key_field_idx,
                                &format!("{}.set.peek.key", locus_name),
                            )
                            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                        let ptr_t = self.context.ptr_type(AddressSpace::default());
                        let peek_fn = match self.module.get_function("lotus_hashmap_peek") {
                            Some(f) => f,
                            None => self.module.add_function(
                                "lotus_hashmap_peek",
                                ptr_t.fn_type(&[ptr_t.into(), ptr_t.into()], false),
                                None,
                            ),
                        };
                        let old = self
                            .builder
                            .build_call(
                                peek_fn,
                                &[hashmap_field_ptr.into(), snap_key.into()],
                                &format!("{}.set.peek", locus_name),
                            )
                            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                            .try_as_basic_value()
                            .left()
                            .expect("lotus_hashmap_peek returns ptr")
                            .into_pointer_value();
                        Some(Some(old))
                    } else {
                        Some(None)
                    };
                    let prev_owned = self.cell_owned_clone;
                    self.cell_owned_clone = true;
                    self.cell_compound_owner = owner;
                    let walk_res = self.emit_cross_arena_store_deep_copy(
                        arg_val,
                        &expected_value_ty,
                        dest_arena,
                        &format!("{}.hashmap_set", locus_name),
                    );
                    self.cell_owned_clone = prev_owned;
                    self.cell_compound_owner = None;
                    walk_res?
                } else {
                    let _ = dest_arena; // unused on the scalar path
                    arg_val
                };
                // The value lowered to a TypeRef arrives as a
                // pointer to the struct (user_type instantiations
                // return `*StructTy`). Pass it directly as
                // value_ptr; GEP the indexed-by field through it
                // to derive the key_ptr.
                let value_ptr = arg_val.into_pointer_value();
                let key_field_ptr = self
                    .builder
                    .build_struct_gep(
                        cell_info.struct_ty,
                        value_ptr,
                        key_field_idx,
                        &format!("{}.set.key.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                let set_fn = self
                    .module
                    .get_function("lotus_hashmap_set")
                    .expect("lotus_hashmap_set extern declared");
                self.builder
                    .build_call(
                        set_fn,
                        &[
                            hashmap_field_ptr.into(),
                            key_field_ptr.into(),
                            value_ptr.into(),
                        ],
                        &format!("{}.set.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(Some(None))
            }
            "has" => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.has: expects 1 arg, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                // Look up the key type so we can validate the arg +
                // alloca the right shape.
                let cell_name = match &slot.elem_ty {
                    CodegenTy::TypeRef(n) => n.clone(),
                    _ => {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(hashmap) `{}`.has: slot cell type must \
                             be a user-declared struct",
                            locus_name
                        )));
                    }
                };
                let cell_info = self
                    .user_types
                    .get(&cell_name)
                    .cloned()
                    .expect("cell type registered");
                let field_name = slot
                    .indexed_by
                    .as_ref()
                    .expect("indexed_by set on hashmap slot")
                    .clone();
                let (_, key_codegen_ty) = cell_info
                    .fields
                    .get(&field_name)
                    .cloned()
                    .expect("indexed_by field on cell");

                let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
                if key_ty != key_codegen_ty {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.has: key arg type mismatch: \
                         expected {}, got {}",
                        locus_name, key_codegen_ty, key_ty
                    )));
                }
                let key_alloca = self
                    .alloca_for(&key_codegen_ty, "hm.has.key.slot")?;
                self.builder
                    .build_store(key_alloca, key_val)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let has_fn = self
                    .module
                    .get_function("lotus_hashmap_has")
                    .expect("lotus_hashmap_has extern declared");
                let result_i32 = self
                    .builder
                    .build_call(
                        has_fn,
                        &[hashmap_field_ptr.into(), key_alloca.into()],
                        &format!("{}.has.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_hashmap_has returns i32")
                    .into_int_value();
                let zero = i32_t.const_int(0, false);
                let result_i1 = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::NE,
                        result_i32,
                        zero,
                        &format!("{}.has.bool", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(Some(Some((result_i1.into(), CodegenTy::Bool))))
            }
            "len" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.len: takes no args, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let len_fn = self
                    .module
                    .get_function("lotus_hashmap_len")
                    .expect("lotus_hashmap_len extern declared");
                let result = self
                    .builder
                    .build_call(
                        len_fn,
                        &[hashmap_field_ptr.into()],
                        &format!("{}.len.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_hashmap_len returns i64");
                Ok(Some(Some((result, CodegenTy::Int))))
            }
            "is_empty" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(hashmap) `{}`.is_empty: takes no args, \
                         got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let is_empty_fn = self
                    .module
                    .get_function("lotus_hashmap_is_empty")
                    .expect("lotus_hashmap_is_empty extern declared");
                let result_i32 = self
                    .builder
                    .build_call(
                        is_empty_fn,
                        &[hashmap_field_ptr.into()],
                        &format!("{}.is_empty.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_hashmap_is_empty returns i32")
                    .into_int_value();
                let zero = i32_t.const_int(0, false);
                let result_i1 = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::NE,
                        result_i32,
                        zero,
                        &format!("{}.is_empty.bool", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(Some(Some((result_i1.into(), CodegenTy::Bool))))
            }
            "get" | "remove" | "key_at" | "entry_at" => Err(CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.{}: fallible method must be addressed \
                 via `or raise` / `or <expr>` / `or handler(err)`",
                locus_name, method_name
            ))),
            "bump" => self.lower_form_hashmap_bump(
                info,
                &slot,
                locus_self_ptr,
                hashmap_field_ptr,
                locus_name,
                args,
                scope,
            ),
            _ => unreachable!("is_synth guard"),
        }
    }

    pub(crate) fn lower_form_hashmap_bump(
        &mut self,
        info: &LocusInfo<'ctx>,
        slot: &CapacitySlotLayout,
        locus_self_ptr: PointerValue<'ctx>,
        hashmap_field_ptr: PointerValue<'ctx>,
        locus_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<Option<Option<(BasicValueEnum<'ctx>, CodegenTy)>>, CodegenError> {
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.bump: expects 1 arg (key), got {}",
                locus_name,
                args.len()
            )));
        }
        let cell_name = match &slot.elem_ty {
            CodegenTy::TypeRef(n) => n.clone(),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "@form(hashmap) `{}`.bump: cell type must be a user \
                     struct; got {}",
                    locus_name, other
                )));
            }
        };
        let cell_info = self
            .user_types
            .get(&cell_name)
            .cloned()
            .expect("cell type registered");
        let indexed_by_name = slot
            .indexed_by
            .as_ref()
            .expect("indexed_by set on hashmap slot")
            .clone();

        // Find the (unique) Int field that isn't the indexed-by
        // field — that's the counter. Multiple Int fields, zero
        // Int fields, or extra non-Int fields → reject with a
        // pointer at the manual pattern.
        let mut counter_field: Option<(String, u32)> = None;
        let mut extras: Vec<String> = Vec::new();
        for (fname, (fidx, fty)) in &cell_info.fields {
            if *fname == indexed_by_name {
                continue;
            }
            if matches!(fty, CodegenTy::Int) {
                if counter_field.is_some() {
                    extras.push(fname.clone());
                } else {
                    counter_field = Some((fname.clone(), *fidx));
                }
            } else {
                extras.push(fname.clone());
            }
        }
        let (counter_name, counter_idx) = match (counter_field, extras.as_slice()) {
            (Some(c), []) => c,
            _ => {
                return Err(CodegenError::Unsupported(format!(
                    "@form(hashmap) `{}`.bump: cell `{}` must have exactly \
                     two fields — the indexed-by key (`{}`) and one Int \
                     counter. Use the explicit has/get/set pattern for \
                     richer cells.",
                    locus_name, cell_name, indexed_by_name
                )));
            }
        };

        // Lower the key.
        let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
        let (key_field_idx, key_codegen_ty) = cell_info
            .fields
            .get(&indexed_by_name)
            .cloned()
            .expect("indexed_by field on cell");
        if key_ty != key_codegen_ty {
            return Err(CodegenError::Unsupported(format!(
                "@form(hashmap) `{}`.bump: key arg type mismatch — \
                 expected {}, got {}",
                locus_name, key_codegen_ty, key_ty
            )));
        }

        // Alloca the key on the caller frame for the C ABI calls
        // (has + get + set all take a key pointer).
        let key_alloca = self.alloca_for(&key_codegen_ty, "bump.key.slot")?;
        self.builder
            .build_store(key_alloca, key_val)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // Build a fresh entry buffer in the arena, populated on
        // both branches with the right (key, count) pair.
        let cell_size = cell_info
            .struct_ty
            .size_of()
            .expect("cell struct has known size");
        let new_entry_ptr = self.arena_alloc(cell_size, "bump.new_entry")?;
        let new_key_field_ptr = self
            .builder
            .build_struct_gep(
                cell_info.struct_ty,
                new_entry_ptr,
                key_field_idx,
                "bump.new.key.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(new_key_field_ptr, key_val)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let new_counter_field_ptr = self
            .builder
            .build_struct_gep(
                cell_info.struct_ty,
                new_entry_ptr,
                counter_idx,
                "bump.new.counter.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // Call has(k) to decide init-vs-increment.
        let has_fn = self
            .module
            .get_function("lotus_hashmap_has")
            .expect("lotus_hashmap_has declared");
        let has_i32 = self
            .builder
            .build_call(
                has_fn,
                &[hashmap_field_ptr.into(), key_alloca.into()],
                "bump.has.call",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("lotus_hashmap_has returns i32")
            .into_int_value();
        let i32_t = self.context.i32_type();
        let i64_t = self.context.i64_type();
        let has_i1 = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::NE,
                has_i32,
                i32_t.const_int(0, false),
                "bump.has.bool",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let func = self
            .current_fn
            .expect("bump inside fn body");
        let inc_bb = self.context.append_basic_block(func, "bump.inc");
        let init_bb = self.context.append_basic_block(func, "bump.init");
        let store_bb = self.context.append_basic_block(func, "bump.store");
        self.builder
            .build_conditional_branch(has_i1, inc_bb, init_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // Increment branch: read prev counter via get; +1.
        self.builder.position_at_end(inc_bb);
        let prev_buf_ptr = self.arena_alloc(cell_size, "bump.prev_buf")?;
        let get_fn = self
            .module
            .get_function("lotus_hashmap_get")
            .expect("lotus_hashmap_get declared");
        // Ignore the bool — has() said true on the same key, so
        // get() can't miss (no concurrent mutation in v1).
        self.builder
            .build_call(
                get_fn,
                &[
                    hashmap_field_ptr.into(),
                    key_alloca.into(),
                    prev_buf_ptr.into(),
                ],
                "bump.get.call",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let prev_counter_ptr = self
            .builder
            .build_struct_gep(
                cell_info.struct_ty,
                prev_buf_ptr,
                counter_idx,
                "bump.prev.counter.ptr",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let prev_count = self
            .builder
            .build_load(i64_t, prev_counter_ptr, "bump.prev.count")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .into_int_value();
        let next_count = self
            .builder
            .build_int_add(prev_count, i64_t.const_int(1, true), "bump.next.count")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_store(new_counter_field_ptr, next_count)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(store_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // Init branch: count = 1.
        self.builder.position_at_end(init_bb);
        self.builder
            .build_store(new_counter_field_ptr, i64_t.const_int(1, true))
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(store_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        // Store branch: route the populated entry through
        // lotus_hashmap_set.
        self.builder.position_at_end(store_bb);
        let set_fn = self
            .module
            .get_function("lotus_hashmap_set")
            .expect("lotus_hashmap_set declared");
        self.builder
            .build_call(
                set_fn,
                &[
                    hashmap_field_ptr.into(),
                    new_key_field_ptr.into(),
                    new_entry_ptr.into(),
                ],
                "bump.set.call",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let _ = locus_self_ptr;
        let _ = info;
        let _ = counter_name;
        Ok(Some(None))
    }

    /// v1.x-FORM-5: dispatch synthesized `@form(ring_buffer)`
    /// methods. Routes to the `lotus_ring_buffer_*` C runtime on
    /// the inline `{ cap, head, len, elem_size, buf }` slot.
    ///
    /// Three infallible methods (push, len, is_full) handled
    /// here; `pop` is fallible(EmptyError) and lives in
    /// `try_lower_form_ring_buffer_fallible_method`.
    pub(crate) fn try_lower_form_ring_buffer_method(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<
        Option<Option<(BasicValueEnum<'ctx>, CodegenTy)>>,
        CodegenError,
    > {
        let Some(slot) = info
            .capacity_slots
            .iter()
            .find(|s| s.form == Some(SlotForm::RingBuffer))
            .cloned()
        else {
            return Ok(None);
        };
        let is_synth = matches!(method_name, "push" | "len" | "is_full");
        if !is_synth {
            return Ok(None);
        }

        let i32_t = self.context.i32_type();
        let rb_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!("{}.__rb_{}.ptr", locus_name, slot.name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        match method_name {
            "push" => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(ring_buffer) `{}`.push: expects 1 arg, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let (arg_val, arg_ty) = self.lower_expr(&args[0], scope)?;
                if arg_ty != slot.elem_ty {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(ring_buffer) `{}`.push arg type mismatch: \
                         expected {}, got {}",
                        locus_name, slot.elem_ty, arg_ty
                    )));
                }
                // GH #2024: a heap-bearing cell (a record, a String,
                // Bytes) is stored as a pointer to a copy in the ring
                // locus's arena (heap fields in the pushed value would
                // otherwise alias the caller's scratch and dangle on
                // method exit). The copy is made only once the push is
                // known to land: a full ring refuses before anything
                // is allocated, and `pop` retires the block it hands
                // out (as `@form(vec).pop` does, GH #1037), so the
                // arena's free list serves the next push and a ring in
                // steady state stays flat. It used to copy before the
                // full check and never give a block back: ~20 B a push
                // of a two-Int record, refused or not.
                let ptr_t = self.context.ptr_type(AddressSpace::default());
                // A scalar cell is its own bytes: nothing to copy.
                let heap_cell = !matches!(
                    slot.elem_ty,
                    CodegenTy::Int
                        | CodegenTy::U64 | CodegenTy::Narrow(_)
                        | CodegenTy::Float
                        | CodegenTy::Bool
                        | CodegenTy::Decimal(_)
                        | CodegenTy::U256
                        | CodegenTy::I256
                        | CodegenTy::Time
                        | CodegenTy::Duration
                        | CodegenTy::FnPtr { .. }
                        | CodegenTy::BytesView
                        | CodegenTy::StringView
                        | CodegenTy::LocusRef(_)
                );
                let llvm_elem_ty = self.llvm_basic_type(&slot.elem_ty);
                let arg_alloca = self.alloca_in_entry(
                    llvm_elem_ty,
                    &format!("{}.push.arg", locus_name),
                )?;
                let push_fn = self
                    .module
                    .get_function("lotus_ring_buffer_push")
                    .expect("lotus_ring_buffer_push extern declared");
                let result_i32 = if !heap_cell {
                    self.builder
                        .build_store(arg_alloca, arg_val)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    self.builder
                        .build_call(
                            push_fn,
                            &[rb_field_ptr.into(), arg_alloca.into()],
                            &format!("{}.push.call", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                        .try_as_basic_value()
                        .left()
                        .expect("lotus_ring_buffer_push returns i32")
                        .into_int_value()
                } else {
                    let is_full_fn = self
                        .module
                        .get_function("lotus_ring_buffer_is_full")
                        .expect("lotus_ring_buffer_is_full extern declared");
                    let full_i32 = self
                        .builder
                        .build_call(
                            is_full_fn,
                            &[rb_field_ptr.into()],
                            &format!("{}.push.full", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                        .try_as_basic_value()
                        .left()
                        .expect("lotus_ring_buffer_is_full returns i32")
                        .into_int_value();
                    let is_full = self
                        .builder
                        .build_int_compare(
                            inkwell::IntPredicate::NE,
                            full_i32,
                            i32_t.const_int(0, false),
                            &format!("{}.push.is_full", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let func = self
                        .current_fn
                        .expect("ring_buffer push inside fn body");
                    let do_bb = self
                        .context
                        .append_basic_block(func, "rb.push.do");
                    let cont_bb = self
                        .context
                        .append_basic_block(func, "rb.push.cont");
                    let full_bb = self
                        .builder
                        .get_insert_block()
                        .expect("builder positioned in rb.push");
                    self.builder
                        .build_conditional_branch(is_full, cont_bb, do_bb)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    self.builder.position_at_end(do_bb);
                    let dest_arena_field_ptr = self
                        .builder
                        .build_struct_gep(
                            info.struct_ty,
                            locus_self_ptr,
                            info.arena_field_idx,
                            &format!("{}.__arena.for_push.ptr", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let dest_arena = self
                        .builder
                        .build_load(
                            ptr_t,
                            dest_arena_field_ptr,
                            &format!("{}.__arena.for_push", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                        .into_pointer_value();
                    // The cell single-owner copy `@form(vec).push` makes:
                    // `pop` retires what the slot holds, so the slot must
                    // not share a block with the locus's own fields.
                    // Other compound cells (a payload enum, a tuple) keep
                    // the cross-arena deep copy they had.
                    let copied = if matches!(
                        slot.elem_ty,
                        CodegenTy::String | CodegenTy::Bytes | CodegenTy::TypeRef(_)
                    ) {
                        self.emit_vec_cell_copy_ptr(arg_val, &slot.elem_ty, dest_arena)?
                    } else {
                        self.emit_cross_arena_store_deep_copy_ptr(
                            arg_val,
                            &slot.elem_ty,
                            dest_arena,
                            &format!("{}.ring_buffer_push", locus_name),
                        )?
                    };
                    self.builder
                        .build_store(arg_alloca, copied)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let pushed = self
                        .builder
                        .build_call(
                            push_fn,
                            &[rb_field_ptr.into(), arg_alloca.into()],
                            &format!("{}.push.call", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                        .try_as_basic_value()
                        .left()
                        .expect("lotus_ring_buffer_push returns i32")
                        .into_int_value();
                    let do_end = self
                        .builder
                        .get_insert_block()
                        .expect("builder positioned in rb.push.do");
                    self.builder
                        .build_unconditional_branch(cont_bb)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    self.builder.position_at_end(cont_bb);
                    let phi = self
                        .builder
                        .build_phi(i32_t, &format!("{}.push.ret", locus_name))
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let refused = i32_t.const_int(0, false);
                    phi.add_incoming(&[(&refused, full_bb), (&pushed, do_end)]);
                    phi.as_basic_value().into_int_value()
                };
                let zero = i32_t.const_int(0, false);
                let result_i1 = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::NE,
                        result_i32,
                        zero,
                        &format!("{}.push.bool", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(Some(Some((result_i1.into(), CodegenTy::Bool))))
            }
            "len" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(ring_buffer) `{}`.len: takes no args, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let len_fn = self
                    .module
                    .get_function("lotus_ring_buffer_len")
                    .expect("lotus_ring_buffer_len extern declared");
                let result = self
                    .builder
                    .build_call(
                        len_fn,
                        &[rb_field_ptr.into()],
                        &format!("{}.len.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_ring_buffer_len returns i64");
                Ok(Some(Some((result, CodegenTy::Int))))
            }
            "is_full" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(ring_buffer) `{}`.is_full: takes no args, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let is_full_fn = self
                    .module
                    .get_function("lotus_ring_buffer_is_full")
                    .expect("lotus_ring_buffer_is_full extern declared");
                let result_i32 = self
                    .builder
                    .build_call(
                        is_full_fn,
                        &[rb_field_ptr.into()],
                        &format!("{}.is_full.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_ring_buffer_is_full returns i32")
                    .into_int_value();
                let zero = i32_t.const_int(0, false);
                let result_i1 = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::NE,
                        result_i32,
                        zero,
                        &format!("{}.is_full.bool", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(Some(Some((result_i1.into(), CodegenTy::Bool))))
            }
            _ => unreachable!("is_synth guard"),
        }
    }

    /// v1.x-FORM-6: inline-lower a synthesized `@form(lru_cache)`
    /// infallible method (`put`, `contains`, `len`). `get` is
    /// fallible — see `try_lower_form_lru_cache_fallible_method`.
    ///
    ///   Ok(None)        — receiver is not an lru_cache locus
    ///   Ok(Some(None))  — handled, void return (put)
    ///   Ok(Some(Some))  — handled, value return (contains, len)
    ///
    /// `put` mirrors `@form(hashmap).set`: it takes the whole cell
    /// struct, deep-copies heap fields into the receiver's arena
    /// (so they outlive the caller's method scratch), GEPs the
    /// indexed_by field out as the key, and hands both to
    /// `lotus_lru_put`, which inserts/updates and silently evicts
    /// the LRU entry on over-cap.
    pub(crate) fn try_lower_form_lru_cache_method(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<
        Option<Option<(BasicValueEnum<'ctx>, CodegenTy)>>,
        CodegenError,
    > {
        let Some(slot) = info
            .capacity_slots
            .iter()
            .find(|s| s.form == Some(SlotForm::LruCache))
            .cloned()
        else {
            return Ok(None);
        };
        let is_synth = matches!(method_name, "put" | "contains" | "len");
        if !is_synth {
            return Ok(None);
        }

        let i32_t = self.context.i32_type();
        let lru_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!("{}.__lru_{}.ptr", locus_name, slot.name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        match method_name {
            "put" => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(lru_cache) `{}`.put: expects 1 arg, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let cell_name = match &slot.elem_ty {
                    CodegenTy::TypeRef(n) => n.clone(),
                    other => {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(lru_cache) `{}`.put: slot cell type must \
                             be a user-declared struct; got {}",
                            locus_name, other
                        )));
                    }
                };
                let cell_info = self
                    .user_types
                    .get(&cell_name)
                    .cloned()
                    .ok_or_else(|| CodegenError::Unsupported(format!(
                        "@form(lru_cache) `{}`.put: cell type `{}` \
                         unregistered",
                        locus_name, cell_name
                    )))?;
                let field_name = slot
                    .indexed_by
                    .as_ref()
                    .ok_or_else(|| CodegenError::Unsupported(format!(
                        "@form(lru_cache) `{}`.put: slot missing indexed_by",
                        locus_name
                    )))?
                    .clone();
                let (key_field_idx, _key_ty) = cell_info
                    .fields
                    .get(&field_name)
                    .cloned()
                    .ok_or_else(|| CodegenError::Unsupported(format!(
                        "@form(lru_cache) `{}`.put: indexed-by field `{}` \
                         not on cell `{}`",
                        locus_name, field_name, cell_name
                    )))?;

                let (arg_val, arg_ty) =
                    lower_form_value_arg(self, &args[0], &cell_name, scope)?;
                let expected_value_ty = CodegenTy::TypeRef(cell_name.clone());
                if arg_ty != expected_value_ty {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(lru_cache) `{}`.put arg type mismatch: \
                         expected {}, got {}",
                        locus_name, expected_value_ty, arg_ty
                    )));
                }

                // Deep-copy heap-pointer fields into the receiver
                // locus's __arena before the put — the struct
                // literal lives in the caller's per-call scratch and
                // would dangle on method exit otherwise. Same shape
                // as @form(hashmap).set.
                let dest_arena_field_ptr = self
                    .builder
                    .build_struct_gep(
                        info.struct_ty,
                        locus_self_ptr,
                        info.arena_field_idx,
                        &format!("{}.__arena.for_put.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let ptr_t_for_arena =
                    self.context.ptr_type(AddressSpace::default());
                let dest_arena = self
                    .builder
                    .build_load(
                        ptr_t_for_arena,
                        dest_arena_field_ptr,
                        &format!("{}.__arena.for_put", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .into_pointer_value();
                // Cell single-owner: same rule as hashmap_set —
                // see the comment there.
                // Cell single-owner, part 2 (2026-07-18): walk a
                // stack SNAPSHOT of the value struct, not the
                // source. The anchor walk rewrites heap-pointer
                // fields in place; when the source is a
                // self-storage struct (`m.put(self.rec)`), the
                // store-back would re-point the locus field at the
                // very blob the cell is about to own — the two
                // alias again (in-place field overwrites then
                // mutate the cell, and a later retire of either
                // dangles the other). Snapshotting first leaves the
                // source untouched; entry-block alloca so a hot
                // loop reuses one slot.
                // Scalar-cell fast path: see the hashmap-set twin.
                let arg_val = if cell_tree_has_heap_leaves(
                    &expected_value_ty,
                    &self.user_types,
                    0,
                ) {
                    let snap = self.alloca_in_entry(
                        cell_info.struct_ty.into(),
                        &format!("{}.put.snap", locus_name),
                    )?;
                    let snap_size = cell_info
                        .struct_ty
                        .size_of()
                        .expect("cell struct has known size");
                    self.builder
                        .build_memcpy(
                            snap,
                            8,
                            arg_val.into_pointer_value(),
                            8,
                            snap_size,
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let arg_val: BasicValueEnum = snap.into();
                    let prev_owned = self.cell_owned_clone;
                    self.cell_owned_clone = true;
                    // The cache retires a replaced, evicted or removed
                    // cell's nested blocks, so the cell must own them
                    // (`cell_compound_owner`): a nested block read out of
                    // another cell is copied, never shared.
                    let nested = cell_info
                        .fields
                        .values()
                        .any(|(_, t)| self.record_field_owns_block(t));
                    if nested {
                        self.cell_compound_owner = Some(None);
                    }
                    let walk_res = self.emit_cross_arena_store_deep_copy(
                        arg_val,
                        &expected_value_ty,
                        dest_arena,
                        &format!("{}.lru_put", locus_name),
                    );
                    self.cell_owned_clone = prev_owned;
                    self.cell_compound_owner = None;
                    walk_res?
                } else {
                    let _ = dest_arena; // unused on the scalar path
                    arg_val
                };
                let value_ptr = arg_val.into_pointer_value();
                let key_field_ptr = self
                    .builder
                    .build_struct_gep(
                        cell_info.struct_ty,
                        value_ptr,
                        key_field_idx,
                        &format!("{}.put.key.ptr", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

                // Reclamation (friction sweep 2026-10-12): a replaced
                // cell's blocks retire against the new value, an evicted
                // one's after the locus's `on_evict(k, v)` hook (when it
                // declares one) has seen it — deferred to the activation
                // boundary, as a `@form(hashmap)` cell retires.
                let ptr_t = self.context.ptr_type(AddressSpace::default());
                let i64_t = self.context.i64_type();
                let (desc_ptr, n_desc) = match self.vec_retire_args(&expected_value_ty) {
                    Some((_, d, n)) if n > 0 => (d, n),
                    _ => (ptr_t.const_null(), 0),
                };
                let retire_arena = if n_desc > 0 { dest_arena } else { ptr_t.const_null() };
                let hook = info.user_methods.get("on_evict").copied();
                let evicted_out = match hook {
                    Some(_) => self.alloca_in_entry(
                        cell_info.struct_ty.into(),
                        &format!("{}.put.evicted", locus_name),
                    )?,
                    None => ptr_t.const_null(),
                };
                let put_fn = self
                    .module
                    .get_function("lotus_lru_put_ev")
                    .expect("lotus_lru_put_ev extern declared");
                let evicted = self
                    .builder
                    .build_call(
                        put_fn,
                        &[
                            lru_field_ptr.into(),
                            key_field_ptr.into(),
                            value_ptr.into(),
                            evicted_out.into(),
                            retire_arena.into(),
                            desc_ptr.into(),
                            i64_t.const_int(n_desc as u64, false).into(),
                        ],
                        &format!("{}.put.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_lru_put_ev returns i32")
                    .into_int_value();
                if let Some(hook_fn) = hook {
                    let func = self.current_fn.expect("lru.put inside fn body");
                    let hook_bb = self.context.append_basic_block(func, "lru.put.evict_hook");
                    let cont_bb = self.context.append_basic_block(func, "lru.put.cont");
                    let did = self
                        .builder
                        .build_int_compare(
                            inkwell::IntPredicate::NE,
                            evicted,
                            i32_t.const_int(0, false),
                            &format!("{}.put.evicted.did", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    self.builder
                        .build_conditional_branch(did, hook_bb, cont_bb)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    self.builder.position_at_end(hook_bb);
                    let key_ty = cell_info
                        .fields
                        .get(&field_name)
                        .map(|(_, t)| t.clone())
                        .expect("indexed_by field on cell");
                    let ev_key_ptr = self
                        .builder
                        .build_struct_gep(
                            cell_info.struct_ty,
                            evicted_out,
                            key_field_idx,
                            &format!("{}.put.evicted.key.ptr", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    let llvm_key_ty = self.llvm_basic_type(&key_ty);
                    let ev_key = self
                        .builder
                        .build_load(llvm_key_ty, ev_key_ptr, &format!("{}.put.evicted.key", locus_name))
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    self.emit_set_caller_arena()?;
                    self.builder
                        .build_call(
                            hook_fn,
                            &[locus_self_ptr.into(), ev_key.into(), evicted_out.into()],
                            &format!("{}.on_evict.call", locus_name),
                        )
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    if n_desc > 0 {
                        let retire_fn = self
                            .module
                            .get_function("lotus_lru_retire_value")
                            .expect("lotus_lru_retire_value declared");
                        self.builder
                            .build_call(
                                retire_fn,
                                &[
                                    dest_arena.into(),
                                    evicted_out.into(),
                                    ptr_t.const_null().into(),
                                    desc_ptr.into(),
                                    i64_t.const_int(n_desc as u64, false).into(),
                                ],
                                &format!("{}.put.evicted.retire", locus_name),
                            )
                            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    }
                    self.builder
                        .build_unconditional_branch(cont_bb)
                        .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                    self.builder.position_at_end(cont_bb);
                }
                Ok(Some(None))
            }
            "contains" => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(lru_cache) `{}`.contains: expects 1 arg, \
                         got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let cell_name = match &slot.elem_ty {
                    CodegenTy::TypeRef(n) => n.clone(),
                    _ => {
                        return Err(CodegenError::Unsupported(format!(
                            "@form(lru_cache) `{}`.contains: slot cell type \
                             must be a user-declared struct",
                            locus_name
                        )));
                    }
                };
                let cell_info = self
                    .user_types
                    .get(&cell_name)
                    .cloned()
                    .expect("cell type registered");
                let field_name = slot
                    .indexed_by
                    .as_ref()
                    .expect("indexed_by set on lru_cache slot")
                    .clone();
                let (_, key_codegen_ty) = cell_info
                    .fields
                    .get(&field_name)
                    .cloned()
                    .expect("indexed_by field on cell");

                let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
                if key_ty != key_codegen_ty {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(lru_cache) `{}`.contains: key arg type \
                         mismatch: expected {}, got {}",
                        locus_name, key_codegen_ty, key_ty
                    )));
                }
                let key_alloca =
                    self.alloca_for(&key_codegen_ty, "lru.contains.key.slot")?;
                self.builder
                    .build_store(key_alloca, key_val)
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                let contains_fn = self
                    .module
                    .get_function("lotus_lru_contains")
                    .expect("lotus_lru_contains extern declared");
                let result_i32 = self
                    .builder
                    .build_call(
                        contains_fn,
                        &[lru_field_ptr.into(), key_alloca.into()],
                        &format!("{}.contains.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_lru_contains returns i32")
                    .into_int_value();
                let zero = i32_t.const_int(0, false);
                let result_i1 = self
                    .builder
                    .build_int_compare(
                        inkwell::IntPredicate::NE,
                        result_i32,
                        zero,
                        &format!("{}.contains.bool", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
                Ok(Some(Some((result_i1.into(), CodegenTy::Bool))))
            }
            "len" => {
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "@form(lru_cache) `{}`.len: takes no args, got {}",
                        locus_name,
                        args.len()
                    )));
                }
                let len_fn = self
                    .module
                    .get_function("lotus_lru_len")
                    .expect("lotus_lru_len extern declared");
                let result = self
                    .builder
                    .build_call(
                        len_fn,
                        &[lru_field_ptr.into()],
                        &format!("{}.len.call", locus_name),
                    )
                    .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
                    .try_as_basic_value()
                    .left()
                    .expect("lotus_lru_len returns i64");
                Ok(Some(Some((result, CodegenTy::Int))))
            }
            _ => unreachable!("is_synth guard"),
        }
    }

    /// v1.x-FORM-6: inline-lower the synthesized `@form(lru_cache)`
    /// fallible method `get(k: K) -> S fallible(KeyError)`. Mirrors
    /// `@form(hashmap).get`: materialize the key into an alloca,
    /// arena-allocate a value buffer for the runtime to memcpy the
    /// hit into, call `lotus_lru_get` (which also bumps recency on
    /// a hit), and lazily construct a `KeyError` on the miss path.
    pub(crate) fn try_lower_form_lru_cache_fallible_method(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        method_name: &str,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<Option<FallibleCallResult<'ctx>>, CodegenError> {
        let Some(slot) = info
            .capacity_slots
            .iter()
            .find(|s| s.form == Some(SlotForm::LruCache))
            .cloned()
        else {
            return Ok(None);
        };
        if method_name != "get" && method_name != "remove" {
            return Ok(None);
        }
        if method_name == "remove" {
            return self
                .lower_form_lru_cache_remove(info, locus_self_ptr, locus_name, &slot, args, scope)
                .map(Some);
        }

        let cell_name = match &slot.elem_ty {
            CodegenTy::TypeRef(n) => n.clone(),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "@form(lru_cache) `{}`.get: slot cell type must be a \
                     user-declared struct; got {}",
                    locus_name, other
                )));
            }
        };
        let cell_info = self
            .user_types
            .get(&cell_name)
            .cloned()
            .ok_or_else(|| CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.get: cell type `{}` not registered",
                locus_name, cell_name
            )))?;
        let field_name = slot
            .indexed_by
            .as_ref()
            .ok_or_else(|| CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.get: slot missing indexed_by",
                locus_name
            )))?
            .clone();
        let (_field_idx, key_codegen_ty) = cell_info
            .fields
            .get(&field_name)
            .cloned()
            .ok_or_else(|| CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.get: indexed-by field `{}` not on \
                 cell `{}`",
                locus_name, field_name, cell_name
            )))?;
        if !matches!(key_codegen_ty, CodegenTy::Int | CodegenTy::String) {
            return Err(CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.get: key type {} unsupported; v1 \
                 supports Int and String keys only",
                locus_name, key_codegen_ty
            )));
        }
        let value_codegen_ty = CodegenTy::TypeRef(cell_name.clone());

        let lru_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!("{}.__lru_{}.fallible.ptr", locus_name, slot.name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let payload_ty = CodegenTy::TypeRef("KeyError".to_string());
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.get: expects 1 arg, got {}",
                locus_name,
                args.len()
            )));
        }
        let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
        if key_ty != key_codegen_ty {
            return Err(CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.get: key arg type mismatch: expected \
                 {}, got {}",
                locus_name, key_codegen_ty, key_ty
            )));
        }
        let key_alloca = self.alloca_for(&key_codegen_ty, "lru.get.key.slot")?;
        self.builder
            .build_store(key_alloca, key_val)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let out_err_slot =
            self.alloca_for(&payload_ty, "lru.get.out_err.slot")?;
        let i32_t = self.context.i32_type();
        let zero_i32 = i32_t.const_int(0, false);

        // Surface success value for a TypeRef cell is a pointer to
        // the struct; arena-allocate the buffer the runtime memcpys
        // the hit into, then stash its pointer in the surface slot.
        let cell_struct_size = cell_info
            .struct_ty
            .size_of()
            .expect("cell struct has known size");
        let value_buf_ptr =
            self.arena_alloc(cell_struct_size, "lru.get.value_buf")?;
        let out_val_slot =
            self.alloca_for(&value_codegen_ty, "lru.get.out_val.slot")?;
        self.builder
            .build_store(out_val_slot, value_buf_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let get_fn = self
            .module
            .get_function("lotus_lru_get")
            .expect("lotus_lru_get declared");
        let c_ret = self
            .builder
            .build_call(
                get_fn,
                &[
                    lru_field_ptr.into(),
                    key_alloca.into(),
                    value_buf_ptr.into(),
                ],
                &format!("{}.get.call", locus_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("lotus_lru_get returns i32")
            .into_int_value();

        let is_err = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                c_ret,
                zero_i32,
                &format!("{}.get.is_err", locus_name),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        let func = self
            .current_fn
            .expect("fallible-method call inside fn body");
        let lazy_err_bb =
            self.context.append_basic_block(func, "lru.get.lazy_err");
        let join_bb =
            self.context.append_basic_block(func, "lru.get.lazy_join");
        self.builder
            .build_conditional_branch(is_err, lazy_err_bb, join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(lazy_err_bb);
        let ke_ptr = self.emit_key_error_alloc("missing_key")?;
        self.builder
            .build_store(out_err_slot, ke_ptr)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.builder
            .build_unconditional_branch(join_bb)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;

        self.builder.position_at_end(join_bb);

        Ok(Some(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: Some(out_val_slot),
            out_err_slot,
            success_ty: Some(value_codegen_ty),
            payload_ty,
        }))
    }


    /// `@form(lru_cache).remove(k) -> S fallible(KeyError)` (friction
    /// sweep 2026-10-12: the http Client's connection pool hand-rolled an
    /// LRU because the form had no take-semantics). `lotus_lru_remove`
    /// copies the entry's value into a stack buffer and deletes it; on a
    /// hit the caller gets its OWN copy (in its current arena, as a vec
    /// `pop` hands one back) and the cell's blocks retire, deferred to
    /// the activation boundary as a `@form(hashmap)` remove retires them.
    /// A miss is a `KeyError`.
    fn lower_form_lru_cache_remove(
        &mut self,
        info: &LocusInfo<'ctx>,
        locus_self_ptr: PointerValue<'ctx>,
        locus_name: &str,
        slot: &CapacitySlotLayout,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        let err = |e: inkwell::builder::BuilderError| CodegenError::LlvmEmit(e.to_string());
        let cell_name = match &slot.elem_ty {
            CodegenTy::TypeRef(n) => n.clone(),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "@form(lru_cache) `{}`.remove: slot cell type must be a \
                     user-declared struct; got {}",
                    locus_name, other
                )));
            }
        };
        let cell_info = self.user_types.get(&cell_name).cloned().ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.remove: cell type `{}` not registered",
                locus_name, cell_name
            ))
        })?;
        let field_name = slot.indexed_by.clone().ok_or_else(|| {
            CodegenError::Unsupported(format!("@form(lru_cache) `{}`.remove: slot missing indexed_by", locus_name))
        })?;
        let (_, key_codegen_ty) = cell_info.fields.get(&field_name).cloned().ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.remove: indexed-by field `{}` not on cell `{}`",
                locus_name, field_name, cell_name
            ))
        })?;
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.remove: expects 1 arg, got {}",
                locus_name,
                args.len()
            )));
        }
        let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
        if key_ty != key_codegen_ty {
            return Err(CodegenError::Unsupported(format!(
                "@form(lru_cache) `{}`.remove: key arg type mismatch: expected {}, got {}",
                locus_name, key_codegen_ty, key_ty
            )));
        }
        let value_ty = CodegenTy::TypeRef(cell_name.clone());
        let payload_ty = CodegenTy::TypeRef("KeyError".to_string());
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        let i32_t = self.context.i32_type();
        let i64_t = self.context.i64_type();
        let lru_field_ptr = self
            .builder
            .build_struct_gep(
                info.struct_ty,
                locus_self_ptr,
                slot.struct_field_idx,
                &format!("{}.__lru_{}.remove.ptr", locus_name, slot.name),
            )
            .map_err(err)?;
        let key_alloca = self.alloca_for(&key_codegen_ty, "lru.remove.key.slot")?;
        self.builder.build_store(key_alloca, key_val).map_err(err)?;
        let out_err_slot = self.alloca_for(&payload_ty, "lru.remove.out_err.slot")?;
        let out_val_slot = self.alloca_for(&value_ty, "lru.remove.out_val.slot")?;
        let buf = self.alloca_in_entry(cell_info.struct_ty.into(), &format!("{}.remove.buf", locus_name))?;
        let remove_fn = self.module.get_function("lotus_lru_remove").expect("lotus_lru_remove declared");
        let c_ret = self
            .builder
            .build_call(
                remove_fn,
                &[lru_field_ptr.into(), key_alloca.into(), buf.into()],
                &format!("{}.remove.call", locus_name),
            )
            .map_err(err)?
            .try_as_basic_value()
            .left()
            .expect("lotus_lru_remove returns i32")
            .into_int_value();
        let is_err = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                c_ret,
                i32_t.const_int(0, false),
                &format!("{}.remove.is_err", locus_name),
            )
            .map_err(err)?;
        let func = self.current_fn.expect("fallible-method call inside fn body");
        let ok_bb = self.context.append_basic_block(func, "lru.remove.ok");
        let lazy_err_bb = self.context.append_basic_block(func, "lru.remove.lazy_err");
        let join_bb = self.context.append_basic_block(func, "lru.remove.join");
        self.builder.build_conditional_branch(is_err, lazy_err_bb, ok_bb).map_err(err)?;

        self.builder.position_at_end(ok_bb);
        let dest = self.current_arena_ptr()?;
        let owned = self.emit_owned_store_copy_ptr(buf.into(), &value_ty, dest)?;
        if let Some((_, desc_ptr, n_desc)) = self.vec_retire_args(&value_ty) {
            if n_desc > 0 {
                let arena_field_ptr = self
                    .builder
                    .build_struct_gep(
                        info.struct_ty,
                        locus_self_ptr,
                        info.arena_field_idx,
                        &format!("{}.__arena.for_remove.ptr", locus_name),
                    )
                    .map_err(err)?;
                let lru_arena = self
                    .builder
                    .build_load(ptr_t, arena_field_ptr, &format!("{}.__arena.for_remove", locus_name))
                    .map_err(err)?;
                let retire_fn =
                    self.module.get_function("lotus_lru_retire_value").expect("lotus_lru_retire_value declared");
                self.builder
                    .build_call(
                        retire_fn,
                        &[
                            lru_arena.into(),
                            buf.into(),
                            ptr_t.const_null().into(),
                            desc_ptr.into(),
                            i64_t.const_int(n_desc as u64, false).into(),
                        ],
                        &format!("{}.remove.retire", locus_name),
                    )
                    .map_err(err)?;
            }
        }
        self.builder.build_store(out_val_slot, owned).map_err(err)?;
        self.builder.build_unconditional_branch(join_bb).map_err(err)?;

        self.builder.position_at_end(lazy_err_bb);
        let ke_ptr = self.emit_key_error_alloc("missing_key")?;
        self.builder.build_store(out_err_slot, ke_ptr).map_err(err)?;
        self.builder.build_unconditional_branch(join_bb).map_err(err)?;

        self.builder.position_at_end(join_bb);
        Ok(FallibleCallResult {
            i1_path: is_err,
            out_val_slot: Some(out_val_slot),
            out_err_slot,
            success_ty: Some(value_ty),
            payload_ty,
        })
    }

    /// A `@form(lru_cache)` locus that declares `on_evict(k, v)` hands
    /// every entry it still holds to the hook when it dissolves, after its
    /// `dissolve()` body, least recently used first (spec/forms.md § The
    /// eviction hook): a cell owning a resource outside the arena (an fd)
    /// releases it, as an entry evicted over `cap` does. Each entry is
    /// taken out of the table before the hook sees it, so the table is
    /// empty when the slot is freed. Nothing retires: the cells' blocks
    /// are the locus arena's, freed with it. Emitted at every teardown
    /// spine's Dissolve step; a no-op for any other locus.
    pub(crate) fn emit_lru_evict_remaining(
        &mut self,
        info: &LocusInfo<'ctx>,
        self_ptr: PointerValue<'ctx>,
        locus_name: &str,
    ) -> Result<(), CodegenError> {
        let Some(hook) = info.user_methods.get("on_evict").copied() else {
            return Ok(());
        };
        let err = |e: inkwell::builder::BuilderError| CodegenError::LlvmEmit(e.to_string());
        let ptr_t = self.context.ptr_type(AddressSpace::default());
        for slot in &info.capacity_slots {
            if slot.form != Some(SlotForm::LruCache) {
                continue;
            }
            let CodegenTy::TypeRef(cell_name) = &slot.elem_ty else { continue };
            let Some(cell_info) = self.user_types.get(cell_name).cloned() else { continue };
            let Some((key_idx, key_ty)) =
                slot.indexed_by.as_ref().and_then(|f| cell_info.fields.get(f)).cloned()
            else {
                continue;
            };
            let func = self.current_fn.expect("a teardown spine is emitted inside a fn");
            let lru_ptr = self
                .builder
                .build_struct_gep(
                    info.struct_ty,
                    self_ptr,
                    slot.struct_field_idx,
                    &format!("{}.__lru_{}.dissolve.ptr", locus_name, slot.name),
                )
                .map_err(err)?;
            let held = self.alloca_in_entry(
                cell_info.struct_ty.into(),
                &format!("{}.__lru_{}.dissolve.held", locus_name, slot.name),
            )?;
            let cond_bb = self.context.append_basic_block(func, "lru.dissolve.next");
            let hook_bb = self.context.append_basic_block(func, "lru.dissolve.evict_hook");
            let done_bb = self.context.append_basic_block(func, "lru.dissolve.done");
            self.builder.build_unconditional_branch(cond_bb).map_err(err)?;
            self.builder.position_at_end(cond_bb);
            let pop = self.module.get_function("lotus_lru_pop_lru").expect("lotus_lru_pop_lru declared");
            let took = self
                .builder
                .build_call(pop, &[lru_ptr.into(), held.into()], &format!("{}.lru.dissolve.pop", locus_name))
                .map_err(err)?
                .try_as_basic_value()
                .left()
                .expect("lotus_lru_pop_lru returns i32")
                .into_int_value();
            let any = self
                .builder
                .build_int_compare(
                    inkwell::IntPredicate::NE,
                    took,
                    self.context.i32_type().const_zero(),
                    &format!("{}.lru.dissolve.any", locus_name),
                )
                .map_err(err)?;
            self.builder.build_conditional_branch(any, hook_bb, done_bb).map_err(err)?;
            self.builder.position_at_end(hook_bb);
            let key_ptr = self
                .builder
                .build_struct_gep(cell_info.struct_ty, held, key_idx, &format!("{}.lru.dissolve.key.ptr", locus_name))
                .map_err(err)?;
            let key = self
                .builder
                .build_load(self.llvm_basic_type(&key_ty), key_ptr, &format!("{}.lru.dissolve.key", locus_name))
                .map_err(err)?;
            // The hook runs as a method of the dissolving locus: its
            // caller arena is the locus's own, alive until the spine
            // releases it.
            if !info.arena_elidable {
                let arena_slot = self
                    .builder
                    .build_struct_gep(
                        info.struct_ty,
                        self_ptr,
                        info.arena_field_idx,
                        &format!("{}.lru.dissolve.arena.ptr", locus_name),
                    )
                    .map_err(err)?;
                let arena =
                    self.builder.build_load(ptr_t, arena_slot, &format!("{}.lru.dissolve.arena", locus_name)).map_err(err)?;
                let set = self.module.get_function("lotus_set_caller_arena").expect("lotus_set_caller_arena declared");
                self.builder.build_call(set, &[arena.into()], "set_caller_arena").map_err(err)?;
            }
            self.builder
                .build_call(hook, &[self_ptr.into(), key.into(), held.into()], &format!("{}.on_evict.dissolve", locus_name))
                .map_err(err)?;
            self.builder.build_unconditional_branch(cond_bb).map_err(err)?;
            self.builder.position_at_end(done_bb);
        }
        Ok(())
    }
}
