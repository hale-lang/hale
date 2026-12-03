//! GH #2256: a publish on a topic the main locus binds to an adapter of
//! an imported seed (`bindings { Pinged: sink::Out { }; }`) is handed to
//! that adapter's `send`, so an adopted constitution forbidding what the
//! `send` reaches is refused, with the publish in the witness. The walk
//! used to add no edge for the binding, and `hale check` passed.

use std::path::PathBuf;
use std::process::Command;

fn check(dir: &str) -> (bool, String) {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/xseed-bound-adapter")
        .join(dir);
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&fixture)
        .output()
        .expect("run hale check");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// The issue's repro: the bound publish reaches `sink::forbidden`
/// through the adapter's `send`.
#[test]
fn a_bound_publish_reaches_the_imported_adapter_s_send() {
    let (ok, out) = check("app");
    assert!(!ok, "{out}");
    let witness = "claim `never_forbidden` violated: `program` reaches `law::forbidden` — witness: \
                   `Pinger::ping` -(publishes \"Pinged\")-> `sink::Out::send` -> `sink::forbidden`";
    assert!(out.contains(witness), "missing `{witness}`:\n{out}");
}

/// The control: with the topic unbound, nothing reaches the adapter.
#[test]
fn an_unbound_publish_holds() {
    let (ok, out) = check("control");
    assert!(ok, "{out}");
    assert!(!out.contains("never_forbidden"), "{out}");
}

/// The application's law, checked through an import, is judged in its own
/// world (GH #2217), where its `bindings` bind: a peer that imports it is
/// refused as `hale check app` is.
#[test]
fn an_imported_application_s_law_sees_its_own_binding() {
    let (ok, out) = check("peer/peer.hl");
    assert!(!ok, "{out}");
    let witness = "claim `app::never_forbidden` violated: `app::program` reaches `law::forbidden` — witness: \
                   `app::Pinger::ping` -(publishes \"app::Pinged\")-> `sink::Out::send` -> `sink::forbidden`";
    assert!(out.contains(witness), "missing `{witness}`:\n{out}");
}
