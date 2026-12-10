//! #392 thread 2 — library-tier claims: a top-level `claims { }`
//! block in a library seed travels with the import and re-evaluates
//! in every closing build.
//!
//! The fixture is the motivating shape: the payments seed swears
//! `count subscribers(topic Charges) <= 1` about its own boundary.
//! Checked alone, it holds (its `Wire` is the one settler). The app
//! then quietly wires a second subscriber — legal bus plumbing —
//! and the library's own law refuses the closing build, attributed
//! (`pay::single_settle`) and pointing at the library's source.

use std::path::PathBuf;
use std::process::Command;

fn check(rel: &str) -> String {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/xseed-library-claims")
        .join(rel);
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&target)
        .output()
        .expect("run hale check");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The library alone satisfies its own law.
#[test]
fn the_library_holds_in_its_own_world() {
    let out = check("lib/pay");
    assert!(
        !out.contains("violated") && out.contains("ok"),
        "the seed's own world satisfies its claims:\n{}",
        out
    );
}

/// CANARY — the closing build re-evaluates the traveled claim over
/// the merged world and refuses the app's second subscriber, with
/// seed attribution and demangled names.
#[test]
fn the_traveled_claim_refuses_the_closing_build() {
    let out = check("app");
    assert!(
        out.contains("claim `pay::single_settle` violated"),
        "the library's law must fire at close, attributed:\n{}",
        out
    );
    assert!(
        out.contains("`Audit`") && out.contains("`pay::Wire`"),
        "the countermodel must name both subscribers in author \
         spelling:\n{}",
        out
    );
    assert!(
        out.contains("p.hl"),
        "the violation must point at the library's own claim line:\n{}",
        out
    );
    assert!(
        !out.contains("__lib_"),
        "no mangled symbol may appear in a law diagnostic:\n{}",
        out
    );
    // The sibling claim that stays satisfied at close reports
    // nothing — traveling law is still ordinary law.
    assert!(
        !out.contains("`pay::wired`"),
        "a satisfied traveled claim must stay silent:\n{}",
        out
    );
}


// ===================== set differences across seeds (F.69, GH #2223) ====

/// `hale check` over the `xseed-difference` fixture.
fn check_difference(rel: &str) -> String {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/xseed-difference")
        .join(rel);
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&target)
        .output()
        .expect("run hale check");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The application alone: `guarded = base except { quiet }` is `{ noisy }`,
/// which prints, so its law is violated with `noisy` as the witness; the
/// inline `program except { quiet }` holds `noisy` too.
#[test]
fn a_difference_s_law_is_violated_in_its_own_world() {
    let out = check_difference("lib/app");
    assert!(
        out.contains("claim `silent` violated") && out.contains("noisy"),
        "the application's own check refuses it:\n{}",
        out
    );
    assert!(
        out.contains("claim `silent_inline` violated: `program except { quiet }` reaches"),
        "the inline difference bites the same way, spelled as written:\n{}",
        out
    );
}

/// CANARY — imported into a host that declares its own `base` and
/// `quiet` (with nothing noisy in them) and spells the same inline set
/// over its own `program`, the differences' bases and exclusions still
/// name the application's declarations, so both laws are refused here
/// too, while the host's own holds. A base that resolved to the
/// importer's group, or an inline set the importer's same spelling
/// answered, would make the imported law hold over a stranger's members.
#[test]
fn an_imported_difference_keeps_its_seed_s_base_and_exclusions() {
    let out = check_difference("importer");
    assert!(
        out.contains("claim `app::silent` violated") && out.contains("noisy"),
        "the imported law must still be judged over the application's own `base`:\n{}",
        out
    );
    assert!(
        out.contains("claim `app::silent_inline` violated: `app::program except { quiet }` reaches"),
        "the imported inline set is the application's own `program` less its `quiet`:\n{}",
        out
    );
    assert!(!out.contains("host_quiet"), "the host's same-spelled set prints nothing:\n{}", out);
    assert!(
        !out.contains("__lib_") && !out.contains("except@"),
        "no mangled or synthesized name may appear in a law diagnostic:\n{}",
        out
    );
}

fn check_listens(rel: &str) -> String {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/xseed-listens")
        .join(rel);
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&target)
        .output()
        .expect("run hale check");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The application alone (F.69, GH #2227): its `Api` binds the `const`
/// `PUBLIC`, `0.0.0.0`, so `api_local` is violated at the listener, with
/// the builder, the transport and the value.
#[test]
fn a_listens_law_is_violated_in_its_own_world() {
    let out = check_listens("lib/app");
    assert!(
        out.contains("claim `api_local` violated: `Api` builds `std::http::Server` bound to `0.0.0.0`"),
        "the application's own check refuses it:\n{}",
        out
    );
}

/// CANARY — imported into a host that declares a `PUBLIC` of its own on
/// loopback, the application's law still reads the application's `const`
/// and is refused here too, under its alias; the host's law over the
/// imported locus reads the same address; the host's law over its own
/// listener holds. A `const` resolved by bare name across seeds would have
/// made the imported law hold over a stranger's value.
#[test]
fn an_imported_listens_law_reads_its_own_seed_s_const() {
    let out = check_listens("importer");
    assert!(
        out.contains("claim `app::api_local` violated: `app::Api` builds `std::http::Server` bound to `0.0.0.0`"),
        "the imported law must still read the application's own `PUBLIC`:\n{}",
        out
    );
    assert!(
        out.contains("claim `imported_local` violated: `app::Api` builds `std::http::Server` bound to `0.0.0.0`"),
        "the host's law over the imported locus reads the same address:\n{}",
        out
    );
    assert!(!out.contains("host_local"), "the host's own loopback listener holds:\n{}", out);
    assert!(!out.contains("__lib_"), "no mangled name may appear in a law diagnostic:\n{}", out);
}

fn check_builds(rel: &str) -> String {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/xseed-builds")
        .join(rel);
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&target)
        .output()
        .expect("run hale check");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The application alone (F.69, GH #2224): `HostedFetch::get` builds a
/// `Reader` setting `bearer`, so `fetch_clean` is violated at the literal,
/// with the builder, the type and the field.
#[test]
fn a_builds_law_is_violated_in_its_own_world() {
    let out = check_builds("lib/app");
    assert!(
        out.contains("claim `fetch_clean` violated: `HostedFetch::get` builds `Reader` setting `bearer`"),
        "the application's own check refuses it:\n{}",
        out
    );
}

/// CANARY — imported into a host that declares a `Reader` of its own, the
/// application's law still reads the application's `Reader` and is refused
/// here too, under its alias; the host's law naming that type through the
/// alias reads the same literal; the host's laws over its own `Reader`
/// hold, the imported fetch's literal being of another type. A type
/// resolved by bare name across seeds would have made the host's law over
/// the imported locus bite on a stranger's literal, or the imported law
/// hold over the host's type.
#[test]
fn an_imported_builds_law_reads_its_own_seed_s_type() {
    let out = check_builds("importer");
    assert!(
        out.contains("claim `app::fetch_clean` violated: `app::HostedFetch::get` builds `app::Reader` setting `bearer`"),
        "the imported law must still read the application's own `Reader`:\n{}",
        out
    );
    assert!(
        out.contains("claim `imported_clean` violated: `app::HostedFetch::get` builds `app::Reader` setting `bearer`"),
        "the host's law over the imported locus names the type through the alias:\n{}",
        out
    );
    assert!(!out.contains("host_clean"), "the host's own fetch sets no bearer:\n{}", out);
    assert!(!out.contains("imported_builds_no_host_reader"), "the imported fetch builds `app::Reader`, not the host's `Reader`:\n{}", out);
    assert!(!out.contains("__lib_"), "no mangled name may appear in a law diagnostic:\n{}", out);
}

/// The law rows the artifact states name an imported type by the author's
/// spelling, as the claim's form does: admission renders the form from the
/// typed law and refuses an artifact where the two disagree (review of
/// #2350: the row carried the mangled name).
#[test]
fn an_imported_builds_law_row_displays_the_type_as_written() {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xseed-builds/importer");
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).arg("check").arg(&target).arg("--dump-topology").output().expect("run hale check");
    let text = String::from_utf8_lossy(&out.stdout);
    let start = text.find('{').unwrap_or_else(|| panic!("no artifact on stdout:\n{text}"));
    let v: serde_json::Value = serde_json::from_str(&text[start..]).unwrap_or_else(|e| panic!("{e}:\n{text}"));
    let rows = v["law"]["rows"].as_array().expect("law rows");
    for name in ["imported_clean", "app::fetch_clean"] {
        let row = rows.iter().find(|r| r["name"] == name).unwrap_or_else(|| panic!("no row `{name}`"));
        assert_eq!(row["law"]["type"]["display"], "app::Reader", "{name}: {row}");
        let form = v["claims"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap()["form"].clone();
        assert!(form.as_str().unwrap().contains("app::Reader { bearer }"), "{name}: {form}");
    }
}

fn check_flows(rel: &str) -> String {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xseed-flows").join(rel);
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).arg("check").arg(&target).output().expect("run hale check");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// The application alone (F.69, GH #2226): `Api::submit` formats the
/// prompt into a header through a helper and publishes it, so
/// `no_prompt_in_the_stream` is violated, the witness naming the caller,
/// the sink, the argument and the path through the helper.
#[test]
fn a_flows_law_is_violated_in_its_own_world() {
    let out = check_flows("lib/app");
    assert!(
        out.contains("claim `no_prompt_in_the_stream` violated: `Api::submit` passes a value of `Request.prompt` to `stream_publish` as argument 1 (from a read of `.prompt` in `header_of`: header_of → Api::submit)"),
        "the application's own check refuses it:\n{out}"
    );
}

/// CANARY — imported into a host that declares a `Request` of its own, the
/// application's law still reads the application's `Request` and is
/// refused under its alias; the host's law naming that type through the
/// alias reads the same flow; the host's law over its own `Request` holds,
/// the imported helper's read being of another type's prompt. A source
/// type resolved by bare name across seeds would have made the host's law
/// bite on a stranger's read, or the imported law hold over the host's.
#[test]
fn an_imported_flows_law_reads_its_own_seed_s_type() {
    let out = check_flows("importer");
    assert!(
        out.contains("claim `app::no_prompt_in_the_stream` violated: `app::Api::submit` passes a value of `app::Request.prompt` to `app::stream_publish` as argument 1"),
        "the imported law must still read the application's own `Request`:\n{out}"
    );
    assert!(
        out.contains("claim `imported_prompt` violated: `app::Api::submit` passes a value of `app::Request.prompt` to `app::stream_publish`"),
        "the host's law through the alias reads the same flow:\n{out}"
    );
    assert!(!out.contains("host_clean"), "the host's own `Request` reaches no sink:\n{out}");
}

/// The artifact's law row displays the imported source type as written,
/// and the `flows` section is stated for a program with a flows law.
#[test]
fn an_imported_flows_law_row_displays_the_type_as_written() {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xseed-flows/importer");
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).arg("check").arg(&target).arg("--dump-topology").output().expect("run hale check");
    let text = String::from_utf8_lossy(&out.stdout);
    let start = text.find('{').unwrap_or_else(|| panic!("no artifact on stdout:\n{text}"));
    let v: serde_json::Value = serde_json::from_str(&text[start..]).unwrap_or_else(|e| panic!("{e}:\n{text}"));
    let rows = v["law"]["rows"].as_array().expect("law rows");
    for name in ["imported_prompt", "app::no_prompt_in_the_stream"] {
        let row = rows.iter().find(|r| r["name"] == name).unwrap_or_else(|| panic!("no row `{name}`"));
        assert_eq!(row["law"]["source"]["display"], "app::Request", "{name}: {row}");
        assert_eq!(row["law"]["field"]["display"], "prompt", "{name}: {row}");
        let form = v["claims"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap()["form"].clone();
        assert!(form.as_str().unwrap().contains("forbid flows(app::Request.prompt, args("), "{name}: {form}");
    }
    let nodes = v["flows"]["nodes"].as_array().expect("the flows section");
    assert!(nodes.iter().any(|n| n["owner"] == "app::header_of" && n["field"] == "prompt"), "the imported helper's read is stated");
}

/// A law an imported main owns is judged with its own world's summaries
/// (review of #2352): the application's tag shaper returns a constant, so
/// `no_prompt_in_tags` holds alone; the importer's `Echo` hands back what it
/// is given and conforms to the application's interface, but it is no
/// implementation in the application's world, so the imported law holds
/// too — a summary computed over the whole program made `tag_of` return
/// its argument through `Echo` and the imported law violated. The host's
/// `HostApi` builds its label with the application's `header_of`, whose
/// return a prompt reaches: a host locus's default is no caller in the
/// application's world, so the imported law is not uncertified at it.
#[test]
fn an_imported_flows_law_keeps_its_world_s_implementations() {
    let alone = check_flows("lib/app");
    assert!(!alone.contains("no_prompt_in_tags"), "the application's law holds alone:\n{alone}");
    let imported = check_flows("importer");
    assert!(!imported.contains("no_prompt_in_tags"), "and imported, over its own world's shaper:\n{imported}");
}
