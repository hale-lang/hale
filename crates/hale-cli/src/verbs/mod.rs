//! One module per verb (C5 of the refactor review). Each is a pure move of
//! the functions `main.rs` used to hold for it; `main.rs` keeps the dispatch.

pub(crate) mod api;
pub(crate) mod bench;
mod buffer_reports;
pub(crate) mod build;
pub(crate) mod check;
mod device;
pub(crate) mod doc;
pub(crate) mod doc_sigs;
pub(crate) mod doc_topics;
pub(crate) mod fleet;
pub(crate) mod fmt;
pub(crate) mod help;
pub(crate) mod ingest_lean;
pub(crate) mod init;
mod lean_evidence;
pub(crate) mod misc;
pub(crate) mod model;
pub(crate) mod replay;
pub(crate) mod run;
pub(crate) mod test;
