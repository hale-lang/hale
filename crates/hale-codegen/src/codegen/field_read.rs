//! A representation invariant can hold even if a program only constructs
//! a receiver. Retain the actual GEP + load used by field expressions in
//! that case too. The function has private linkage and may be inlined.
use super::*;

impl<'ctx, 'p> Cx<'ctx, 'p> {
    pub(super) fn declare_field_reads(&mut self) -> Result<(), CodegenError> {
        if self.read_roots.is_empty() {
            return Ok(());
        }
        let builder = self.context.create_builder();
        let word = self.context.i64_type();
        let ptr = self.context.ptr_type(AddressSpace::default());
        let ty = word.fn_type(&[ptr.into()], false);
        let err = |e: inkwell::builder::BuilderError| CodegenError::LlvmEmit(e.to_string());
        for (locus, info) in &self.user_loci {
            for (field, (index, kind)) in &info.fields {
                let Some((bits, false)) = kind.machine_int() else {
                    continue;
                };
                let symbol = hale_types::proof::read_symbol(locus, field);
                if !self.read_roots.contains(&symbol) {
                    continue;
                }
                if self.module.get_function(&symbol).is_some()
                    || self.module.get_global(&symbol).is_some()
                {
                    return Err(CodegenError::Unsupported(format!(
                        "duplicate field reader {symbol}"
                    )));
                }
                let f = self.module.add_function(&symbol, ty, None);
                builder.position_at_end(self.context.append_basic_block(f, "entry"));
                let base = f.get_nth_param(0).unwrap().into_pointer_value();
                let addr = builder
                    .build_struct_gep(info.struct_ty, base, *index, "field")
                    .map_err(err)?;
                let value = builder
                    .build_load(self.context.custom_width_int_type(bits), addr, "read")
                    .map_err(err)?
                    .into_int_value();
                let value = if bits == 64 {
                    value
                } else {
                    builder
                        .build_int_z_extend(value, word, "unsigned")
                        .map_err(err)?
                };
                builder.build_return(Some(&value)).map_err(err)?;
                self.field_reads.insert((locus.clone(), field.clone()), f);
            }
        }
        Ok(())
    }

    pub(super) fn projected_read(
        &self,
        locus: &str,
        field: &str,
        base: PointerValue<'ctx>,
        kind: &CodegenTy,
    ) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
        if self.field_reads.is_empty() {
            return Ok(None);
        }
        let Some(f) = self.field_reads.get(&(locus.to_owned(), field.to_owned())) else {
            return Ok(None);
        };
        let call = self
            .builder
            .build_call(*f, &[base.into()], "field.read")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let value = call
            .try_as_basic_value()
            .left()
            .expect("unsigned field")
            .into_int_value();
        let (bits, _) = kind.machine_int().expect("integer field");
        if bits == 64 {
            return Ok(Some(value.into()));
        }
        let ty = self.context.custom_width_int_type(bits);
        let result = self
            .builder
            .build_int_truncate(value, ty, "narrow")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        Ok(Some(result.into()))
    }
}
