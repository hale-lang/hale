//! GH #2230: a seed imported only so the law's names resolve (a policy
//! seed) emits no codec.
//!
//! `law/` imports `dep/` for its group (`group client = { dep::* }`) and
//! the program imports `law/` for its constitution. Nothing builds
//! `dep::Client` or publishes `dep::Msgs`, yet the binary carried the
//! payload's two decoders: `main`'s prelude told the runtime every
//! payload type's wire decoder, and that call was the decoders' only
//! use. It now names a type's decoders only where something reads the
//! local one, so the program with the policy import has the symbols of
//! the program without it. The control builds the client and
//! subscribes, and keeps them.

use std::path::Path;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

const DEP: &str = r#"type Msg { id: Int; body: String; tags: [String; 4]; }
topic Msgs { payload: Msg; subject: "dep.msgs"; }

locus Client {
    params { n: Int = 0; }
    bus { publish Msgs; }
    fn send(id: Int) {
        Msgs <- Msg { id: id, body: "x", tags: ["a", "b", "c", "d"] };
    }
    fn count() -> Int { return self.n; }
}

fn helper(x: Int) -> Int { return x * 2; }
"#;

const LAW: &str = r#"import "../dep" as dep;

group client = { dep::* };

constitution NeverClient {
    never_client: forbid reaches(program, client);
}
"#;

/// The names in the binary's symbol table that `marker` begins, sorted.
fn symbols(bin: &Path, marker: &str) -> Vec<String> {
    let image = std::fs::read(bin).expect("the built binary");
    let mut out: Vec<String> = Vec::new();
    let m = marker.as_bytes();
    let mut i = 0;
    while i + m.len() <= image.len() {
        if &image[i..i + m.len()] == m {
            let end = image[i..].iter().position(|b| *b == 0 || !b.is_ascii_graphic()).map_or(image.len(), |n| i + n);
            out.push(String::from_utf8_lossy(&image[i..end]).to_string());
            i = end;
        } else {
            i += 1;
        }
    }
    out.sort();
    out.dedup();
    out
}

fn build(tag: &str, main: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = harness::unique_dir(tag);
    for (rel, src) in [("dep/dep.hl", DEP), ("law/law.hl", LAW), ("app/main.hl", main)] {
        let f = dir.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, src).unwrap();
    }
    let bin = harness::unique_bin(&format!("{tag}_bin"));
    build_opts::build_seed_dir(&dir.join("app/main.hl"), &bin, &build_opts::options()).expect("it builds");
    (dir, bin)
}

#[test]
fn a_policy_import_emits_no_codec() {
    let (with_dir, with) = build(
        "policy_with",
        "import \"../law\" as law;\n\nmain locus App {\n    params { n: Int = 0; }\n}\n\nfn main() { App { }; println(\"hi\"); }\n",
    );
    let (without_dir, without) =
        build("policy_without", "main locus App {\n    params { n: Int = 0; }\n}\n\nfn main() { App { }; println(\"hi\"); }\n");
    let (w, wo) = (symbols(&with, "__deserialize"), symbols(&without, "__deserialize"));
    let (ws, wos) = (symbols(&with, "__serialize"), symbols(&without, "__serialize"));
    for p in [&with, &without] {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_dir_all(&with_dir);
    let _ = std::fs::remove_dir_all(&without_dir);
    assert!(!w.iter().any(|s| s.contains("dep__Msg")), "no decoder of the policy seed's import's payload: {w:?}");
    assert_eq!(w, wo, "the decoders are the program's own: with the policy import as without it");
    assert_eq!(ws, wos, "and so are the encoders");
}

#[test]
fn a_built_client_keeps_its_codec() {
    let (dir, bin) = build(
        "policy_control",
        "import \"../law\" as law;\nimport \"../dep\" as dep;\n\nmain locus App {\n    params { c: dep::Client = dep::Client { }; }\n    bus { subscribe dep::Msgs as on_msg; }\n    fn on_msg(m: dep::Msg) { println(m.id); }\n    run() { self.c.send(1); }\n}\n\nfn main() { App { }; }\n",
    );
    let found = symbols(&bin, "__deserialize");
    let _ = std::fs::remove_file(&bin);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        found.iter().any(|s| s.starts_with("__deserialize_wire_") && s.contains("dep__Msg"))
            && found.iter().any(|s| s.starts_with("__deserialize___lib") && s.contains("dep__Msg")),
        "a subscription reads the payload's decoders, and both are registered: {found:?}"
    );
}
