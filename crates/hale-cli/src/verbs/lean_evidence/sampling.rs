//! The theorem types supply the numeric data. The static observation names
//! and contract premises must agree with the language of the producer even
//! if someone changes the digest label in an imported package.
use serde_json::{json, Value};

fn fields(row: &mut Value, data: Value) {
    if let (Some(slot), Value::Object(fields)) = (row.as_object_mut(), data) {
        slot.extend(fields);
    }
}

pub(in crate::verbs) fn describe(row: &mut Value) {
    fields(
        row,
        json!({
            "distribution":"finite_uniform_with_replacement", "samples":"positive",
            "assumptions":["independent_draws","permutation_of_batch","signed_chunk_totals",
                "exact_recombination"],
            "observations":["unbiased","mean_squared_error","expected_absolute_error"],
            "backend":{"requires":"HaleIR.Sampling.Allowed","proves":"mean_squared_error_bound",
                "convergence_requires":"vanishing_absolute_tolerance"}
        }),
    );
    if let Some(capacity) = row.get_mut("capacity") {
        fields(
            capacity,
            json!({
                "requires":"length_at_most_max_chunk","discharges":"signed_chunk_totals"
            }),
        );
    }
    let Some(out) = row.get_mut("output") else {
        return;
    };
    fields(
        out,
        json!({
            "pointwise":"valid_tape_in_model","statistics":"conditional",
            "open":["random_generator_law","host_io","linked_execution"],
            "observations":["ordered_signed_totals","unbiased_normalized_pixel",
                "sum_squared_error","expected_absolute_image_error","bounded_display_error"],
            "requires":["successful_draws","successful_output","independent_uniform_draws_per_coordinate",
                "exact_widening_and_normalization"],
            "convergence":"repeated_frames"
        }),
    );
    if let Some(trace) = out.get_mut("trace") {
        fields(
            trace,
            json!({
                "requires":["valid_tape","successful_draws_match_tape","ordered_calls",
                    "atomic_line_writes","stop_on_first_error"],
                "observations":["bounded_draws_and_answers","completed_lines",
                    "failed_request","error","post_state"]
            }),
        );
    }
    if let Some(frames) = out.get_mut("frames") {
        fields(
            frames,
            json!({
                "requires":["valid_multi_frame_tape","ordered_host_trace","positive_frame_count"],
                "observations":["canonical_signed_lines","exact_widened_sum","normalized_rational",
                    "refused_or_incomplete_none","malformed_frame_none","state_between_frames"]
            }),
        );
    }
    if let Some(source) = out.get_mut("source").filter(|s| s["status"] == "checked") {
        fields(
            source,
            json!({
                "observations":["accepted_tapes","ordered_events","failure_and_post_state"],
                "requires":["typed_entry_extraction","ordered_host_trace"]
            }),
        );
    }
    if let Some(crew) = out.get_mut("crew").filter(|c| c["status"] == "checked") {
        fields(
            crew,
            json!({
                "observations":["no_image_before_the_last_message","one_allowed_image",
                    "each_job_used_once","answers_of_each_cell"],
                "schedules":"every_order_of_draws_sends_and_deliveries",
                "requires":["typed_crew_extraction","each_worker_runs_once",
                    "successful_draws_below_the_bound","each_send_delivered_at_most_once_unchanged",
                    "one_handler_at_a_time"],
                "open":["every_send_is_delivered","linked_execution","runtime_implementation",
                    "host_io"]
            }),
        );
    }
    if let Some(ratio) = out.get_mut("variance").filter(|v| v["status"] == "checked") {
        fields(ratio, json!({"divide_by":"draws_times_positive_rounds"}));
    }
    let Some(vis) = out
        .get_mut("visibility")
        .filter(|v| v["status"] == "checked")
    else {
        return;
    };
    fields(
        vis,
        json!({
            "priority":"first_satisfied","integer_model":"checked_all_alternatives",
            "numerical_requires":["exact_or_error_below_abs_gap","bounded_selected_value_error",
                "bounded_normalization_error"]
        }),
    );
    if let Some(depth) = vis.get_mut("depth") {
        fields(
            depth,
            json!({
                "interpretation":"squared_distance_along_ray",
                "requires":["separated_slabs","half_width_squared_at_least_gap_bound"]
            }),
        );
    }
    let Some(scene) = vis.get_mut("scene").filter(|s| s["status"] == "checked") else {
        return;
    };
    fields(scene, json!({"scope":"finite_orthographic_grid"}));
    if let Some(host) = scene.get_mut("host") {
        fields(
            host,
            json!({
                "requires":["uniform_product_multiset_per_coordinate",
                    "all_observations_present","bounded_error_per_seed"],
                "witness":"shared_product_tape"
            }),
        );
    }
    if let Some(recording) = scene.get_mut("recording") {
        fields(
            recording,
            json!({
                "requires":["ordered_host_trace","positive_frame_count",
                    "per_coordinate_product_law","all_seeds_complete"],
                "observations":["nonempty_grid","exact_reading_per_seed_and_coordinate",
                    "unbiased_decoded_values","exact_expected_squared_error",
                    "vanishing_expected_absolute_error","equivalent_recordings"]
            }),
        );
    }
}

/// Preserve the source theorem's assumptions and open items even when
/// the additional linked-command proof is present.
pub(in crate::verbs) fn linked(index: usize, row: &Value) -> Value {
    json!({
        "function":index, "symbol":"main", "theorem":"command_rendered",
        "evidence":"instruction-semantics", "observation":"ordered_sampled_lines",
        "sampling":row["theorem"], "member":row["output"]["member"],
        "requires":["validated Wasm32 with faithful function names and runtime contracts",
            "fresh instance entering main(0,0) with zeroed BSS",
            "quiescent runtime, valid stack, no reentry or unexpected memory writes",
            "successful bounded draws on the supplied tape",
            "successful puts and signed decimal printf with trailing newline and no other output"],
        "open":["generator_distribution","host_implementation","runtime_implementation"]
    })
}

/// The Wasm32 row of a command whose cells compute in binary64: the
/// integer row, with the arithmetic named and the premise it adds.
pub(in crate::verbs) fn linked_float(index: usize, row: &Value) -> Value {
    let mut contract = linked(index, row);
    contract["arithmetic"] = json!("binary64");
    contract["requires"]
        .as_array_mut()
        .expect("the row's premises are a list")
        .push(json!("binary64 arithmetic rounds each result to the nearest value, a tie to the even one"));
    contract
}

/// The same for a native target. `draw` is the address of the draw
/// routine and `cell` the offset in `main` of a cell's first
/// instruction: the reader is given both and checks them by what the
/// code does, so they are part of what was read.
pub(in crate::verbs) fn linked_native(index: usize, row: &Value, draw: u64, cell: u64) -> Value {
    json!({
        "function":index, "symbol":"main", "theorem":"command_rendered",
        "evidence":"instruction-semantics", "observation":"ordered_sampled_lines",
        "sampling":row["theorem"], "member":row["output"]["member"],
        "draw":draw, "cell":cell,
        "requires":["faithful symbol names and runtime contracts",
            "main entered once on a valid stack with the registers a call preserves",
            "quiescent runtime: the guard words read zero, and no reentry or unexpected memory writes",
            "successful bounded draws on the supplied tape",
            "successful puts and signed decimal printf with trailing newline and no other output"],
        "open":["generator_distribution","host_implementation","runtime_implementation"]
    })
}

/// The row of a native command whose cells shade in binary64: the
/// integer row, with the arithmetic named and the premise it adds.
pub(in crate::verbs) fn linked_native_float(
    index: usize,
    row: &Value,
    draw: u64,
    cell: u64,
) -> Value {
    let mut contract = linked_native(index, row, draw, cell);
    contract["arithmetic"] = json!("binary64");
    contract["requires"]
        .as_array_mut()
        .expect("the row's premises are a list")
        .push(json!("binary64 arithmetic rounds each result to the nearest value, a tie to the even one, in the default floating-point environment"));
    contract
}

/// The same for a command whose cells are computed by workers. `code`
/// names the functions that were read. On Wasm32 `main` is one of them,
/// up to the first time it drains the bus, and there are no threads.
pub(in crate::verbs) fn linked_crew(index: usize, row: &Value, code: &Value, wasm: bool) -> Value {
    if wasm {
        return json!({
            "function":index, "symbol":"main", "theorem":"command_rendered",
            "evidence":"instruction-semantics", "observation":"any_schedule_sampled_image",
            "sampling":row["theorem"], "member":row["output"]["member"],
            "crew":row["output"]["crew"]["theorem"], "code":code,
            "requires":["faithful symbol names and runtime contracts",
                "one thread, which runs in no cooperative pool",
                "the arena gives each block of the size asked for to one owner, in the heap apart from the static data and the shadow stack, and memset and memcpy do what they are for",
                "the shadow stack, from global 0's initial value down, stays above the module's static memory: its data and the zero-initialized globals main stores to",
                "each message is delivered at most once, with the bytes that were sent, by the send service with the queue, serializer and flags it is given",
                "the handler runs one message at a time, and nothing else writes the collector once a worker has started",
                "no worker or collector is quarantined or draining",
                "the runtime services around them, with the arguments they are given, change no word that main, a worker or the handler holds, and none of the module's data",
                "successful bounded draws, each answer returned to one caller",
                "successful puts and signed decimal printf with trailing newline and no other output"],
            "open":["main_after_it_first_drains_the_bus","every_message_is_delivered",
                "generator_distribution","host_implementation","runtime_implementation"]
        });
    }
    let mut contract = json!({
        "function":index, "symbol":"main", "theorem":"command_rendered",
        "evidence":"instruction-semantics", "observation":"any_schedule_sampled_image",
        "sampling":row["theorem"], "member":row["output"]["member"],
        "crew":row["output"]["crew"]["theorem"], "code":code,
        "requires":["faithful symbol names and runtime contracts",
            "main starts each named thread once, on its own locus, and no other sender of the topic",
            "main registers the named handler alone under the named subject number, on a collector whose cells and count are zero",
            "each message is delivered at most once, with the bytes that were sent, by the send service with the queue, serializer and flags it is given",
            "the handler runs one message at a time, and nothing else writes the collector",
            "no worker or collector is quarantined or draining, and the runtime's guard words read zero",
            "the runtime services around them, with the arguments they are given, change no word that a worker or the handler holds",
            "successful bounded draws, each answer returned to one caller",
            "successful puts and signed decimal printf with trailing newline and no other output"],
        "open":["entry_that_starts_the_workers","thread_after_its_last_message",
            "every_message_is_delivered","generator_distribution","host_implementation",
            "runtime_implementation"]
    });
    // A worker that computes in binary64 sends the integer total exactly
    // where its rounding stays within half a level; that the processor
    // rounds as the model does is a premise.
    if code["arithmetic"] == "binary64" {
        contract["arithmetic"] = json!("binary64");
        contract["requires"]
            .as_array_mut()
            .expect("the row's premises are a list")
            .push(json!("binary64 arithmetic rounds each result to the nearest value, a tie to the even one, in the default floating-point environment"));
    }
    contract
}

/// One definition of a linked crew: its name, type and value.
pub(in crate::verbs) type CrewInput = (String, &'static str, String);

/// What the native reader is applied to, as the compiler finds it in a
/// linked file: the reader's target, the command image and the
/// read-only data as Lean terms, the draw routine's address and the
/// offset in `main` of a cell's first instruction, and whether the
/// cells shade in floating point. The emitter writes these into the
/// package, and the audit finds them again in the file it is given and
/// holds the package to them.
pub(in crate::verbs) struct RenderInputs {
    pub target: String,
    pub image: String,
    pub data: String,
    pub draw: u64,
    pub cell: u64,
    pub float: bool,
}

/// The native reader's application, from compiler-owned names and the
/// two numbers of the row above.
pub(in crate::verbs) fn native_reader(ordinal: u64, slot: u64, draw: u64, cell: u64) -> String {
    let sweep = format!("sweep_{ordinal}_{slot}");
    format!(
        "HaleRaster.Native.read renderTarget commandImage {draw} renderData\n    {sweep}.prefixLines {sweep}.axes {sweep}.domain {sweep}.draws {cell}"
    )
}

/// The floating-point reader applied to the same inputs.
pub(in crate::verbs) fn native_float_reader(
    ordinal: u64,
    slot: u64,
    draw: u64,
    cell: u64,
) -> String {
    let sweep = format!("sweep_{ordinal}_{slot}");
    format!(
        "HaleRaster.Native.readFloat renderTarget commandImage {draw} renderData\n    {sweep}.prefixLines {sweep}.axes {sweep}.domain {sweep}.draws {cell}"
    )
}

/// The Wasm32 binary64 reader applied to the same inputs.
pub(in crate::verbs) fn wasm_float_reader(ordinal: u64, slot: u64) -> String {
    reader(ordinal, slot).replacen("HaleWasm.Raster.readCommand", "HaleWasm.RasterFloat.readCommand", 1)
}

/// Build this term from compiler-owned names and numeric indices only.
/// A package cannot choose a different input, service table or schedule.
pub(in crate::verbs) fn reader(ordinal: u64, slot: u64) -> String {
    let sweep = format!("sweep_{ordinal}_{slot}");
    format!(
        "HaleWasm.Raster.readCommand artifactBytes {} {}\n    {sweep}.prefixLines {sweep}.axes {sweep}.domain {sweep}.draws",
        super::wasm_services(),
        super::lean_list(b"lotus_rand_next_int")
    )
}
