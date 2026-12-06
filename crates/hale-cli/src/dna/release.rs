//! The release key this toolchain was built with, and how what the habitat
//! downloads from a release is checked against it before it is used.
//!
//! A release signs every asset with ML-DSA-65 under `hale release v1`
//! (crates/hale-verify): `<asset>.sig` beside the asset, `mldsa65:<hex>`.
//! The key is `release/pubkey` in the repository, built into the toolchain
//! (build.rs) — never fetched from where the asset comes from.
//!
//! - A toolchain archive is checked through its signed `.sha256`: the
//!   `.sha256.sig` verified here, over the `.sha256` file's exact bytes,
//!   and the archive then held to the digest the signed file names, on
//!   whichever machine it lands on (`hosted::install_toolchain`).
//! - The published image is checked through its signed digest:
//!   `hale-<tag>-image.digest.sig` over the bytes `sha256:<hex>`, the
//!   manifest-list digest the registry answers for the release's tag
//!   (`published_image_signed`).
//!
//! A toolchain built before the key existed carries none, and checks a
//! download against its sha256 alone, saying so.

use hale_verify::PublicKey;

include!(concat!(env!("OUT_DIR"), "/release_pubkey.rs"));

/// Set to `1`, a toolchain that carries the release key installs a
/// release that carries no signature (one published before releases were
/// signed) against its sha256 alone, saying so. A signature that is there
/// and does not verify is refused whatever this says.
pub(super) const ALLOW_UNSIGNED_ENV: &str = "HALE_ALLOW_UNSIGNED_TOOLCHAIN";

/// Where a release's assets are downloaded from: `<RELEASES>/<tag>/<asset>`.
pub(super) const RELEASES: &str = "https://github.com/hale-lang/hale/releases/download";

/// The release key built into this toolchain, or `None` (a build from
/// before `release/pubkey` existed). A key file that is not the format's
/// is a refusal, not `None`: the build meant to carry one.
pub(super) fn built_in_key() -> Result<Option<PublicKey>, String> {
    key_of(RELEASE_PUBKEY)
}

fn key_of(pem: Option<&[u8]>) -> Result<Option<PublicKey>, String> {
    match pem {
        None => Ok(None),
        Some(p) => PublicKey::from_pem(p).map(Some).map_err(|e| format!("this toolchain's built-in release key (release/pubkey): {e}")),
    }
}

/// Whether the person asked for unsigned releases to install (`ALLOW_UNSIGNED_ENV`).
pub(super) fn unsigned_allowed() -> bool {
    std::env::var(ALLOW_UNSIGNED_ENV).is_ok_and(|v| v.trim() == "1")
}

/// How a download was checked, as the output says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Checked {
    /// Its signature verified against the built-in key (its key id).
    Signed(String),
    /// The release carries no signature, and `ALLOW_UNSIGNED_ENV` let it in.
    UnsignedAllowed,
    /// This toolchain carries no release key.
    NoKey,
}

impl Checked {
    pub(super) fn said(&self) -> String {
        match self {
            Checked::Signed(id) => format!("its signature verified against the release key {id}"),
            Checked::UnsignedAllowed => format!("UNSIGNED, checked against its sha256 alone ({ALLOW_UNSIGNED_ENV}=1)"),
            Checked::NoKey => "checked against its sha256 alone: this toolchain was built without a release key".to_string(),
        }
    }
}

/// The digest `asset` is to have: its release's `.sha256` file (`sums`,
/// exact bytes) checked against `.sha256.sig` (`sig`, `None` when the
/// release has none) by `key`, and the file's one line naming `asset`.
pub(super) fn check_sums(key: Option<&PublicKey>, allow_unsigned: bool, asset: &str, sums: &[u8], sig: Option<&[u8]>) -> Result<(String, Checked), String> {
    let checked = match (key, sig) {
        (None, _) => Checked::NoKey,
        (Some(k), Some(sig)) => {
            k.verify(sums, sig).map_err(|why| format!("{asset}.sha256 is refused: {why}"))?;
            Checked::Signed(k.key_id())
        }
        (Some(_), None) if allow_unsigned => Checked::UnsignedAllowed,
        (Some(k), None) => {
            return Err(format!(
                "{asset} has no signature ({asset}.sha256.sig), and this toolchain installs only releases signed by the release key {}; a release published before releases were signed installs with {ALLOW_UNSIGNED_ENV}=1, against its sha256 alone",
                k.key_id()
            ))
        }
    };
    let text = std::str::from_utf8(sums).map_err(|_| format!("{asset}.sha256 is not text"))?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let (Some(line), None) = (lines.next(), lines.next()) else {
        return Err(format!("{asset}.sha256 is not one line"));
    };
    let mut words = line.split_whitespace();
    let (digest, name) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{asset}.sha256 names no sha256"));
    }
    if name.trim_start_matches('*') != asset || words.next().is_some() {
        return Err(format!("{asset}.sha256 names another file (`{name}`)"));
    }
    Ok((digest.to_ascii_lowercase(), checked))
}

/// Whether `digest` (`sha256:<hex>`, the published image's manifest-list
/// digest) is the one release `tag` signed: `Ok(Some(key id))` when it is,
/// `Ok(None)` when this toolchain carries no key (nothing to check), else
/// why not. `fetch` reads a release asset's bytes by URL.
pub(super) fn image_digest_signed(
    key: Option<&PublicKey>,
    tag: &str,
    digest: &str,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Option<String>, String> {
    let Some(key) = key else { return Ok(None) };
    let asset = format!("hale-{tag}-image.digest.sig");
    let sig = fetch(&format!("{RELEASES}/{tag}/{asset}")).map_err(|e| format!("{asset}: {e}"))?;
    key.verify(digest.as_bytes(), &sig).map_err(|why| format!("the image's digest {digest} is not the one {tag} signed: {why}"))?;
    Ok(Some(key.key_id()))
}

/// A URL's bytes, through `curl` (`-f`: an HTTP error is a failure).
pub(super) fn curl(url: &str) -> Result<Vec<u8>, String> {
    let o = std::process::Command::new("curl")
        .args(["-fsSL", "-m", "30", url])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if o.status.success() {
        return Ok(o.stdout);
    }
    let said = String::from_utf8_lossy(&o.stderr).trim().to_string();
    Err(if said.is_empty() { format!("curl exited {}", o.status.code().unwrap_or(-1)) } else { said })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_verify::sign::SecretKey;

    const ASSET: &str = "hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz";
    const DIGEST: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    fn sums() -> Vec<u8> {
        format!("{DIGEST}  {ASSET}\n").into_bytes()
    }

    /// The key built in is the format's, or absent (before `release/pubkey`
    /// exists); a malformed key file never builds a toolchain that skips it.
    #[test]
    fn the_built_in_key_is_none_or_the_formats() {
        match RELEASE_PUBKEY {
            None => assert_eq!(built_in_key().unwrap(), None),
            Some(_) => assert!(built_in_key().unwrap().is_some()),
        }
        let pem = SecretKey::from_seed([5; 32]).public_key().to_pem();
        assert!(key_of(Some(pem.as_bytes())).unwrap().is_some());
        assert!(key_of(Some(b"-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n")).unwrap_err().contains("release/pubkey"));
    }

    #[test]
    fn signed_sums_give_the_digest_and_anything_else_is_refused() {
        let key = SecretKey::from_seed([1; 32]);
        let pk = key.public_key();
        let sig = key.sign_release(&sums()).unwrap();
        // signed: the digest, and the key that signed it
        let (d, c) = check_sums(Some(&pk), false, ASSET, &sums(), Some(sig.as_bytes())).unwrap();
        assert_eq!((d.as_str(), c.clone()), (DIGEST, Checked::Signed(pk.key_id())));
        assert!(c.said().contains("signature verified"));
        // shasum's binary-mode `*name` is the same file
        let star = format!("{DIGEST} *{ASSET}\n");
        let s2 = key.sign_release(star.as_bytes()).unwrap();
        assert_eq!(check_sums(Some(&pk), false, ASSET, star.as_bytes(), Some(s2.as_bytes())).unwrap().0, DIGEST);
        // another digest under the old signature
        let mut forged = sums();
        forged[0] = b'0';
        assert!(check_sums(Some(&pk), false, ASSET, &forged, Some(sig.as_bytes())).unwrap_err().contains("does not verify"));
        // another key's signature
        let other = SecretKey::from_seed([2; 32]).sign_release(&sums()).unwrap();
        assert!(check_sums(Some(&pk), false, ASSET, &sums(), Some(other.as_bytes())).is_err());
        // a malformed signature: refused even when unsigned releases are allowed
        assert!(check_sums(Some(&pk), true, ASSET, &sums(), Some(b"mldsa65:00")).is_err());
        // no signature: refused, unless allowed
        let missing = check_sums(Some(&pk), false, ASSET, &sums(), None).unwrap_err();
        assert!(missing.contains("has no signature") && missing.contains(ALLOW_UNSIGNED_ENV), "{missing}");
        let (d, c) = check_sums(Some(&pk), true, ASSET, &sums(), None).unwrap();
        assert_eq!((d.as_str(), c.clone()), (DIGEST, Checked::UnsignedAllowed));
        assert!(c.said().contains("UNSIGNED"));
        // no key built in: the sha256 alone, said
        let (d, c) = check_sums(None, false, ASSET, &sums(), None).unwrap();
        assert_eq!((d.as_str(), c.clone()), (DIGEST, Checked::NoKey));
        assert!(c.said().contains("without a release key"));
        // a signed file that names another archive
        let elsewhere = format!("{DIGEST}  hale-v9.9.9-aarch64-apple-darwin.tar.gz\n");
        let s3 = key.sign_release(elsewhere.as_bytes()).unwrap();
        assert!(check_sums(Some(&pk), false, ASSET, elsewhere.as_bytes(), Some(s3.as_bytes())).unwrap_err().contains("another file"));
        assert!(check_sums(None, false, ASSET, b"nothex  x\n", None).unwrap_err().contains("names no sha256"));
    }

    #[test]
    fn an_image_digest_is_checked_against_the_tags_signature() {
        let key = SecretKey::from_seed([3; 32]);
        let pk = key.public_key();
        let digest = format!("sha256:{DIGEST}");
        let sig = key.sign_release(digest.as_bytes()).unwrap();
        let asked = std::cell::RefCell::new(Vec::new());
        let fetch = |u: &str| -> Result<Vec<u8>, String> {
            asked.borrow_mut().push(u.to_string());
            Ok(sig.clone().into_bytes())
        };
        assert_eq!(image_digest_signed(Some(&pk), "v9.9.9", &digest, &fetch).unwrap(), Some(pk.key_id()));
        assert_eq!(asked.borrow().as_slice(), [format!("{RELEASES}/v9.9.9/hale-v9.9.9-image.digest.sig")]);
        let other = format!("sha256:{}", "1".repeat(64));
        assert!(image_digest_signed(Some(&pk), "v9.9.9", &other, &fetch).unwrap_err().contains("not the one v9.9.9 signed"));
        let gone = |_: &str| -> Result<Vec<u8>, String> { Err("404".into()) };
        assert!(image_digest_signed(Some(&pk), "v9.9.9", &digest, &gone).is_err());
        assert_eq!(image_digest_signed(None, "v9.9.9", &digest, &gone).unwrap(), None);
    }
}
