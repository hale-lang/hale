//! Shared wire contract for a conditional, status-returning device call.
//! Independent ingestion also compares these values with the imported theorem.
use serde_json::{json, Value};

pub(super) const FITS: &str = "each_declared_array_base_plus_8_times_length_le_2_pow_64";

pub(super) struct Dispatch {
    pub owner: usize,
    pub external: usize,
    pub fallback: usize,
    pub success: i64,
    pub handle: usize,
}

impl Dispatch {
    pub fn record(&self, reads: &Value, calls: &str) -> Value {
        let Self {
            owner,
            external,
            fallback,
            success,
            handle,
        } = *self;
        json!({
            "theorem":format!("dispatch_{owner}_{external}_{fallback}"),
            "owner":owner, "external":external, "fallback":fallback,
            "abi":"c","handle":handle,"reads":reads,"success_status":success,
            "trajectory":format!("trajectory_{fallback}"),"calls":calls,
            "status":"conditional","scope":"model",
            "execution_requires":[FITS,"observed_external_call"],
            "success_requires":[FITS,"observed_success","signed_error_per_observed_word"],
            "frame_requires":[FITS,"observed_external_call","writes_only_output_words"],
            "preservation_requires":[FITS,"observed_external_call","writes_only_output_words",
                "layout","private_output","separate_input_allocations"],
            "recovery_requires":[FITS,"observed_failure","writes_only_output_words",
                "layout","private_output","separate_input_allocations"],
            "repeat_frame_requires":[FITS,"same_ports","writes_only_output_words_at_every_reachable_heap"],
            "repeat_inputs_requires":[FITS,"same_ports","writes_only_output_words_at_every_reachable_heap",
                "layout","private_output","separate_input_allocations"],
            "backend_requires":["handle_mapping","host_return_and_heap_correspondence"]
        })
    }
}
