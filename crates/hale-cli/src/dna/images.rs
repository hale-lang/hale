//! The images the habitat pulled or built on this machine, and only those:
//! kept in ledgers under its directory (`images/`, a reference a line), so
//! the ones a later image superseded go by their exact reference and a
//! forget removes the rest.
//!
//! `images/toolchain` is the habitat's own: the toolchain image `up` built
//! (`hale-habitat:<pin>`) or pulled (the release's published image, and the
//! tag it is given), each recorded only when this machine did not hold it
//! before. An image `--image` or `HALE_HABITAT_IMAGE` names is the person's
//! and never in it. `images/<project>` are an organism's own services'
//! images that compose pulled for them (`images_ledger_here`, dna/core).
//!
//! Nothing is ever forced: `docker image rm` refuses an image a container
//! still uses, and that one stays in its ledger for the next `up`. An image
//! another habitat's ledger on this machine names is never removed.

use std::path::{Path, PathBuf};

/// The habitat's own ledger, in `images/` under its directory.
pub(super) const TOOLCHAIN: &str = "toolchain";

fn ledger_dir(habitat_dir: &Path) -> PathBuf {
    habitat_dir.join("images")
}

/// The references a ledger names, in its order, each once.
fn read(path: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in std::fs::read_to_string(path).unwrap_or_default().lines().map(str::trim) {
        if is_reference(l) && !out.iter().any(|o| o == l) {
            out.push(l.to_string());
        }
    }
    out
}

fn write(path: &Path, refs: &[String]) -> Result<(), String> {
    if refs.is_empty() {
        let _ = std::fs::remove_file(path);
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir(dir);
        }
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    std::fs::write(path, refs.iter().map(|r| format!("{r}\n")).collect::<String>()).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Whether `r` is an image's reference: letters, digits and `._-/:@`, not
/// starting with `-` (never a flag to docker).
pub(super) fn is_reference(r: &str) -> bool {
    !r.is_empty() && !r.starts_with('-') && r.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c))
}

/// `refs` added to the habitat's own ledger.
pub(super) fn record(habitat_dir: &Path, refs: &[String]) -> Result<(), String> {
    let path = ledger_dir(habitat_dir).join(TOOLCHAIN);
    let mut all = read(&path);
    for r in refs.iter().filter(|r| is_reference(r)) {
        if !all.contains(r) {
            all.push(r.clone());
        }
    }
    write(&path, &all)
}

/// Every reference the ledgers under `habitat_dir` name, sorted, each once.
pub(super) fn all_of(habitat_dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(ledger_dir(habitat_dir))
        .map(|es| es.flatten().filter(|e| e.path().is_file()).flat_map(|e| read(&e.path())).collect())
        .unwrap_or_default();
    out.sort();
    out.dedup();
    out
}

/// Every reference the ledgers of this machine's other habitats name (each
/// a directory beside `habitat_dir`): never this habitat's to remove.
pub(super) fn others_of(habitat_dir: &Path) -> Vec<String> {
    let Some(root) = habitat_dir.parent() else { return Vec::new() };
    let mut out: Vec<String> = std::fs::read_dir(root)
        .map(|es| es.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p != habitat_dir).flat_map(|p| all_of(&p)).collect())
        .unwrap_or_default();
    out.sort();
    out.dedup();
    out
}

/// What removing one image came to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Removed {
    /// It is gone (or was already).
    Gone,
    /// It stays: a container uses it, or docker refused it (why).
    Kept(String),
}

/// What a refused `docker image rm` (`why`) came to, by what inspecting the
/// image answered: gone only when docker says there is no such image; kept
/// when it is there (a container uses it) or docker did not answer.
pub(super) fn removal_after(why: &str, inspected: &super::Docker) -> Removed {
    match inspected {
        super::Docker::Failed(e) if e.to_ascii_lowercase().contains("no such image") => Removed::Gone,
        super::Docker::Failed(e) => Removed::Kept(format!("docker did not answer for it: {}", e.lines().last().unwrap_or("").trim())),
        super::Docker::Absent => Removed::Kept("docker is not here".to_string()),
        super::Docker::Answered(_) => Removed::Kept(why.lines().last().unwrap_or("").trim().to_string()),
    }
}

/// The habitat's own ledger once `current` runs its body and face: each
/// reference it names but `current` (and those naming the same image,
/// `same`) removed by `rm`, except one another habitat's ledger names
/// (`others`), and the ledger left naming what stays. The lines to print.
pub(super) fn supersede(
    habitat_dir: &Path,
    current: &str,
    same: &mut dyn FnMut(&str) -> bool,
    others: &[String],
    rm: &mut dyn FnMut(&str) -> Removed,
) -> Vec<String> {
    let path = ledger_dir(habitat_dir).join(TOOLCHAIN);
    let mut kept: Vec<String> = Vec::new();
    let mut said: Vec<String> = Vec::new();
    for r in read(&path) {
        if r == current || same(&r) {
            kept.push(r);
            continue;
        }
        if others.contains(&r) {
            // another habitat here runs it, or may: theirs to remove; this
            // habitat's ledger lets it go
            said.push(format!("{:<8}{r}, superseded here, is kept: another habitat on this machine uses it", "image"));
            continue;
        }
        match rm(&r) {
            Removed::Gone => said.push(format!("{:<8}{r} removed: superseded by {current}", "image")),
            Removed::Kept(why) => {
                said.push(format!("{:<8}{r}, superseded by {current}, is kept for now ({why})", "image"));
                kept.push(r);
            }
        }
    }
    if let Err(why) = write(&path, &kept) {
        said.push(format!("{:<8}the habitat's image ledger: {why}", "image"));
    }
    said
}

#[cfg(test)]
mod tests {
    use super::{all_of, is_reference, others_of, record, supersede, Removed};

    fn scratch(what: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("hale_images_{what}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("local")).unwrap();
        d
    }

    /// The images a later `up` superseded go by their exact reference, the
    /// current one and its aliases stay, an image another habitat here
    /// names is never touched, and one docker keeps (a container still runs
    /// it) stays in the ledger for the next `up`.
    #[test]
    fn an_up_removes_the_images_its_own_image_superseded() {
        let root = scratch("supersede");
        let here = root.join("local");
        record(&here, &["hale-habitat:aaaaaaaaaaaa".into(), "ghcr.io/hale-lang/hale:0.37.0".into()]).unwrap();
        record(&here, &["hale-habitat:bbbbbbbbbbbb".into(), "hale-habitat:cccccccccccc".into(), "--all".into()]).unwrap();
        record(&here, &["hale-habitat:dddddddddddd".into(), "ghcr.io/hale-lang/hale:0.38.0".into()]).unwrap();
        // another habitat on this machine
        record(&root.join("other"), &["hale-habitat:bbbbbbbbbbbb".into()]).unwrap();
        let others = others_of(&here);
        assert_eq!(others, vec!["hale-habitat:bbbbbbbbbbbb".to_string()]);
        let mut removed: Vec<String> = Vec::new();
        let said = supersede(
            &here,
            "hale-habitat:dddddddddddd",
            &mut |r| r == "ghcr.io/hale-lang/hale:0.38.0",
            &others,
            &mut |r| {
                removed.push(r.to_string());
                if r == "hale-habitat:cccccccccccc" {
                    Removed::Kept("a container uses it".into())
                } else {
                    Removed::Gone
                }
            },
        );
        assert_eq!(removed, vec!["hale-habitat:aaaaaaaaaaaa", "ghcr.io/hale-lang/hale:0.37.0", "hale-habitat:cccccccccccc"]);
        assert!(said.iter().any(|l| l.contains("hale-habitat:aaaaaaaaaaaa removed: superseded by hale-habitat:dddddddddddd")), "{said:?}");
        assert!(said.iter().any(|l| l.contains("hale-habitat:bbbbbbbbbbbb, superseded here, is kept: another habitat")), "{said:?}");
        assert_eq!(
            all_of(&here),
            vec!["ghcr.io/hale-lang/hale:0.38.0", "hale-habitat:cccccccccccc", "hale-habitat:dddddddddddd"],
            "what stays is what runs and what docker kept; the flag was never recorded"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A refused removal is gone only when docker says there is no such
    /// image: one it still holds (a container uses it), or a docker that
    /// does not answer, keeps it.
    #[test]
    fn an_image_is_gone_only_when_docker_says_so() {
        use super::super::Docker;
        use super::removal_after;
        assert_eq!(removal_after("conflict", &Docker::Failed("Error: No such image: x".into())), Removed::Gone);
        assert!(matches!(removal_after("conflict: in use", &Docker::Answered("sha256:1".into())), Removed::Kept(w) if w.contains("in use")));
        assert!(matches!(removal_after("x", &Docker::Failed("permission denied".into())), Removed::Kept(w) if w.contains("did not answer")));
        assert!(matches!(removal_after("x", &Docker::Absent), Removed::Kept(_)));
    }

    #[test]
    fn a_reference_is_never_a_flag_or_a_shell_word() {
        for ok in ["hale-habitat:abc", "ghcr.io/hale-lang/voice:0123abc", "x@sha256:ab12"] {
            assert!(is_reference(ok), "{ok}");
        }
        for bad in ["", "-f", "--all", "a b", "a'b", "a;rm", "a$(x)"] {
            assert!(!is_reference(bad), "{bad}");
        }
    }
}
