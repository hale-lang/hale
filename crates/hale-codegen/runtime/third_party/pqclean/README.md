# PQClean: ML-KEM and ML-DSA (`clean`)

Vendored unmodified from PQClean (https://github.com/PQClean/PQClean) at
commit `0586a824fc0d49df0b6b6e9179d8d15d06d0974f` (2026-08-04): the
`clean` implementations of `crypto_kem/ml-kem-{512,768,1024}` and
`crypto_sign/ml-dsa-{44,65,87}` (FIPS 203 / FIPS 204, final), and from
`common/` the Keccak (`fips202.c`, `fips202.h`), `compat.h` and
`randombytes.h` (the declaration only; `runtime/lotus_pqc.c` defines
`PQCLEAN_randombytes` as a read of the bytes its caller fed it). The
Makefiles are left out.

`hale-cli` compiles `ml-dsa-65/` and `common/fips202.c` from here too,
for fleet signatures (`crates/hale-cli/build.rs`, glue
`crates/hale-cli/src/fleet_mldsa65.c`), with every external symbol
renamed into `hale_fleet_pqclean_*`, so the CLI's signature is the one
`std::crypto::mldsa::verify` checks.

## Licences

- `ml-kem-*/`, `ml-dsa-*/`: each directory's `LICENSE` is Public Domain
  (CC0, https://creativecommons.org/share-your-work/public-domain/cc0/).
- `common/fips202.c`, `common/fips202.h`: public domain, by the authors
  named at the top of `fips202.c` (Ronny Van Keer; the TweetFips202
  authors Gilles Van Assche, Daniel J. Bernstein and Peter Schwabe).
- `common/compat.h`, `common/randombytes.h`: PQClean's, CC0 as the
  repository's `clean` code.

Why PQClean's `clean`: portable C99, no assembly and no platform code,
each parameter set's symbols namespaced (`PQCLEAN_MLKEM768_CLEAN_*`) so
the six sets link side by side, and its ML-DSA is the FIPS 204 final
(context strings, the K/L domain separation in key generation). It
matches NIST's ACVP vectors (`ML-KEM-keyGen-FIPS203`,
`ML-KEM-encapDecap-FIPS203`, `ML-DSA-keyGen-FIPS204`,
`ML-DSA-sigGen-FIPS204`) through the glue.
