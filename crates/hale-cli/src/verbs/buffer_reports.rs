//! Shared contract vocabulary for the model-side buffer report. The reader
//! checks these premises independently of the numerical Lean comparisons.
use serde_json::{json, Value};

/// Assumptions of the private Wasm value reader, conditional on the
/// table and runtime operations the linked path actually reaches.
pub(super) const WASM_VALUE_REQUIRES: &str = concat!(
    "when reached, active table bytes unchanged at entry, ",
    "lotus_arena_create_subregion returns a fresh child, ",
    "lotus_arena_destroy releases that child, lotus_set_caller_arena installs the parent, ",
    "and these calls return and preserve table bytes"
);

pub(super) const FITS: &str = "each_declared_array_base_plus_8_times_length_le_2_pow_64";

pub(super) fn shape(
    id: usize,
    widths: &[Option<usize>],
    reads: &[(usize, Option<usize>)],
    loads: usize,
) -> Value {
    json!({"function":id,"theorem":format!("bounds_{id}"),"widths":widths,
            "reads":reads, "loads":loads, "bounds":"proved", "ownership":"conditional",
            "requires":["live_layout","permission_and_loan_for_foreign_holder"]})
}

pub(super) fn word(id: usize, port: usize, index: i64, readback_count: usize) -> Value {
    json!({
        "theorem":format!("store_{id}"),"port":port,
        "index":index,
        "readback_count":readback_count,"bounds":"proved",
        "written":{"status":"conditional","requires":["round_trip_codec"]},
        "little_endian":{"theorem":format!("bytes_{id}"),"status":"conditional",
            "requires":[FITS]},
        "preservation":{"status":"conditional","requires":[
            "round_trip_codec","layout","private_output","separate_input_allocations"
        ]}
    })
}

pub(super) fn vector(id: usize, port: usize, writes: &[Value]) -> Value {
    json!({
        "theorem":format!("store_{id}"),"port":port,"words":writes,
        "bounds":"proved","distinct":"proved",
        "written":{"status":"conditional","requires":["round_trip_codec"]},
        "little_endian":{"theorem":format!("bytes_{id}"),"status":"conditional","requires":[FITS],
            "frame":{"status":"proved","scope":"all_iterations_outside_written_words"},
            "repeated_inputs":{"status":"conditional","requires":[
                FITS,"layout","private_output","separate_input_allocations"
            ]}},
        "preservation":{"status":"conditional","requires":[
            "round_trip_codec","layout","private_output","separate_input_allocations"
        ]}
    })
}

pub(super) fn execution(id: usize) -> Value {
    json!({"theorem":format!("execution_{id}"), "status":"proved", "observation":"return_and_memory", "little_endian_requires":[FITS]})
}

/// A function with ordered steps and no symbolic buffer.
pub(super) fn sequence(id: usize, widths: &[Option<usize>]) -> Value {
    json!({"function":id,"status":"proved","theorem":format!("returns_{id}"),"widths":widths,
        "bounds":"proved","observation":"return_and_memory","requires":["live_layout"]})
}

pub(super) fn unsequenced(id: usize, reason: &str) -> Value {
    json!({"function":id,"status":"open","reason":reason})
}

/// The linked entry held to the ordered routine. Its premises are about
/// the runtime and the caller, and none is about how two arrays lie.
pub(super) fn linked(
    id: usize,
    symbol: &str,
    registers: &[u32],
    runtime: &std::collections::BTreeMap<String, u64>,
    [address, offset, window]: [u64; 3],
) -> Value {
    json!({"function":id,"symbol":symbol,"status":"linked","theorem":format!("carries_{id}"),
        "source":format!("source_{id}"),"evidence":"instruction-semantics",
        "observation":"return_and_declared_arrays","bounds":"proved",
        "address":address,"offset":offset,"window":window,"registers":registers,
        "runtime":{"targets":runtime},
        "requires":["live_layout","arrays_outside_entry_frame","runtime_calls_return",
            "runtime_calls_preserve_declared_arrays"]})
}

/// The Wasm module supplies the local types and function indices.
pub(super) fn linked_wasm(id: usize, symbol: &str, registers: &[u32]) -> Value {
    json!({"function":id,"symbol":symbol,"status":"linked","theorem":format!("carries_{id}"),
        "source":format!("source_{id}"),"evidence":"instruction-semantics",
        "observation":"return_and_declared_arrays","bounds":"proved","registers":registers,
        "abi":"wasm32","runtime":{"roles":["lotus_arena_create_subregion",
            "lotus_arena_destroy","lotus_set_caller_arena"]},
        "requires":["live_layout","declared_bytes_inside_initial_wasm_memory",
            "runtime_calls_return","runtime_calls_preserve_declared_arrays"]})
}

pub(super) fn unlinked(id: usize, symbol: &str, reason: &str) -> Value {
    json!({"function":id,"symbol":symbol,"status":"open","reason":reason})
}

pub(super) fn scalar(
    ordinal: u64,
    member: usize,
    id: usize,
    [lo, hi]: [i64; 2],
    written: bool,
) -> Value {
    let root = format!("transfer_{ordinal}_{member}");
    let mut row = json!({
        "ordinal":ordinal, "member":member, "function":id, "theorem":root,
        "source_error":[lo,hi], "source":"proved",
        "success":{"status":"conditional", "requires":["signed_error_relative_to_right_operand"]},
        "preservation":{"status":"conditional", "requires":["layout","writes_exclude_input_allocations"]},
        "single_word_frame":{"status":"conditional","requires":[
            "layout","index_in_bounds","allocated_word","permission","private_output",
            "separate_input_allocations","writes_only_output_word"
        ]},
        "failure":"no_value_guarantee",
        "fallback":{"status":"conditional","requires":["layout","writes_exclude_input_allocations"],"error":[lo,hi]}
    });
    if written {
        row["little_endian"] = json!({
            "theorem":format!("bytes_{id}"),"status":"conditional","requires":[FITS],
            "observation":"decoded_destination_word","error":[lo,hi],
            "ownership_requires":["layout","private_output","separate_input_allocations"],
            "fallback_requires":["layout","writes_exclude_input_allocations"]
        });
        row["written"] = json!({
            "theorem":format!("store_{id}"),"status":"conditional",
            "requires":["round_trip_codec"],"error":[lo,hi],
            "fallback":{"status":"conditional","error":[lo,hi],"requires":[
                "layout","writes_exclude_input_allocations","round_trip_codec"
            ]}
        });
    }
    row
}

pub(super) fn components(id: usize, rows: &[Value], unresolved: &[usize], ordered: bool) -> Value {
    let root = format!("transfer_buffer_{id}");
    let complete = unresolved.is_empty();
    let mut row = json!({
        "origin":"buffer","function":id,"theorem":root,
        "scope":"written_components","components":rows,"complete":complete,
        "unresolved_slots":unresolved,"source":"proved",
        "success":{"status":"conditional","requires":["signed_error_per_observed_word"]},
        "device":{"status":"conditional","observation":"one_status_and_decoded_destination_words",
            "requires":[FITS,"signed_error_per_observed_word"]},
        "output_frame":{"status":"conditional","requires":[
            "layout","private_output","separate_input_allocations","writes_only_output_words"
        ]},
        "failure":"no_value_guarantee",
        "repeated":{"status":"conditional","scope":"source","observation":"same_decoded_words_and_error",
            "requires":[FITS,"layout","private_output","separate_input_allocations"]},
        "preservation":{"status":"conditional","requires":["layout","writes_exclude_input_allocations"]},
        "fallback":{"status":"conditional","requires":["layout","writes_exclude_input_allocations"]},
        "written":{"theorem":format!("store_{id}"),"status":"conditional","requires":["round_trip_codec"]},
        "little_endian":{"theorem":format!("bytes_{id}"),"status":"conditional","requires":[FITS],
            "observation":"decoded_destination_words",
            "ownership_requires":["layout","private_output","separate_input_allocations"],
            "fallback_requires":["layout","writes_exclude_input_allocations"]}
    });
    if ordered {
        row["trajectory"] = json!({
            "theorem": format!("trajectory_{id}"), "execution": format!("execution_{id}"),
            "status": "conditional", "requires": [FITS],
            "error_requires": ["layout","private_output","separate_input_allocations"]
        });
    }
    row
}
