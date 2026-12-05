//! The `wasm_ffi` integration-test binary: 8 test files of this area, kept
//! where they are (their paths, names and history unchanged) and built as
//! modules of one binary, so the crate links once for the area instead of
//! once per file. Each file is a module; a test's name is `<file>::<fn>`.
//! A new test file joins an area by a line here (and is refused by
//! `every_test_file_is_built` until it does).

#[path = "ffi_basic.rs"]
mod ffi_basic;
#[path = "ffi_string_return.rs"]
mod ffi_string_return;
#[path = "portable_subset.rs"]
mod portable_subset;
#[path = "shadow_capability_lowering.rs"]
mod shadow_capability_lowering;
#[path = "target_lifecycle_cells.rs"]
mod target_lifecycle_cells;
#[path = "wasm_libc_brk.rs"]
mod wasm_libc_brk;
#[path = "wasm_import_backstop.rs"]
mod wasm_import_backstop;
#[path = "wasm_target.rs"]
mod wasm_target;
#[path = "ws1_ffi_handle_reassign.rs"]
mod ws1_ffi_handle_reassign;
