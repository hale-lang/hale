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

/// Build this term from compiler-owned names and numeric indices only.
/// A package cannot choose a different input, service table or schedule.
pub(in crate::verbs) fn reader(ordinal: u64, slot: u64) -> String {
    let sweep = format!("sweep_{ordinal}_{slot}");
    let names = super::runtime_symbols()
        .into_iter()
        .map(|(s, role)| format!("({:?},.{role})", s.as_bytes()))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "HaleWasm.Raster.readCommand artifactBytes [{names}] {:?}\n    {sweep}.prefixLines {sweep}.axes {sweep}.domain {sweep}.draws",
        b"lotus_rand_next_int"
    )
}
