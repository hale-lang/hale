//! A manifest names the evidence. The imported environment determines
//! where the theorem was actually declared, before any module folding.
use super::{structural, BTreeMap, BTreeSet, Decl, Value};

#[derive(Default)]
pub(super) struct Roots<'a>(BTreeSet<&'a str>);

impl<'a> Roots<'a> {
    // Record each direct artifact use, even if this name was already
    // selected for a different role. Dependencies may come from Proofs.
    pub(super) fn read(&mut self, row: &'a Value, key: &str) -> Result<&'a str, String> {
        let name = structural::artifact_root(row, key)?;
        self.0.insert(name);
        Ok(name)
    }

    fn frame_execution(
        &mut self,
        frame: &str,
        exec: &'a Value,
        roots: &mut BTreeSet<&'a str>,
    ) -> Result<Value, String> {
        let linked = super::theorem(exec, "theorem")?;
        if linked != format!("{frame}_executed") || !roots.insert(linked) {
            return Err(format!("invalid linked frame for {frame}"));
        }
        self.0.insert(linked);
        let mut expected = serde_json::json!({
            "theorem":linked,"worker":exec["worker"],"domain":exec["domain"]
        });
        if let Some(paths) = exec.get("prefixes") {
            let base = format!("{}_prefix", super::theorem(exec, "worker")?);
            let entries = super::rows(exec, "prefixes")?;
            if entries.is_empty() {
                return Err(format!("empty frame prefixes for {frame}"));
            }
            for prefix in entries {
                let worker = super::theorem(prefix, "worker")?;
                let proof = super::theorem(prefix, "theorem")?;
                let index = worker
                    .strip_prefix(&base)
                    .and_then(|s| s.parse::<usize>().ok());
                if index.is_none_or(|i| proof != format!("{linked}_prefix{i}"))
                    || !roots.insert(proof)
                {
                    return Err(format!("invalid frame prefix for {frame}"));
                }
                self.0.insert(proof);
            }
            expected["prefixes"] = paths.clone();
        }
        if let Some(names) = exec.get("source_bytes") {
            let paths = super::rows(exec, "source_bytes")?;
            if paths.is_empty() {
                return Err(format!("empty source byte paths for {frame}"));
            }
            for name in paths {
                let name = name.as_str().ok_or("missing source byte theorem")?;
                if !name.starts_with(&format!("{linked}_prefix")) || !roots.insert(name) {
                    return Err(format!("invalid source byte path for {frame}"));
                }
                self.0.insert(name);
            }
            expected["source_bytes"] = names.clone();
        }
        Ok(expected)
    }

    pub(super) fn publication(
        &mut self,
        row: &'a Value,
        conditional: bool,
        roots: &mut BTreeSet<&'a str>,
    ) -> Result<&'a str, String> {
        let id = super::ordinal(row)?;
        let f = row["function"]
            .as_u64()
            .ok_or("missing publication entry")?;
        let name = super::theorem(row, "theorem")?;
        let requires = if conditional {
            serde_json::json!(["conditional_word_fit", "address_and_room_fit"])
        } else {
            serde_json::json!(["address_and_room_fit"])
        };
        let mut expected = serde_json::json!({
            "ordinal":id,"function":f,"theorem":format!("c_{id}_f{f}_publish"),
            "binding":format!("c_{id}_f{f}_bytes"),"scope":"caller","bits":32,
            "requires":requires
        });
        if let Some(calls) = row.get("source_calls") {
            let sites = super::rows(row, "source_calls")?;
            if sites.is_empty() {
                return Err("empty reader use list".into());
            }
            for site in sites {
                let path = super::rows(site, "path")?;
                let caller = path
                    .first()
                    .and_then(Value::as_u64)
                    .ok_or("missing reader caller")?;
                let root = super::theorem(site, "theorem")?;
                let mut source = serde_json::json!({"theorem":format!("c_{id}_f{f}_via_{caller}"),
                        "scope":"source", "path":path});
                if let Some(prepared) = site.get("prepared") {
                    let proof = super::theorem(prepared, "theorem")?;
                    let producer = prepared["producer"]
                        .as_u64()
                        .ok_or("missing reader producer")?;
                    if !conditional || !roots.insert(proof) {
                        return Err(format!("invalid prepared publication for {name}"));
                    }
                    source["prepared"] = serde_json::json!({
                        "theorem":format!("{root}_prepared"),"producer":producer,
                        "requires":["address_and_room_fit"]});
                    self.0.insert(proof);
                    if prepared.get("delivery").is_some() {
                        let delivery = super::theorem(prepared, "delivery")?;
                        if delivery != format!("{root}_delivered") || !roots.insert(delivery) {
                            return Err(format!("invalid delivery for {root}"));
                        }
                        source["prepared"]["delivery"] = serde_json::json!(delivery);
                        self.0.insert(delivery);
                        if let Some(frames) = prepared.get("frames") {
                            let items = super::rows(prepared, "frames")?;
                            if items.is_empty() {
                                return Err(format!("empty frame list for {root}"));
                            }
                            for frame in items {
                                let n = super::ordinal(frame)?;
                                let name = super::theorem(frame, "theorem")?;
                                let writer = &frame["writer"];
                                let mut expected = serde_json::json!({
                                    "theorem":format!("{root}_frame_{n}"),
                                    "ordinal":n, "function":frame["function"],"reference":frame["reference"],
                                    "writer":{"function":writer["function"],"symbol":writer["symbol"],
                                        "copier":writer["copier"],"consumer":writer["consumer"]},
                                    "initialized":frame["initialized"], "scope":"linked_stages",
                                    "open":["input_mapping","outer_caller","parser","delivery","output_stores"]
                                });
                                if frame.get("parser_call").is_some() {
                                    let path = super::rows(frame, "parser_call")?;
                                    expected["parser_call"] = serde_json::json!(path.iter().map(|step|
                                        serde_json::json!({"function":step["function"],"words":step["words"]})
                                    ).collect::<Vec<_>>());
                                }
                                if let Some(i) = frame.get("initial_step") {
                                    expected["initial_step"] = i.clone();
                                    if let Some(run) = frame.get("terminal_return") {
                                        expected["terminal_return"] = run.clone();
                                        if let Some(g) = frame.get("guarded_return") {
                                            expected["guarded_return"] = serde_json::json!({
                                                "theorem":g["theorem"],"deferred":g["deferred"]
                                            });
                                            if let Some(request) = g.get("request") {
                                                expected["guarded_return"]["request"] =
                                                    request.clone();
                                                if let Some(done) = g.get("complete") {
                                                    expected["guarded_return"]["complete"] =
                                                        done.clone();
                                                }
                                            }
                                        }
                                    }
                                }
                                if let Some(worker) = frame.get("selector") {
                                    expected["selector"] = serde_json::json!({
                                        "function":worker["function"], "copier":worker["copier"]
                                    });
                                }
                                if let Some(worker) = frame.get("delivery_worker") {
                                    expected["delivery_worker"] = serde_json::json!({
                                        "function":worker["function"], "symbol":worker["symbol"],
                                        "nested":worker["nested"]
                                    });
                                    expected["open"] = serde_json::json!([
                                        "input_mapping",
                                        "outer_caller",
                                        "parser",
                                        "output_stores"
                                    ]);
                                }
                                if let Some(run) = frame.get("continuation") {
                                    expected["continuation"] = serde_json::json!({
                                        "theorem":run["theorem"],"copier":run["copier"],
                                        "requires":["parser_correspondence"]
                                    });
                                    expected["open"] = serde_json::json!([
                                        "input_mapping",
                                        "parser",
                                        "output_stores"
                                    ]);
                                    if let Some(exec) = run.get("execution") {
                                        expected["continuation"]["execution"] =
                                            self.frame_execution(name, exec, roots)?;
                                        if exec["domain"] == "all" {
                                            expected["open"] = serde_json::json!([
                                                "input_mapping",
                                                "output_stores"
                                            ]);
                                        }
                                    }
                                }
                                if !frame["initialized"].is_boolean()
                                    || frame != &expected
                                    || !roots.insert(name)
                                {
                                    return Err(format!("invalid linked frame for {root}"));
                                }
                                self.0.insert(name);
                            }
                            source["prepared"]["frames"] = frames.clone();
                        }
                        if let Some(stage) = prepared.get("stage") {
                            let through = super::theorem(stage, "theorem")?;
                            if through != format!("{root}_through") || !roots.insert(through) {
                                return Err(format!("invalid retained pass for {root}"));
                            }
                            self.0.insert(through);
                            source["prepared"]["stage"] = serde_json::json!({
                                "theorem":through,"worker":stage["worker"],"symbol":stage["symbol"],
                                "forwarded_words":stage["forwarded_words"],
                                "requires":["live_immutable_reader_result"]});
                        }
                    }
                }
                if path.len() > 16
                    || path.iter().any(|i| !i.is_u64())
                    || site != &source
                    || !roots.insert(root)
                {
                    return Err(format!("invalid source reader use for {name}"));
                }
                self.0.insert(root);
            }
            expected["source_calls"] = calls.clone();
        }
        if let Some(writers) = row.get("output_writers") {
            let items = super::rows(row, "output_writers")?;
            if items.is_empty() {
                return Err(format!("empty output_writers list for {name}"));
            }
            let writer_requires = if conditional {
                serde_json::json!([
                    "conditional_word_fit",
                    "validated_wasm32_module",
                    "declared_bytes_inside_initial_wasm_memory",
                    "live_disjoint_input_image_and_destination_buffer",
                    "noninterfering_arena_subregion_operations"
                ])
            } else {
                serde_json::json!([
                    "validated_wasm32_module",
                    "declared_bytes_inside_initial_wasm_memory",
                    "live_disjoint_input_image_and_destination_buffer",
                    "noninterfering_arena_subregion_operations"
                ])
            };
            let mut seen_wf = BTreeSet::new();
            for w in items {
                let wf = w["function"]
                    .as_u64()
                    .ok_or("missing output writer function")?;
                let symbol = w["symbol"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("missing output writer symbol")?;
                let cap = w["capacity"]
                    .as_u64()
                    .filter(|&c| (1..(1u64 << 31)).contains(&c))
                    .ok_or("invalid output writer capacity")?;
                let byte_tag = w["byte_tag"]
                    .as_u64()
                    .filter(|&t| t < (1u64 << 32))
                    .ok_or("invalid output writer byte_tag")?;
                let tail_slot = w["tail_slot"]
                    .as_u64()
                    .filter(|&t| t <= 1)
                    .ok_or("invalid output writer tail_slot")?;
                let slots = &w["slots"];
                let xs = slots["input"].as_u64().ok_or("missing writer input slot")?;
                let dst = slots["buffer"]
                    .as_u64()
                    .ok_or("missing writer buffer slot")?;
                let off = slots["offset"]
                    .as_u64()
                    .ok_or("missing writer offset slot")?;
                let room = slots["room"].as_u64().ok_or("missing writer room slot")?;
                let mut perm = [xs, dst, off, room];
                perm.sort_unstable();
                let write_root = super::theorem(w, "theorem")?;
                let expected_w = serde_json::json!({
                    "function": wf,
                    "symbol": symbol,
                    "theorem": format!("c_{id}_f{f}_write_{wf}"),
                    "writer": format!("c_{id}_f{f}_writer_{wf}"),
                    "entry": format!("c_{id}_f{f}_writer_{wf}_entry"),
                    "capacity": cap,
                    "byte_tag": byte_tag,
                    "tail_slot": tail_slot,
                    "slots": {
                        "input": xs,
                        "buffer": dst,
                        "offset": off,
                        "room": room
                    },
                    "bits": 32,
                    "scope": "linked_stores",
                    "evidence": "instruction-semantics",
                    "requires": writer_requires
                });
                if perm != [0, 1, 2, 3]
                    || !seen_wf.insert(wf)
                    || w != &expected_w
                    || !roots.insert(write_root)
                {
                    return Err(format!("invalid output writer for {name}"));
                }
                self.0.insert(write_root);
            }
            expected["output_writers"] = writers.clone();
        }
        if row != &expected {
            return Err(format!("invalid publication contract for {name}"));
        }
        self.0.insert(name);
        Ok(name)
    }

    // Additional evidence for an already linked claim. Reserve its name
    // so a comparison cannot double as a standalone entry or command.
    pub(super) fn comparison(
        &mut self,
        peer: &'a Value,
        id: u64,
        f: u64,
    ) -> Result<&'a str, String> {
        let name = super::theorem(peer, "theorem")?;
        if name != format!("c_{id}_f{f}_observed") {
            return Err(format!("invalid reader comparison for {id}"));
        }
        self.0.insert(name);
        Ok(name)
    }

    // A member of an incomplete group has its own root. It cannot
    // substitute for a group binding, command or unrelated entry proof.
    pub(super) fn member(&mut self, row: &'a Value, id: u64) -> Result<&'a str, String> {
        let f = row["function"].as_u64().ok_or("missing member identity")?;
        let root = super::theorem(row, "theorem")?;
        if super::ordinal(row)? != id || root != format!("c_{id}_f{f}_member_bytes") {
            return Err(format!("invalid partial group member {root}"));
        }
        self.0.insert(root);
        Ok(root)
    }

    pub(super) fn native_output_writer(
        &mut self,
        w: &'a Value,
        artifact: &'a Value,
        conditional: bool,
        roots: &mut BTreeSet<&'a str>,
    ) -> Result<&'a str, String> {
        let id = super::ordinal(w)?;
        let f = w["function"]
            .as_u64()
            .ok_or("missing native output writer member function")?;
        let wf = w["writer_function"]
            .as_u64()
            .ok_or("missing native output writer function")?;
        let symbol = w["symbol"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing native output writer symbol")?;
        let cap = w["capacity"]
            .as_u64()
            .filter(|&c| (1..(1u64 << 31)).contains(&c))
            .ok_or("invalid native output writer capacity")?;
        let byte_tag = w["byte_tag"]
            .as_u64()
            .filter(|&t| t < (1u64 << 32))
            .ok_or("invalid native output writer byte_tag")?;
        let tail_slot = w["tail_slot"]
            .as_u64()
            .filter(|&t| t <= 1)
            .ok_or("invalid native output writer tail_slot")?;
        let slots = &w["slots"];
        let xs = slots["input"].as_u64().ok_or("missing writer input slot")?;
        let dst = slots["buffer"]
            .as_u64()
            .ok_or("missing writer buffer slot")?;
        let off = slots["offset"]
            .as_u64()
            .ok_or("missing writer offset slot")?;
        let room = slots["room"].as_u64().ok_or("missing writer room slot")?;
        let mut perm = [xs, dst, off, room];
        perm.sort_unstable();

        let win = &w["window"];
        let w_addr = win["address"]
            .as_u64()
            .ok_or("missing native writer window address")?;
        let w_off = win["offset"]
            .as_u64()
            .ok_or("missing native writer window offset")?;
        let w_len = win["window"]
            .as_u64()
            .filter(|&n| (1..16384).contains(&n))
            .ok_or("invalid native writer window size")?;

        let rt = &w["runtime"];
        let c_addr = rt["create"]["address"]
            .as_u64()
            .ok_or("missing native writer create address")?;
        let s_addr = rt["set"]["address"]
            .as_u64()
            .ok_or("missing native writer set address")?;
        let r_addr = rt["release"]["address"]
            .as_u64()
            .ok_or("missing native writer release address")?;
        let addrs = BTreeSet::from([w_addr, c_addr, s_addr, r_addr]);

        let writer_requires = if conditional {
            serde_json::json!([
                "conditional_word_fit",
                "linked_native_executable_mapping",
                "faithful_private_and_runtime_symbols",
                "live_disjoint_input_image_and_destination_buffer",
                "sufficient_stack_and_noninterfering_arena_subregion_operations"
            ])
        } else {
            serde_json::json!([
                "linked_native_executable_mapping",
                "faithful_private_and_runtime_symbols",
                "live_disjoint_input_image_and_destination_buffer",
                "sufficient_stack_and_noninterfering_arena_subregion_operations"
            ])
        };

        let write_root = super::theorem(w, "theorem")?;
        let mut expected_w = serde_json::json!({
            "ordinal": id,
            "function": f,
            "binding": format!("c_{id}_f{f}_bytes"),
            "writer_function": wf,
            "symbol": symbol,
            "theorem": format!("c_{id}_f{f}_write_{wf}"),
            "writer": format!("c_{id}_f{f}_writer_{wf}"),
            "entry": format!("c_{id}_f{f}_writer_{wf}_entry"),
            "capacity": cap,
            "byte_tag": byte_tag,
            "tail_slot": tail_slot,
            "slots": {
                "input": xs,
                "buffer": dst,
                "offset": off,
                "room": room
            },
            "bits": 64,
            "window": {
                "symbol": symbol,
                "address": w_addr,
                "offset": w_off,
                "window": w_len
            },
            "runtime": {
                "create": {"symbol": "lotus_arena_create_subregion", "address": c_addr},
                "set": {"symbol": "lotus_set_caller_arena", "address": s_addr},
                "release": {"symbol": "lotus_arena_destroy", "address": r_addr}
            },
            "scope": "linked_stores",
            "evidence": "instruction-semantics",
            "requires": writer_requires
        });

        let binding = super::rows(artifact, "bindings")?
            .iter()
            .find(|b| {
                b["ordinal"] == id
                    && b["function"] == f
                    && b["theorem"] == format!("c_{id}_f{f}_bytes")
            })
            .ok_or_else(|| format!("missing native recursive binding for {write_root}"))?;

        let mut produce_root_opt: Option<&'a str> = None;
        if binding["observation"] == "initialized-recursive-image" {
            let prod = w
                .get("producer")
                .ok_or_else(|| format!("missing producer bridge on native output writer {write_root}"))?;
            let entry = super::rows(artifact, "entries")?
                .iter()
                .find(|e| e["function"] == f)
                .ok_or_else(|| format!("missing native spine entry for {write_root}"))?;
            let i_member = binding["structural_member"]
                .as_u64()
                .ok_or("missing structural_member on native recursive binding")?;
            let init_words = super::rows(binding, "initial_words")?;
            let init0 = init_words
                .first()
                .and_then(|v| v.as_i64())
                .ok_or("missing initial phase word on native recursive binding")?;
            let phases_raw = super::rows(prod, "phases")?;
            if phases_raw.is_empty() || phases_raw.len() > 64 {
                return Err(format!("invalid producer phase table for {write_root}"));
            }
            let mut phases = Vec::with_capacity(phases_raw.len());
            for p in phases_raw {
                let pv = p.as_i64().ok_or("invalid producer phase value")?;
                if phases.last().is_some_and(|&prev| prev >= pv) {
                    return Err(format!(
                        "producer phases must be strictly sorted for {write_root}"
                    ));
                }
                phases.push(pv);
            }
            if !phases.contains(&init0) {
                return Err(format!(
                    "producer phases do not contain initial phase for {write_root}"
                ));
            }
            let wk = &entry["worker"];
            let cp = &entry["copier"];
            for (kind, sub) in [("worker", wk), ("copier", cp)] {
                if sub["symbol"].as_str().filter(|s| !s.is_empty()).is_none()
                    || sub["address"].as_u64().is_none()
                    || sub["offset"].as_u64().is_none()
                    || sub["window"]
                        .as_u64()
                        .filter(|&n| (1..16384).contains(&n))
                        .is_none()
                {
                    return Err(format!("invalid producer {kind} window for {write_root}"));
                }
            }
            let map_entry = format!("NativeMap{id}_{f}.entry");
            let linked_caller = artifact
                .get("callers")
                .map(|_| super::rows(artifact, "callers"))
                .transpose()?
                .and_then(|cs| {
                    cs.iter().find(|c| {
                        c["ordinal"] == id
                            && c["function"] == i_member
                            && c["worker"]["entry"] == map_entry
                    })
                });
            let produce_root = super::theorem(prod, "theorem")?;
            let expected_prod = if let Some(caller_row) = linked_caller {
                let caller_sym = caller_row["symbol"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("missing producer caller symbol")?;
                let c_win_addr = caller_row["routine"]["address"]
                    .as_u64()
                    .ok_or("missing producer caller address")?;
                let c_win_off = caller_row["routine"]["offset"]
                    .as_u64()
                    .ok_or("missing producer caller offset")?;
                let c_win_len = caller_row["routine"]["size"]
                    .as_u64()
                    .filter(|&n| (1..16384).contains(&n))
                    .ok_or("invalid producer caller window size")?;
                if BTreeSet::from([
                    w_addr,
                    c_addr,
                    s_addr,
                    r_addr,
                    c_win_addr,
                    wk["address"].as_u64().unwrap(),
                    cp["address"].as_u64().unwrap(),
                ])
                .len()
                    != 7
                {
                    return Err(format!(
                        "colliding producer/writer addresses for {write_root}"
                    ));
                }
                serde_json::json!({
                    "mode": "caller",
                    "theorem": format!("c_{id}_f{f}_produce_write_{wf}"),
                    "copy_theorem": format!("c_{id}_f{f}_copy_exec"),
                    "worker_theorem": format!("c_{id}_f{f}_worker_exec"),
                    "caller_theorem": format!("c_{id}_f{f}_caller_exec"),
                    "caller_entry": format!("c_{id}_f{f}_caller_entry"),
                    "entry": map_entry,
                    "caller": {
                        "symbol": caller_sym,
                        "address": c_win_addr,
                        "offset": c_win_off,
                        "window": c_win_len
                    },
                    "worker": {
                        "symbol": wk["symbol"],
                        "address": wk["address"],
                        "offset": wk["offset"],
                        "window": wk["window"]
                    },
                    "copier": {
                        "symbol": cp["symbol"],
                        "address": cp["address"],
                        "offset": cp["offset"],
                        "window": cp["window"]
                    },
                    "phases": phases,
                    "step_alloc_cap": 128,
                    "copy_alloc_cap": 128,
                    "open": [],
                    "requires": [
                        "producer_layout_valid_and_disjoint_spans",
                        "caller_arena_bump_capacity_within_producer_budget",
                        "aligned_16_byte_arena_allocations_and_lifo_subregions"
                    ]
                })
            } else {
                if BTreeSet::from([
                    w_addr,
                    c_addr,
                    s_addr,
                    r_addr,
                    wk["address"].as_u64().unwrap(),
                    cp["address"].as_u64().unwrap(),
                ])
                .len()
                    != 6
                {
                    return Err(format!(
                        "colliding worker/writer addresses for {write_root}"
                    ));
                }
                serde_json::json!({
                    "mode": "worker",
                    "theorem": format!("c_{id}_f{f}_produce_write_{wf}"),
                    "copy_theorem": format!("c_{id}_f{f}_copy_exec"),
                    "worker_theorem": format!("c_{id}_f{f}_worker_exec"),
                    "entry": map_entry,
                    "worker": {
                        "symbol": wk["symbol"],
                        "address": wk["address"],
                        "offset": wk["offset"],
                        "window": wk["window"]
                    },
                    "copier": {
                        "symbol": cp["symbol"],
                        "address": cp["address"],
                        "offset": cp["offset"],
                        "window": cp["window"]
                    },
                    "phases": phases,
                    "step_alloc_cap": 128,
                    "copy_alloc_cap": 128,
                    "open": ["member_caller_entry"],
                    "requires": [
                        "producer_layout_valid_and_disjoint_spans",
                        "caller_arena_bump_capacity_within_worker_budget",
                        "aligned_16_byte_arena_allocations_and_lifo_subregions"
                    ]
                })
            };
            expected_w["producer"] = expected_prod;
            produce_root_opt = Some(produce_root);
        }

        if perm != [0, 1, 2, 3]
            || addrs.len() != 4
            || w != &expected_w
            || !roots.insert(write_root)
        {
            return Err(format!("invalid native output writer {write_root}"));
        }
        self.0.insert(write_root);
        if let Some(produce_root) = produce_root_opt {
            if !roots.insert(produce_root) {
                return Err(format!("duplicate producer-to-writer theorem {produce_root}"));
            }
            self.0.insert(produce_root);
        }
        Ok(write_root)
    }

    pub(super) fn check(&self, declarations: &BTreeMap<String, Decl>) -> Result<(), String> {
        for &name in &self.0 {
            let d = declarations
                .get(name)
                .ok_or_else(|| format!("missing artifact theorem {name}"))?;
            if d.module != "Artifact" {
                return Err(format!(
                    "artifact proof {name} belongs to module {}, expected Artifact",
                    d.module
                ));
            }
            if !d.theorem() || !d.has_body() {
                return Err(format!(
                    "artifact proof {name} requires a theorem with a body"
                ));
            }
        }
        Ok(())
    }
}

// A scalar refinement is all-or-none. Recover the group from the
// imported law, independently of manifest order or theorem spelling.
pub(super) fn references(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    use std::fmt::Write;

    let a = &m["artifact"];
    let mut groups = BTreeMap::new();
    for row in a["bindings"].as_array().into_iter().flatten() {
        let id = super::ordinal(row)?;
        let root = super::theorem(row, "theorem")?;
        let proof = ds
            .get(root)
            .ok_or_else(|| format!("missing artifact theorem {root}"))?;
        let claim = format!("c_{id}");
        // The row can lose both reference fields and point at a valid
        // invocation theorem. Consult the imported model law as well.
        // A receiver law also uses Refines but explicitly invokes the
        // member on state and has its own linked observation.
        let member = row["function"].as_u64();
        let scalar = ds.get(&claim).is_some_and(|law| {
            law.type_uses.contains("HaleIR.Refines")
                && !member
                    .is_some_and(|f| law.type_uses.contains(&format!("Functional.invoke_{f}")))
        });
        if !scalar
            && !proof.type_uses.contains("HaleReference.Computes")
            && row.get("reference_function").is_none()
            && row.get("reference_symbol").is_none()
        {
            continue;
        }
        let f = member.ok_or("missing linked member")?;
        let spec = row["reference_function"]
            .as_u64()
            .ok_or("missing reference function")?;
        let symbol = row["reference_symbol"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing reference symbol")?;
        let mut laws = super::rows(m, "obligations")?
            .iter()
            .filter(|o| o["ordinal"] == id);
        let law = &laws.next().ok_or("missing reference obligation")?["law"];
        if laws.next().is_some() || law["predicate"] != "refines" || law["operand"] != symbol {
            return Err(format!("wrong reference symbol for {claim}"));
        }
        let mut entries = super::rows(a, "entries")?
            .iter()
            .filter(|e| e["function"] == f);
        let entry = entries
            .next()
            .ok_or_else(|| format!("missing linked entry for {root}"))?;
        if entries.next().is_some()
            || !row["symbol"].as_str().is_some_and(|s| !s.is_empty())
            || entry["symbol"] != row["symbol"]
            || entry["invocation"] != format!("invoke_{f}")
            || !proof.proof_uses.contains(&claim)
            || !proof.proof_uses.contains(&format!("refine_{f}"))
        {
            return Err(format!(
                "linked reference mismatch for {root}, expected member {f} of {claim}"
            ));
        }
        let (g, members) = groups.entry(id).or_insert_with(|| (spec, BTreeMap::new()));
        if *g != spec || members.insert(f, root).is_some() {
            return Err(format!("inconsistent reference group for {claim}"));
        }
    }

    let mut checks = String::new();
    for (id, (reference, members)) in groups {
        // Only numbers and validated, unqualified theorem names enter Lean.
        let members = members
            .iter()
            .map(|(f, root)| format!("({f}, Name.mkSimple \"{root}\")"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(checks, "run_cmd Lean.Elab.Command.liftTermElabM do\n  checkReference `c_{id} {reference} [{members}]").unwrap();
    }
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn artifact_ownership_comes_from_the_imported_module() {
        let targets = BTreeMap::from([("lotus_arena_destroy".to_owned(), 64)]);
        let settle =
            crate::verbs::buffer_reports::linked(7, "settle", &[1, 2], &targets, [4096, 0, 32]);
        let m = json!({
            "files":{"Artifact.lean":"digest","Derivation.lean":"digest"},
            "theorems":[{"ordinal":4,"theorem":"c_4"}],"not_emitted":[],
            "buffers":[{"function":7, "theorem":"bounds_7",
                "store":{"theorem":"store_7", "little_endian":{"theorem":"bytes_7"}},
                "execution":{"status":"proved", "theorem":"execution_7"}}],
            "derivation":{"theorem":"derivation_checked","runs":[]},
            "artifact":{
                "bindings":[{"ordinal":4,"theorem":"arbitrary","cost_theorem":"latency"}],
                "entries":[{"invocation":"enter","runtime":{"execution":"execute","abort":"stop"},
                    "regions":{"theorem":"limits","execution":"scratch"}}],
                "command":{"theorem":"print","prints":"renders","input_frame":"readback",
                    "reference_outcome":"c_4_outcome"},
                "buffers":[settle],
                "allocator":{"theorem":"allocate","growth":{"theorem":"grow"}},
                "coverage":{"call_sites":[{"enclosing_theorem":"enter"}]}
            }
        });
        let mut linked = Roots::default();
        let (all, _) = super::super::inventory_with_origins(&m, &mut linked).unwrap();
        let mut ds = BTreeMap::new();
        for name in all {
            let module = match name {
                "c_4" | "bounds_7" | "store_7" | "bytes_7" | "execution_7" => "Proofs",
                "derivation_checked" => "Derivation",
                _ => "Artifact",
            };
            let d = json!({"name":name, "module":module,"kind":"theorem","signature":"",
                "body_present":true,"sorry":false,"unsafe":false,"native_decide":false,
                "type_uses":[],"proof_uses":["c_4"]});
            ds.insert(name.to_owned(), serde_json::from_value(d).unwrap());
        }
        linked.check(&ds).unwrap();
        for (name, module) in [
            ("arbitrary", "Main"),
            ("latency", "Proofs"),
            ("enter", "Artifact.Foreign"),
            ("execute", "Derivation"),
            ("stop", "Proofs"),
            ("limits", "Main"),
            ("scratch", "Proofs"),
            ("print", "Proofs"),
            ("renders", "Proofs"),
            ("readback", "Derivation"),
            ("allocate", "Proofs"),
            ("grow", "Main"),
            ("carries_7", "Main"),
        ] {
            ds.get_mut(name).unwrap().module = module.into();
            let error = linked.check(&ds).unwrap_err();
            assert!(error.contains(name) && error.contains(module), "{error}");
            ds.get_mut(name).unwrap().module = "Artifact".into();
        }
        // Package exports omit sizes. Legacy declaration dumps instead
        // supplied only a positive byte count. Explicit absence wins.
        for (size, present, ok) in [
            (None, Some(true), true),
            (Some(1), None, true),
            (Some(1), Some(false), false),
            (Some(0), Some(true), false),
            (None, None, false),
        ] {
            let d = ds.get_mut("arbitrary").unwrap();
            d.body_bytes = size;
            d.body_present = present;
            assert_eq!(linked.check(&ds).is_ok(), ok);
        }
        let d = ds.get_mut("arbitrary").unwrap();
        d.body_present = Some(true);
        d.kind = "def".into();
        assert!(linked.check(&ds).is_err());
        ds.remove("arbitrary");
        assert!(linked.check(&ds).is_err());
    }
}
