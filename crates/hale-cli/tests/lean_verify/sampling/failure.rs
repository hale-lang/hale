use super::{emit, fs, lake, replay, scratch, Command};

#[test]
fn a_refused_request_cannot_commit_an_event_or_hide_the_error_state() {
    let src = include_str!("../../fixtures/demand_thresholds/main.hl")
        .replace("fn main() {", "fn main() {\n    println(\"Levels\");");
    let dir = scratch("sampled-driver");
    let m = emit(&dir, &src, true, true);
    let out = &m["sampling"][0]["output"];
    assert_eq!(out["trace"]["theorem"], "c_1_sampling_1_trace");
    assert_eq!(out["trace"]["status"], "conditional");
    assert_eq!(out["frames"]["theorem"], "c_1_sampling_1_frames");
    assert_eq!(out["frames"]["status"], "conditional");
    assert_eq!(out["source"]["status"], "checked");
    assert_eq!(out["source"]["bindings"], 2);
    assert_eq!(out["source"]["printed_slot"], 1);
    assert_eq!(out["source"]["theorem"], "c_1_sampling_1_command");
    assert_eq!(out["visibility"]["scene"]["status"], "open");
    replay(&dir);
    if let Some(lake) = lake() {
        let check = |source: &str, valid: bool| {
            fs::write(dir.join("Trace.lean"), source).unwrap();
            let out = Command::new(&lake)
                .current_dir(dir.join("pkg"))
                .args(["env", "lean", "../Trace.lean"])
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&out.stdout);
            assert_eq!(out.status.success(), valid, "{log}");
            if !valid {
                assert!(log.contains("error"), "{log}");
            }
        };
        check(include_str!("failure.lean"), true);

        // Re-elaborate the lexical source and projection with the
        // original reduction, trace and update body fixed.
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        let source = proof
            .split("\n\n")
            .find(|s| s.contains("def sweep_1_1_source :"))
            .unwrap();
        let projection = proof
            .split("\n\n")
            .find(|s| s.contains("theorem c_1_sampling_1_command :"))
            .unwrap();
        let original = format!("import Proofs\nopen HaleCore\n{source}\n\n{projection}")
            .replace("sweep_1_1_source", "changed_source")
            .replace("c_1_sampling_1_command", "changed_command");
        check(&original, true);
        for (from, to) in [
            (".text \"Levels\"", ".text \"Level\""),
            ("(.loop 3 ", "(.loop 2 "),
            ("(.lit (0 : BitVec 64)) 5", "(.lit (0 : BitVec 64)) 4"),
            ("(.draw 7 ", "(.draw 8 "),
            ("(.bind (.sub ", "(.bind (.add "),
            ("(.arg ⟨4, by decide⟩)]", "(.arg ⟨3, by decide⟩)]"),
            ("(.arg ⟨1, by decide⟩)))\n", "(.arg ⟨0, by decide⟩)))\n"),
        ] {
            assert_eq!(original.matches(from).count(), 1, "{from}");
            check(&original.replace(from, to), false);
        }

        // Recheck a clean second copy against the package dependencies,
        // then independently corrupt the request or the stop transition.
        let rules = include_str!("../../../../../lean/Verification/SampledTrace.lean")
            .replace("HaleIR.Sampling.Host", "HaleIR.Sampling.Probe");
        let clean = format!("import Proofs\n{rules}");
        check(&clean, true);
        for (from, to) in [
            (
                "(t p).map (Event.draw d.domain) ++ [.line (toString (d.pixel p (t p)))]",
                ".line (toString (d.pixel p (t p))) :: (t p).map (Event.draw d.domain)",
            ),
            (
                "Event.draw d.domain) ++ [.line",
                "Event.draw (d.domain + 1)) ++ [.line",
            ),
            (
                "⟨[], q, some (x.request, e)⟩",
                "⟨[x], q, some (x.request, e)⟩",
            ),
            (
                "⟨[], q, some (x.request, e)⟩",
                "⟨[], s, some (x.request, e)⟩",
            ),
        ] {
            assert_eq!(clean.matches(from).count(), 1);
            check(&clean.replace(from, to), false);
        }
        let rules = include_str!("../../../../../lean/Verification/ObservedFrames.lean")
            .replace("HaleIR.Sampling.Recording", "HaleIR.Sampling.Readback");
        let clean = format!("import Proofs\n{rules}");
        check(&clean, true);
        for (from, to) in [
            ("f * draws", "f + draws"),
            ("here + later", "here - later"),
            ("r.failure.isNone", "true"),
            ("canonical data then", "true then"),
        ] {
            assert_eq!(clean.matches(from).count(), 1);
            check(&clean.replace(from, to), false);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
