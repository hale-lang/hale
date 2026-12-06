//! `std::crypto::*` path-call lowering.

use hale_syntax::ast::Expr;
use hale_types::stdlib_surface::IntrinsicId;
use inkwell::values::BasicValueEnum;

use crate::codegen::{
    CodegenError, CodegenTy, Cx, FallibleCallResult, Scope,
};

pub(crate) trait CryptoStdlib<'ctx> {
    fn lower_std_crypto_sha1(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_sha256(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_sha256_raw(
        &mut self,
        id: IntrinsicId,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_sha256_file_fallible(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError>;

    fn lower_std_crypto_hmac_sha256(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_sha512(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_hmac_sha512(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_crc32(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;


    fn lower_std_crypto_ecdsa_p256_sign_fallible(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError>;

    fn lower_std_crypto_ecdsa_p256_verify(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_ed25519_public_key(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_ed25519_sign_fallible(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError>;

    fn lower_std_crypto_ed25519_verify(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_bytes_to_bytes(
        &mut self,
        id: IntrinsicId,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_verify(
        &mut self,
        id: IntrinsicId,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_secp256k1_recover_raw(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError>;

    fn lower_std_crypto_rsa_pss_sha256_sign_fallible(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError>;

}

impl<'ctx, 'p> Cx<'ctx, 'p> {
    /// Lower `args` (each Bytes, a view unpacked) for `std::crypto::<surface>`
    /// (or `std::<surface>`, when `surface` names its namespace:
    /// `io::tls::__connect_opts`), whose parameters `names` are.
    fn lower_crypto_bytes_args(
        &mut self,
        surface: &str,
        names: &[&str],
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<Vec<BasicValueEnum<'ctx>>, CodegenError> {
        let ns = if surface.contains("::") { "" } else { "crypto::" };
        if args.len() != names.len() {
            return Err(CodegenError::Unsupported(format!(
                "std::{ns}{surface} takes {} args ({}), got {}",
                names.len(),
                names.join(", "),
                args.len()
            )));
        }
        let mut vals = Vec::with_capacity(names.len());
        for (arg, name) in args.iter().zip(names) {
            let (v, ty) = self.lower_expr(arg, scope)?;
            if !matches!(ty, CodegenTy::Bytes | CodegenTy::BytesView) {
                return Err(CodegenError::Unsupported(format!(
                    "std::{ns}{surface}: {name} must be Bytes, got {ty}"
                )));
            }
            vals.push(self.unpack_view_if_needed(v, &ty)?);
        }
        Ok(vals)
    }

    /// Call the runtime's `c_fn` on `vals`, the result a pointer or an i64.
    fn call_crypto_runtime(
        &mut self,
        c_fn: &str,
        vals: &[inkwell::values::BasicMetadataValueEnum<'ctx>],
        label: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let f = self
            .module
            .get_function(c_fn)
            .unwrap_or_else(|| panic!("{c_fn} declared"));
        Ok(self
            .builder
            .build_call(f, vals, label)
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("returns a value"))
    }
}

impl<'ctx, 'p> CryptoStdlib<'ctx> for Cx<'ctx, 'p> {
    /// ws-echo `sha1-base64-missing`: lower
    /// `std::crypto::sha1(b: Bytes) -> Bytes`. Returns a 20-byte
    /// digest. Stand-alone implementation in the C runtime per
    /// RFC 3174 — no OpenSSL dependency. Anchored in the
    /// program-lifetime payload arena.
    fn lower_std_crypto_sha1(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::sha1 takes 1 arg (b), got {}",
                args.len()
            )));
        }
        let (b_val, b_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(b_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::sha1: b must be Bytes, got {}",
                b_ty
            )));
        }
        let b_val = self.unpack_view_if_needed(b_val, &b_ty)?;
        let f = self
            .module
            .get_function("lotus_crypto_sha1")
            .expect("lotus_crypto_sha1 declared");
        let call = self
            .builder
            .build_call(f, &[b_val.into()], "sha1.ret")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let ptr = call
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        Ok((ptr, CodegenTy::Bytes))
    }

    /// C3 (pond follow-up): lower
    /// `std::crypto::sha256(b: Bytes) -> Bytes`. Returns a 32-byte
    /// digest per FIPS 180-4. Stand-alone implementation in the
    /// C runtime — no libcrypto dependency. Anchored in the
    /// program-lifetime payload arena. Drops pond/crypto's
    /// ~140-line pure-Hale O(N²) sha256.hl.
    fn lower_std_crypto_sha256(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::sha256 takes 1 arg (b), got {}",
                args.len()
            )));
        }
        let (b_val, b_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(b_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::sha256: b must be Bytes, got {}",
                b_ty
            )));
        }
        let b_val = self.unpack_view_if_needed(b_val, &b_ty)?;
        let f = self
            .module
            .get_function("lotus_crypto_sha256")
            .expect("lotus_crypto_sha256 declared");
        let call = self
            .builder
            .build_call(f, &[b_val.into()], "sha256.ret")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let ptr = call
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        Ok((ptr, CodegenTy::Bytes))
    }

    /// The `std::crypto::Sha256` locus's primitives: `__sha256_new() ->
    /// Int`, `__sha256_update(handle, b) -> Int`, `__sha256_finish(handle)
    /// -> Bytes` (the 32-byte digest; the context starts over) and
    /// `__sha256_free(handle) -> Int`. The handle is the C context's
    /// pointer as an i64, passed to the runtime as one.
    fn lower_std_crypto_sha256_raw(
        &mut self,
        id: IntrinsicId,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        let (surface, c_fn, arity) = match id {
            IntrinsicId::CryptoSha256NewRaw => ("__sha256_new", "lotus_crypto_sha256_new", 0),
            IntrinsicId::CryptoSha256UpdateRaw => {
                ("__sha256_update", "lotus_crypto_sha256_update", 2)
            }
            IntrinsicId::CryptoSha256FinishRaw => {
                ("__sha256_finish", "lotus_crypto_sha256_finish", 1)
            }
            IntrinsicId::CryptoSha256FreeRaw => ("__sha256_free", "lotus_crypto_sha256_free", 1),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "not a std::crypto::Sha256 primitive: {other:?}"
                )))
            }
        };
        if args.len() != arity {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::{surface} takes {arity} args, got {}",
                args.len()
            )));
        }
        let mut call_args: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = Vec::new();
        if arity >= 1 {
            let (h, ty) = self.lower_expr(&args[0], scope)?;
            if ty != CodegenTy::Int {
                return Err(CodegenError::Unsupported(format!(
                    "std::crypto::{surface}: handle must be Int, got {ty}"
                )));
            }
            call_args.push(h.into());
        }
        if arity == 2 {
            let (b, ty) = self.lower_expr(&args[1], scope)?;
            if !matches!(ty, CodegenTy::Bytes | CodegenTy::BytesView) {
                return Err(CodegenError::Unsupported(format!(
                    "std::crypto::{surface}: b must be Bytes, got {ty}"
                )));
            }
            call_args.push(self.unpack_view_if_needed(b, &ty)?.into());
        }
        let f = self
            .module
            .get_function(c_fn)
            .unwrap_or_else(|| panic!("{c_fn} declared"));
        let v = self
            .builder
            .build_call(f, &call_args, "sha256.raw")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("returns a value");
        let ty = if id == IntrinsicId::CryptoSha256FinishRaw {
            CodegenTy::Bytes
        } else {
            CodegenTy::Int
        };
        Ok((v, ty))
    }

    /// `std::crypto::sha256_file(path: String) -> Bytes fallible(IoError)`:
    /// the file read in fixed-size blocks through the SHA-256 core, so
    /// memory stays one block whatever the file's size. NULL from the
    /// runtime is the failure, errno its kind, the path its detail.
    fn lower_std_crypto_sha256_file_fallible(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::sha256_file takes 1 arg (path), got {}",
                args.len()
            )));
        }
        let (path_val, path_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(path_ty, CodegenTy::String | CodegenTy::StringView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::sha256_file: path must be String, got {path_ty}"
            )));
        }
        let path_val = self.unpack_view_if_needed(path_val, &path_ty)?;
        let f = self
            .module
            .get_function("lotus_crypto_sha256_file")
            .expect("lotus_crypto_sha256_file declared");
        let out = self
            .builder
            .build_call(f, &[path_val.into()], "sha256_file.ret")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("returns ptr")
            .into_pointer_value();
        let is_err = self
            .builder
            .build_is_null(out, "sha256_file.is_err")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        self.complete_io_fallible_call(
            is_err,
            path_val,
            Some((out.into(), CodegenTy::Bytes)),
            "crypto.sha256_file",
        )
    }

    /// C3 (pond follow-up): lower
    /// `std::crypto::hmac_sha256(key: Bytes, msg: Bytes) -> Bytes`.
    /// Returns the 32-byte HMAC tag per RFC 2104. Anchored in
    /// the payload arena. Drops pond/crypto's hmac.hl wrapper.
    fn lower_std_crypto_hmac_sha256(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        if args.len() != 2 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::hmac_sha256 takes 2 args (key, msg), got {}",
                args.len()
            )));
        }
        let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(key_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::hmac_sha256: key must be Bytes, got {}",
                key_ty
            )));
        }
        let key_val = self.unpack_view_if_needed(key_val, &key_ty)?;
        let (msg_val, msg_ty) = self.lower_expr(&args[1], scope)?;
        if !matches!(msg_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::hmac_sha256: msg must be Bytes, got {}",
                msg_ty
            )));
        }
        let msg_val = self.unpack_view_if_needed(msg_val, &msg_ty)?;
        let f = self
            .module
            .get_function("lotus_crypto_hmac_sha256")
            .expect("lotus_crypto_hmac_sha256 declared");
        let call = self
            .builder
            .build_call(
                f,
                &[key_val.into(), msg_val.into()],
                "hmac_sha256.ret",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let ptr = call
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        Ok((ptr, CodegenTy::Bytes))
    }

    /// `std::crypto::sha512(b: Bytes) -> Bytes`. Returns a 64-byte digest
    /// per FIPS 180-4 — the 64-bit-word sibling of `sha256`. Hand-rolled in
    /// the C runtime (no libcrypto), anchored in the payload arena.
    fn lower_std_crypto_sha512(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::sha512 takes 1 arg (b), got {}",
                args.len()
            )));
        }
        let (b_val, b_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(b_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::sha512: b must be Bytes, got {}",
                b_ty
            )));
        }
        let b_val = self.unpack_view_if_needed(b_val, &b_ty)?;
        let f = self
            .module
            .get_function("lotus_crypto_sha512")
            .expect("lotus_crypto_sha512 declared");
        let call = self
            .builder
            .build_call(f, &[b_val.into()], "sha512.ret")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let ptr = call
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        Ok((ptr, CodegenTy::Bytes))
    }

    /// 2026-06-25 ((a downstream app)): lower
    /// `std::crypto::hmac_sha512(key: Bytes, msg: Bytes) -> Bytes`.
    /// Returns the 64-byte HMAC tag per RFC 2104 — the sibling of
    /// `hmac_sha256`, with SHA-512 as the inner hash (128-byte block).
    fn lower_std_crypto_hmac_sha512(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        if args.len() != 2 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::hmac_sha512 takes 2 args (key, msg), got {}",
                args.len()
            )));
        }
        let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(key_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::hmac_sha512: key must be Bytes, got {}",
                key_ty
            )));
        }
        let key_val = self.unpack_view_if_needed(key_val, &key_ty)?;
        let (msg_val, msg_ty) = self.lower_expr(&args[1], scope)?;
        if !matches!(msg_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::hmac_sha512: msg must be Bytes, got {}",
                msg_ty
            )));
        }
        let msg_val = self.unpack_view_if_needed(msg_val, &msg_ty)?;
        let f = self
            .module
            .get_function("lotus_crypto_hmac_sha512")
            .expect("lotus_crypto_hmac_sha512 declared");
        let call = self
            .builder
            .build_call(
                f,
                &[key_val.into(), msg_val.into()],
                "hmac_sha512.ret",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let ptr = call
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        Ok((ptr, CodegenTy::Bytes))
    }

    /// 2026-05-27: lower
    /// `std::crypto::crc32(b: Bytes) -> Int`. IEEE 802.3
    /// reversed polynomial (`0xEDB88320`), init `0xFFFFFFFF`,
    /// final XOR `0xFFFFFFFF` — the variant zlib's `crc32()`
    /// and Python's `binascii.crc32` return. Returns the
    /// 4-byte checksum as `Int` (caller casts/compares as
    /// needed). Non-fallible, no arena allocation.
    fn lower_std_crypto_crc32(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        if args.len() != 1 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::crc32 takes 1 arg (b), got {}",
                args.len()
            )));
        }
        let (b_val, b_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(b_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::crc32: b must be Bytes, got {}",
                b_ty
            )));
        }
        let b_val = self.unpack_view_if_needed(b_val, &b_ty)?;
        let f = self
            .module
            .get_function("lotus_crypto_crc32")
            .expect("lotus_crypto_crc32 declared");
        let call = self
            .builder
            .build_call(f, &[b_val.into()], "crc32.ret")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let iv = call
            .try_as_basic_value()
            .left()
            .expect("returns i64");
        Ok((iv, CodegenTy::Int))
    }

    /// a downstream handoff (2026-06-02, fallible 2026-06-04): lower
    /// `std::crypto::ecdsa_p256_sign(key: Bytes, message: Bytes) ->
    /// Bytes fallible(CryptoError)`. ES256 — SHA-256 the message, ECDSA
    /// over P-256, the 64-byte raw r‖s signature (JWS/COSE form). `key`
    /// is a PEM EC private key (SEC1 or PKCS#8). Calls the
    /// NULL-returning runtime symbol; a NULL result (bad/unparseable key,
    /// non-P-256 curve, signing failure) becomes a `CryptoError { kind:
    /// "ecdsa_p256_sign", detail: "signing failed (bad key or non-P-256
    /// curve)" }`. Backed by OpenSSL in lotus_tls.c. Its one mode since
    /// F.40 phase 4, S5: the bare form that answered an empty Bytes is
    /// gone.
    fn lower_std_crypto_ecdsa_p256_sign_fallible(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        if args.len() != 2 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::ecdsa_p256_sign takes 2 args (key, message), got {}",
                args.len()
            )));
        }
        let (key_val, key_ty) = self.lower_expr(&args[0], scope)?;
        if !matches!(key_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::ecdsa_p256_sign: key must be Bytes, got {}",
                key_ty
            )));
        }
        let (msg_val, msg_ty) = self.lower_expr(&args[1], scope)?;
        if !matches!(msg_ty, CodegenTy::Bytes | CodegenTy::BytesView) {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::ecdsa_p256_sign: message must be Bytes, got {}",
                msg_ty
            )));
        }
        let key_val = self.unpack_view_if_needed(key_val, &key_ty)?;
        let msg_val = self.unpack_view_if_needed(msg_val, &msg_ty)?;
        // the signature lives in the caller's arena
        self.emit_set_caller_arena()?;
        let f = self
            .module
            .get_function("lotus_crypto_ecdsa_p256_sign_or_null")
            .expect("lotus_crypto_ecdsa_p256_sign_or_null declared");
        let sig_ptr = self
            .builder
            .build_call(
                f,
                &[key_val.into(), msg_val.into()],
                "ecdsa.sign.or_null",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        // is_err = (sig_ptr == null)
        let is_err = self
            .builder
            .build_is_null(sig_ptr.into_pointer_value(), "ecdsa.sign.is_err")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let detail_ptr =
            self.global_string("signing failed (bad key or non-P-256 curve)");
        self.complete_crypto_fallible_call(
            is_err,
            detail_ptr.into(),
            "ecdsa_p256_sign",
            Some((sig_ptr, CodegenTy::Bytes)),
            "crypto.ecdsa_p256_sign",
        )
    }

    /// a downstream handoff (2026-06-02): lower
    /// `std::crypto::ecdsa_p256_verify(pubkey: Bytes, message: Bytes,
    /// sig: Bytes) -> Bool`. `pubkey` is a PEM SPKI EC public key;
    /// `sig` is the 64-byte raw r‖s. SHA-256 + ECDSA verify in
    /// lotus_tls.c (OpenSSL). The C fn returns i64 1/0; narrow to i1.
    fn lower_std_crypto_ecdsa_p256_verify(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        if args.len() != 3 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::ecdsa_p256_verify takes 3 args (pubkey, \
                 message, sig), got {}",
                args.len()
            )));
        }
        let mut vals = Vec::with_capacity(3);
        for (i, name) in ["pubkey", "message", "sig"].iter().enumerate() {
            let (v, ty) = self.lower_expr(&args[i], scope)?;
            if !matches!(ty, CodegenTy::Bytes | CodegenTy::BytesView) {
                return Err(CodegenError::Unsupported(format!(
                    "std::crypto::ecdsa_p256_verify: {} must be Bytes, got {}",
                    name, ty
                )));
            }
            vals.push(self.unpack_view_if_needed(v, &ty)?);
        }
        let f = self
            .module
            .get_function("lotus_crypto_ecdsa_p256_verify")
            .expect("lotus_crypto_ecdsa_p256_verify declared");
        let call = self
            .builder
            .build_call(
                f,
                &[vals[0].into(), vals[1].into(), vals[2].into()],
                "ecdsa.verify.ret",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let iv = call
            .try_as_basic_value()
            .left()
            .expect("returns i64")
            .into_int_value();
        // i64 (1/0) -> i1 Bool.
        let b = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::NE,
                iv,
                self.context.i64_type().const_zero(),
                "ecdsa.verify.bool",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        Ok((b.into(), CodegenTy::Bool))
    }

    /// `std::crypto::__ed25519_public_key(seed: Bytes) -> Bytes`: the
    /// 32-byte Ed25519 public key of a 32-byte seed, or an empty Bytes
    /// for any other length — `ed25519_keypair`'s body (`crypto.hl`)
    /// refuses that with its CryptoError.
    fn lower_std_crypto_ed25519_public_key(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        let vals = self.lower_crypto_bytes_args("__ed25519_public_key", &["seed"], args, scope)?;
        let f = self
            .module
            .get_function("lotus_ed25519_public_key")
            .expect("lotus_ed25519_public_key declared");
        let v = self
            .builder
            .build_call(f, &[vals[0].into()], "ed25519.public_key")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        Ok((v, CodegenTy::Bytes))
    }

    /// `std::crypto::ed25519_sign(secret: Bytes, message: Bytes) -> Bytes
    /// fallible(CryptoError)`: the 64-byte RFC 8032 signature. `secret` is
    /// the 32-byte seed or the 64-byte seed + public key; a NULL from the
    /// runtime (any other length, or a public half that is not the
    /// seed's) is `CryptoError { kind: "ed25519_sign", detail }`.
    fn lower_std_crypto_ed25519_sign_fallible(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        let vals = self.lower_crypto_bytes_args("ed25519_sign", &["secret", "message"], args, scope)?;
        let f = self
            .module
            .get_function("lotus_ed25519_sign_or_null")
            .expect("lotus_ed25519_sign_or_null declared");
        let sig_ptr = self
            .builder
            .build_call(f, &[vals[0].into(), vals[1].into()], "ed25519.sign.or_null")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("returns ptr");
        let is_err = self
            .builder
            .build_is_null(sig_ptr.into_pointer_value(), "ed25519.sign.is_err")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let detail_ptr = self.global_string(
            "the secret key is neither a 32-byte seed nor a 64-byte seed and its public key",
        );
        self.complete_crypto_fallible_call(
            is_err,
            detail_ptr.into(),
            "ed25519_sign",
            Some((sig_ptr, CodegenTy::Bytes)),
            "crypto.ed25519_sign",
        )
    }

    /// `std::crypto::ed25519_verify(public: Bytes, message: Bytes,
    /// signature: Bytes) -> Bool`: RFC 8032 verification (S < L enforced);
    /// a public key that is not 32 bytes or a signature that is not 64 is
    /// `false`. The C fn returns i64 1/0; narrowed to i1.
    fn lower_std_crypto_ed25519_verify(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        let vals =
            self.lower_crypto_bytes_args("ed25519_verify", &["public", "message", "signature"], args, scope)?;
        let f = self
            .module
            .get_function("lotus_ed25519_verify")
            .expect("lotus_ed25519_verify declared");
        let iv = self
            .builder
            .build_call(f, &[vals[0].into(), vals[1].into(), vals[2].into()], "ed25519.verify.ret")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?
            .try_as_basic_value()
            .left()
            .expect("returns i64")
            .into_int_value();
        let b = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::NE,
                iv,
                self.context.i64_type().const_zero(),
                "ed25519.verify.bool",
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        Ok((b.into(), CodegenTy::Bool))
    }

    /// The stdlib rows that take Bytes and answer Bytes through one
    /// runtime call, the result in the caller's arena: one table for every
    /// namespace, so a primitive whose surface is a Hale body over it needs
    /// no lowering of its own (an integer crosses as 64-bit little-endian
    /// Bytes). `std::crypto`'s `hmac_sha384(key, message)` (the 48-byte RFC
    /// 4231 tag), `keccak256(b)` (32 bytes, Keccak's padding, not
    /// SHA3-256's), the secp256k1 primitives `__secp256k1_public_key(secret)`
    /// and `__secp256k1_sign(secret, digest)`, which answer the result or a
    /// one-byte failure code `crypto.hl`'s bodies read, and spec/crypto.md's
    /// Monocypher primitives; `std::io::tls`'s options-taking connects and
    /// peer readers (`io_tls.hl`) and its server handshake
    /// (`io_tcp_serve.hl`).
    fn lower_std_crypto_bytes_to_bytes(
        &mut self,
        id: IntrinsicId,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        let (surface, names, c_fn): (&str, &[&str], &str) = match id {
            IntrinsicId::CryptoHmacSha384 => ("hmac_sha384", &["key", "message"], "lotus_crypto_hmac_sha384"),
            IntrinsicId::CryptoKeccak256 => ("keccak256", &["b"], "lotus_crypto_keccak256"),
            IntrinsicId::CryptoSecp256k1PublicKeyRaw => {
                ("__secp256k1_public_key", &["secret"], "lotus_crypto_secp256k1_public_key")
            }
            IntrinsicId::CryptoSecp256k1SignRaw => {
                ("__secp256k1_sign", &["secret", "digest"], "lotus_crypto_secp256k1_sign")
            }
            // spec/crypto.md's Monocypher primitives (`lotus_monocypher.c`):
            // Bytes in, Bytes out (an integer crosses as 64-bit little-endian
            // Bytes), a refused input an empty Bytes `crypto_monocypher.hl`'s
            // bodies never pass and turn into a CryptoError
            IntrinsicId::CryptoXchacha20poly1305SealRaw => (
                "__xchacha20poly1305_seal",
                &["key", "nonce", "plaintext", "ad"],
                "lotus_aead_xchacha20poly1305_seal",
            ),
            IntrinsicId::CryptoXchacha20poly1305OpenRaw => (
                "__xchacha20poly1305_open",
                &["key", "nonce", "sealed", "ad"],
                "lotus_aead_xchacha20poly1305_open",
            ),
            IntrinsicId::CryptoBlake2bRaw => ("__blake2b", &["key", "message", "size"], "lotus_blake2b"),
            IntrinsicId::CryptoArgon2idRaw => {
                ("__argon2id", &["password", "salt", "key", "ad", "params"], "lotus_argon2id")
            }
            IntrinsicId::CryptoX25519PublicKeyRaw => {
                ("__x25519_public_key", &["secret"], "lotus_x25519_public_key")
            }
            IntrinsicId::CryptoX25519Raw => ("__x25519", &["secret", "public"], "lotus_x25519"),
            // `std::io::tls::Options` (`io_tls.hl`, `lotus_tls.c`): a
            // connect's or an upgrade's answer is a status byte, then the
            // handle or the IoError's errno, kind and detail, which the
            // Hale bodies turn into the fallible result
            IntrinsicId::IoTlsConnectOptsRaw => (
                "io::tls::__connect_opts",
                &["host", "port", "timeout", "options"],
                "lotus_tls_connect_opts",
            ),
            IntrinsicId::IoTlsUpgradeOptsRaw => (
                "io::tls::__upgrade_opts",
                &["fd", "host", "verify", "options"],
                "lotus_tls_upgrade_opts",
            ),
            // the server's handshake on an accepted fd (`ServerOptions`,
            // io_tcp_serve.hl), answered as a connect is
            IntrinsicId::IoTlsAcceptOptsRaw => (
                "io::tls::__accept_opts",
                &["fd", "timeout", "options"],
                "lotus_tls_accept_opts",
            ),
            // a TLS Stream's read (io_tcp.hl): status 0 and the bytes, 2
            // the end, 3 the recv timeout, or 1 and the IoError
            IntrinsicId::IoTlsRecvStatusRaw => ("io::tls::__recv_status", &["handle", "max"], "lotus_tls_recv_status"),
            IntrinsicId::IoTlsPeerCertSha256Raw => {
                ("io::tls::__peer_cert_sha256", &["handle"], "lotus_tls_peer_cert_sha256")
            }
            IntrinsicId::IoTlsAlpnSelectedRaw => ("io::tls::__alpn_selected", &["handle"], "lotus_tls_alpn_selected"),
            // ML-KEM / ML-DSA (`lotus_pqc.c`, F.67): the parameter set's
            // number first, as 64-bit little-endian Bytes; `__mldsa_verify`
            // answers one byte, 1 for a signature that verifies
            IntrinsicId::CryptoMlkemKeygenRaw => ("__mlkem_keygen", &["set", "seed"], "lotus_mlkem_keygen"),
            IntrinsicId::CryptoMlkemEncapsRaw => ("__mlkem_encaps", &["set", "ek", "m"], "lotus_mlkem_encaps"),
            IntrinsicId::CryptoMlkemDecapsRaw => ("__mlkem_decaps", &["set", "dk", "ct"], "lotus_mlkem_decaps"),
            IntrinsicId::CryptoMldsaKeygenRaw => ("__mldsa_keygen", &["set", "seed"], "lotus_mldsa_keygen"),
            IntrinsicId::CryptoMldsaSignRaw => {
                ("__mldsa_sign", &["set", "sk", "message", "context", "rnd"], "lotus_mldsa_sign")
            }
            IntrinsicId::CryptoMldsaVerifyRaw => {
                ("__mldsa_verify", &["set", "pk", "message", "context", "signature"], "lotus_mldsa_verify")
            }
            // SLH-DSA (`lotus_slhdsa.c`): the same shape, the parameter
            // set's number (FIPS 205 Table 2's SHA2 row) first
            IntrinsicId::CryptoSlhdsaKeygenRaw => ("__slhdsa_keygen", &["set", "seed"], "lotus_slhdsa_keygen"),
            IntrinsicId::CryptoSlhdsaSignRaw => {
                ("__slhdsa_sign", &["set", "sk", "message", "context", "addrnd"], "lotus_slhdsa_sign")
            }
            IntrinsicId::CryptoSlhdsaVerifyRaw => {
                ("__slhdsa_verify", &["set", "pk", "message", "context", "signature"], "lotus_slhdsa_verify")
            }
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "not a Bytes-to-Bytes stdlib row: {other:?}"
                )))
            }
        };
        let vals = self.lower_crypto_bytes_args(surface, names, args, scope)?;
        let vals: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = vals.iter().map(|v| (*v).into()).collect();
        self.emit_set_caller_arena()?;
        let v = self.call_crypto_runtime(c_fn, &vals, surface)?;
        Ok((v, CodegenTy::Bytes))
    }

    /// The verifications that take three Bytes and answer Bool:
    /// `rsa_pss_sha256_verify(public, message, signature)` and
    /// `secp256k1_verify(public, digest, signature)`. The C fn returns i64
    /// 1/0; narrowed to i1.
    fn lower_std_crypto_verify(
        &mut self,
        id: IntrinsicId,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        let (surface, names, c_fn): (&str, &[&str], &str) = match id {
            IntrinsicId::CryptoRsaPssSha256Verify => (
                "rsa_pss_sha256_verify",
                &["public", "message", "signature"],
                "lotus_crypto_rsa_pss_sha256_verify",
            ),
            IntrinsicId::CryptoSecp256k1Verify => {
                ("secp256k1_verify", &["public", "digest", "signature"], "lotus_crypto_secp256k1_verify")
            }
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "not a std::crypto verification: {other:?}"
                )))
            }
        };
        let vals = self.lower_crypto_bytes_args(surface, names, args, scope)?;
        let vals: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = vals.iter().map(|v| (*v).into()).collect();
        let iv = self.call_crypto_runtime(c_fn, &vals, surface)?.into_int_value();
        let b = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::NE,
                iv,
                self.context.i64_type().const_zero(),
                &format!("{surface}.bool"),
            )
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        Ok((b.into(), CodegenTy::Bool))
    }

    /// `std::crypto::__secp256k1_recover(digest: Bytes, r: Bytes, s: Bytes,
    /// recovery_id: Int) -> Bytes`: the 65-byte public key, or a one-byte
    /// failure code `secp256k1_recover`'s body (`crypto.hl`) reads.
    fn lower_std_crypto_secp256k1_recover_raw(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<(BasicValueEnum<'ctx>, CodegenTy), CodegenError> {
        if args.len() != 4 {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::__secp256k1_recover takes 4 args (digest, r, s, recovery_id), got {}",
                args.len()
            )));
        }
        let mut vals: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = self
            .lower_crypto_bytes_args("__secp256k1_recover", &["digest", "r", "s"], &args[..3], scope)?
            .iter()
            .map(|v| (*v).into())
            .collect();
        let (id, ty) = self.lower_expr(&args[3], scope)?;
        if ty != CodegenTy::Int {
            return Err(CodegenError::Unsupported(format!(
                "std::crypto::__secp256k1_recover: recovery_id must be Int, got {ty}"
            )));
        }
        vals.push(id.into());
        self.emit_set_caller_arena()?;
        let v = self.call_crypto_runtime("lotus_crypto_secp256k1_recover", &vals, "secp256k1.recover")?;
        Ok((v, CodegenTy::Bytes))
    }


    /// `std::crypto::rsa_pss_sha256_sign(key: Bytes, message: Bytes) ->
    /// Bytes fallible(CryptoError)` (GH #1929): RSASSA-PSS over SHA-256,
    /// MGF1-SHA256, a 32-byte salt; `key` a PEM RSA private key, PKCS#8
    /// or PKCS#1. A NULL from the runtime (a PEM it cannot read, an
    /// encrypted one, a key that is not RSA, a modulus too small) is
    /// `CryptoError { kind: "rsa_pss_sha256_sign", detail }`, the detail
    /// naming nothing of the key.
    fn lower_std_crypto_rsa_pss_sha256_sign_fallible(
        &mut self,
        args: &[Expr],
        scope: &Scope<'ctx>,
    ) -> Result<FallibleCallResult<'ctx>, CodegenError> {
        let vals = self.lower_crypto_bytes_args("rsa_pss_sha256_sign", &["key", "message"], args, scope)?;
        // the signature lives in the caller's arena
        self.emit_set_caller_arena()?;
        let sig_ptr = self.call_crypto_runtime(
            "lotus_crypto_rsa_pss_sha256_sign_or_null",
            &[vals[0].into(), vals[1].into()],
            "rsa_pss.sign.or_null",
        )?;
        let is_err = self
            .builder
            .build_is_null(sig_ptr.into_pointer_value(), "rsa_pss.sign.is_err")
            .map_err(|e| CodegenError::LlvmEmit(e.to_string()))?;
        let detail_ptr = self.global_string(
            "signing failed (not an unencrypted PEM RSA private key, or a modulus too small for PSS)",
        );
        self.complete_crypto_fallible_call(
            is_err,
            detail_ptr.into(),
            "rsa_pss_sha256_sign",
            Some((sig_ptr, CodegenTy::Bytes)),
            "crypto.rsa_pss_sha256_sign",
        )
    }
}
