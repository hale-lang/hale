//! `hale-release-sign` — the release key's two operations, for CI and the
//! operator alone (built only with `--features sign`; never shipped):
//!
//! - `hale-release-sign keygen <prefix>`: a fresh ML-DSA-65 key pair,
//!   `<prefix>.pem` (PKCS#8, RFC 9881 seed form, mode 0600, never
//!   overwritten) and `<prefix>.pub.pem` (SPKI) — the files
//!   `hale fleet keygen` writes. Prints the key id.
//! - `hale-release-sign sign <key.pem | -> <file>...`: `<file>.sig` beside
//!   each file, the hedged ML-DSA-65 signature over its exact bytes under
//!   `hale release v1`. `-` reads the key from stdin, as CI hands it the
//!   repository secret without writing it to disk.
//! - `hale-release-sign pubkey <key.pem | ->`: the key's SPKI PEM on stdout.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use hale_verify::sign::SecretKey;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("keygen") if args.len() == 2 => keygen(&args[1]),
        Some("sign") if args.len() >= 3 => sign(&args[1], &args[2..]),
        Some("pubkey") if args.len() == 2 => {
            read_key(&args[1]).map(|k| print!("{}", k.public_key().to_pem()))
        }
        _ => {
            eprintln!("usage: hale-release-sign keygen <prefix>");
            eprintln!("       hale-release-sign sign <key.pem | -> <file>...");
            eprintln!("       hale-release-sign pubkey <key.pem | ->");
            return ExitCode::from(2);
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hale-release-sign: {e}");
            ExitCode::FAILURE
        }
    }
}

fn read_key(path: &str) -> Result<SecretKey, String> {
    let mut text = Vec::new();
    if path == "-" {
        std::io::stdin()
            .read_to_end(&mut text)
            .map_err(|e| format!("reading the key from stdin: {e}"))?;
    } else {
        text = std::fs::read(path).map_err(|e| format!("reading the key {path}: {e}"))?;
    }
    let key = SecretKey::from_pem(&text).map_err(|e| {
        format!(
            "the key {}: {e}",
            if path == "-" { "on stdin" } else { path }
        )
    });
    for b in text.iter_mut() {
        // SAFETY: a valid, aligned &mut u8.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    key
}

fn keygen(prefix: &str) -> Result<(), String> {
    let key = SecretKey::generate()?;
    let private = format!("{prefix}.pem");
    let public = format!("{prefix}.pub.pem");
    write_private(Path::new(&private), key.to_pem().as_bytes())?;
    let pk = key.public_key();
    std::fs::write(&public, pk.to_pem()).map_err(|e| format!("write {public}: {e}"))?;
    println!("{} {private} {public}", pk.key_id());
    Ok(())
}

fn sign(key: &str, files: &[String]) -> Result<(), String> {
    let key = read_key(key)?;
    let id = key.public_key().key_id();
    for f in files {
        let bytes = std::fs::read(f).map_err(|e| format!("read {f}: {e}"))?;
        let line = key.sign_release(&bytes)?;
        let sig = format!("{f}.sig");
        std::fs::write(&sig, line).map_err(|e| format!("write {sig}: {e}"))?;
        println!("signed {f} -> {sig} (key {id})");
    }
    Ok(())
}

#[cfg(unix)]
fn write_private(path: &Path, pem: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    f.write_all(pem)
        .map_err(|e| format!("write {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn write_private(path: &Path, pem: &[u8]) -> Result<(), String> {
    std::fs::write(path, pem).map_err(|e| format!("write {}: {e}", path.display()))
}
