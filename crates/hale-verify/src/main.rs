//! `hale-verify <pubkey-file> <file> <sig-file>` — whether `<sig-file>` is
//! the release key's ML-DSA-65 signature over `<file>`'s exact bytes, under
//! `hale release v1` (crates/hale-verify/src/lib.rs has the formats).
//!
//! Exit 0 and one line on stdout when it is; otherwise one line on stderr
//! saying why, and:
//!
//! - 1: the signature does not verify (wrong key, other bytes, other context)
//! - 2: usage
//! - 3: a file could not be read
//! - 4: the key or the signature file is not in the release format
//!
//! The release ships this binary per platform for install.sh, which checks
//! the binary itself against a sha256 it pins before running it.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && (args[0] == "--version" || args[0] == "-V") {
        println!("hale-verify {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args.len() != 3 || args.iter().any(|a| a.starts_with('-') && a != "-") {
        eprintln!("usage: hale-verify <pubkey-file> <file> <sig-file>");
        eprintln!("  checks <sig-file> (`mldsa65:<hex>`) is the ML-DSA-65 release signature over <file> by <pubkey-file> (SPKI PEM)");
        return ExitCode::from(2);
    }
    let read = |p: &str| std::fs::read(p).map_err(|e| format!("hale-verify: cannot read {p}: {e}"));
    let (key, bytes, sig) = match (read(&args[0]), read(&args[1]), read(&args[2])) {
        (Ok(k), Ok(b), Ok(s)) => (k, b, s),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            eprintln!("{e}");
            return ExitCode::from(3);
        }
    };
    let key = match hale_verify::PublicKey::from_pem(&key) {
        Ok(k) => k,
        Err(why) => {
            eprintln!("hale-verify: {}: {why}", args[0]);
            return ExitCode::from(4);
        }
    };
    if let Err(why) = hale_verify::parse_signature(&sig) {
        eprintln!("hale-verify: {}: {why}", args[2]);
        return ExitCode::from(4);
    }
    match key.verify(&bytes, &sig) {
        Ok(()) => {
            println!(
                "verified {}: signed by the release key {}",
                args[1],
                key.key_id()
            );
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("hale-verify: {}: {why}", args[1]);
            ExitCode::from(1)
        }
    }
}
