//! GH #382 phase 1 — claims across a seed boundary.
//!
//! The motivating shape is exactly this fixture: two wings imported
//! as seeds, an isolation law declared once in the app's main locus,
//! and a shared literal subject as the boundary-crossing temptation.
//!
//! What travels through the mangle stage and must survive it:
//!   - `delta::*` — the glob expands the imported seed's decls via
//!     the same rename table codegen resolves `alias::Name` through;
//!   - `gamma::Research` — a qualified member canonicalized to the
//!     mangled decl at the mangle stage (#334's path — never by
//!     name-suffix matching);
//!   - the witness, demangled back to author spelling
//!     (`delta::Triage`, not `__lib_lib_delta_d_Triage`).

use std::path::PathBuf;
use std::process::Command;

fn check() -> String {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/xseed-claims/app");
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&fixture)
        .output()
        .expect("run hale check");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn an_isolation_claim_fires_across_seed_boundaries() {
    let out = check();
    assert!(
        out.contains("claim `iso_dg` violated"),
        "the cross-wing publish must violate the isolation claim:\n{}",
        out
    );
    assert!(
        out.contains("org.metrics"),
        "the witness must name the crossing subject:\n{}",
        out
    );
}

/// The witness names what the author wrote, not merged symbols. A
/// mangled name in a diagnostic points at something that appears
/// nowhere in their source and cannot be searched for.
#[test]
fn the_witness_is_demangled_to_author_spelling() {
    let out = check();
    assert!(
        out.contains("delta::Triage::on_task")
            && out.contains("gamma::Research::on_metric"),
        "the path must be in author spelling:\n{}",
        out
    );
    assert!(
        !out.contains("__lib_"),
        "no mangled symbol may leak into the witness:\n{}",
        out
    );
}

/// Group resolution across the boundary: neither the glob nor the
/// qualified member may produce an unknown-name or vacuity error —
/// the ONLY finding is the violation itself.
#[test]
fn cross_seed_members_resolve_without_noise() {
    let out = check();
    assert!(
        !out.contains("names no") && !out.contains("vacuously"),
        "cross-seed members must resolve cleanly:\n{}",
        out
    );
}

/// A library's role is a name of its own (`spec/types.md` § Roles): a
/// program's fn, locus or topic spelled like an imported role is still the
/// program's. The role's row in the import table held its bare name, which
/// every reader of the table took for an imported declaration's: `program`
/// left the program's `admin` out, so a claim it broke was certified, the
/// glob `lib::*` took it in, and the artifact wrote the role's path over it
/// and inside any claim's name that held the word (downstream handoff).
mod a_declaration_spelled_like_an_imported_role {
    use super::*;

    /// `app` over a library that declares `role <role>;`.
    fn seeds(tag: &str, role: &str, app: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hale_xseed_role_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (name, text) in [
            (
                "lib/lib.hl",
                format!("role {role};\ntype Acted {{ n: Int; }}\ntopic AdminActed {{ payload: Acted; }}\nfn one() -> Int {{ return 1; }}\n"),
            ),
            ("app/main.hl", app.to_string()),
        ] {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
            std::fs::write(path, text).expect("write");
        }
        dir
    }

    fn hale(dir: &std::path::Path, args: &[&str]) -> (bool, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_hale")).args(args).arg(dir.join("app")).output().expect("run hale");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    /// The program's `admin` prints, against a claim that nothing of the
    /// program's does; refused whatever the library's role is called.
    #[test]
    fn is_the_programs_in_a_claim_over_the_program() {
        let app = "import \"../lib\" as lib;\nfn admin() { println(\"printed\"); }\nfn quiet() -> Int { return lib::one(); }\n\
                   group checked = program except { main };\n\
                   main locus App {\n    params { n: Int = 0; }\n    claims { silent: forbid reaches(checked, effects(stdio)); }\n    run() { self.n = quiet(); }\n}\n\
                   fn main() { admin(); App { }; }\n";
        for role in ["admin", "other"] {
            let dir = seeds(&format!("program_{role}"), role, app);
            let (ok, out, err) = hale(&dir, &["check"]);
            assert!(!ok && format!("{out}{err}").contains("claim `silent` violated"), "role {role}:\n{out}{err}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// And it is not the library's: a claim over `lib::*` does not hold it.
    #[test]
    fn is_not_the_librarys_in_a_glob() {
        let app = "import \"../lib\" as lib;\nfn admin() { println(\"printed\"); }\ngroup theirs = { lib::* };\n\
                   main locus App {\n    params { n: Int = 0; }\n    claims { silent: forbid reaches(theirs, effects(stdio)); }\n    run() { self.n = lib::one(); }\n}\n\
                   fn main() { admin(); App { }; }\n";
        let dir = seeds("glob", "admin", app);
        let (ok, out, err) = hale(&dir, &["check"]);
        assert!(ok, "{out}{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The artifact names the program's declarations, and its claims, as
    /// they are written: a law row's name is its claim's, which `hale fleet
    /// check` holds the two to.
    #[test]
    fn is_named_as_written_in_the_artifact() {
        let app = "import \"../lib\" as lib;\nfn admin() -> Int { return 1; }\n\
                   locus Voice { bus { publish lib::AdminActed; } fn say(n: Int) { lib::AdminActed <- lib::Acted { n: n }; } }\n\
                   locus Ear {\n    params { heard: Int = 0; }\n    bus { subscribe lib::AdminActed as on_acted; }\n    fn on_acted(a: lib::Acted) { self.heard = self.heard + a.n; }\n}\n\
                   main locus App {\n    params { voice: Voice = Voice { }; ear: Ear = Ear { }; }\n\
                       claims { one_admin_voice: count publishers(topic lib::AdminActed) == 1; }\n    run() { self.voice.say(admin()); }\n}\n\
                   fn main() { App { }; }\n";
        let dir = seeds("artifact", "admin", app);
        let (ok, out, err) = hale(&dir, &["check", "--dump-topology"]);
        assert!(ok, "{out}{err}");
        let v: serde_json::Value = serde_json::from_str(&out[out.find('{').expect("json")..]).expect("the artifact");
        assert_eq!(v["claims"][0]["name"], "one_admin_voice");
        assert_eq!(v["law"]["rows"][0]["name"], "one_admin_voice");
        let listed: Vec<&str> = v["sorts"]["fns"].as_array().expect("sorts.fns").iter().filter_map(|f| f.as_str()).collect();
        assert!(listed.contains(&"admin") && !listed.iter().any(|f| f.contains("role:")), "{listed:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
