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
