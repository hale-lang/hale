//! The `check_cli` integration-test binary: 35 test files of this area, kept
//! where they are (their paths, names and history unchanged) and built as
//! modules of one binary, so the crate links once for the area instead of
//! once per file. Each file is a module; a test's name is `<file>::<fn>`.
//! A new test file joins an area by a line here (and is refused by
//! `every_test_file_is_built` until it does).

#[path = "bounded_annotation.rs"]
mod bounded_annotation;
#[path = "check_adopt.rs"]
mod check_adopt;
#[path = "check_arg_parsing.rs"]
mod check_arg_parsing;
#[path = "check_build_refusals.rs"]
mod check_build_refusals;
#[path = "check_or_patterns.rs"]
mod check_or_patterns;
#[path = "check_if_let.rs"]
mod check_if_let;
#[path = "check_imported_orphan_topic.rs"]
mod check_imported_orphan_topic;
#[path = "check_borrow_lifetime.rs"]
mod check_borrow_lifetime;
#[path = "check_bound_alone_and_imported.rs"]
mod check_bound_alone_and_imported;
#[path = "check_client_transport.rs"]
mod check_client_transport;
#[path = "check_entry_decisions.rs"]
mod check_entry_decisions;
#[path = "check_entry_consumers.rs"]
mod check_entry_consumers;
#[path = "check_tcp_substrate.rs"]
mod check_tcp_substrate;
#[path = "check_flows.rs"]
mod check_flows;
#[path = "check_friction_sweep.rs"]
mod check_friction_sweep;
#[path = "check_lowering_laws.rs"]
mod check_lowering_laws;
#[path = "check_publish_before_subscriber.rs"]
mod check_publish_before_subscriber;
#[path = "check_scope_local_subscriber.rs"]
mod check_scope_local_subscriber;
#[path = "check_subscriber_torn_down.rs"]
mod check_subscriber_torn_down;
#[path = "check_secret_reveal.rs"]
mod check_secret_reveal;
#[path = "check_stdlib_names.rs"]
mod check_stdlib_names;
#[path = "check_single_file_scope.rs"]
mod check_single_file_scope;
#[path = "check_strict_fallible.rs"]
mod check_strict_fallible;
#[path = "check_unbound_callee.rs"]
mod check_unbound_callee;
#[path = "check_unknown_identifier.rs"]
mod check_unknown_identifier;
#[path = "check_unowned_subscriber.rs"]
mod check_unowned_subscriber;
#[path = "check_units.rs"]
mod check_units;
#[path = "entry_pinned_controls.rs"]
mod entry_pinned_controls;
#[path = "form_sync_none_readers.rs"]
mod form_sync_none_readers;
#[path = "sibling_file_topic_check.rs"]
mod sibling_file_topic_check;
#[path = "source_map.rs"]
mod source_map;
#[path = "run_loop_reclaim_verify.rs"]
mod run_loop_reclaim_verify;
#[path = "sha256_stream_verify.rs"]
mod sha256_stream_verify;
#[path = "unbounded_alloc_opt_in.rs"]
mod unbounded_alloc_opt_in;
#[path = "workspace_check.rs"]
mod workspace_check;
