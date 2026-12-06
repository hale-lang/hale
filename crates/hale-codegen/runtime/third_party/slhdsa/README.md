# slhdsa-c: SLH-DSA (FIPS 205), the SHA2 parameter sets

Vendored unmodified from slhdsa-c, the pq-code-package project's portable
C implementation of FIPS 205 (https://github.com/pq-code-package/slhdsa-c),
at commit `dbfe42e6b0268ba31d568166550ee5bffa3be67d` (2026-12-01, "Add
SECURITY.md"). Only the files the SHA2 parameter sets need are here:

- `slh_dsa.c`, `slh_dsa.h`: FIPS 205 itself (key generation, pure and
  internal signing and verification), for every parameter set;
- `slh_sha2.c`: the SHA2 instantiation, which defines the six
  `slh_dsa_sha2_*` parameter sets (the runtime accepts 128s, 128f and
  256s);
- `sha2_256.c`, `sha2_512.c`, `sha2_api.h`: slhdsa-c's own SHA-256 and
  SHA-512 (self-contained, no external hash library);
- `slh_adrs.h`, `slh_param.h`, `slh_var.h`, `slh_sys.h`, `plat_local.h`,
  `cbmc.h`: the headers those include (`cbmc.h` expands to nothing outside
  the CBMC proofs).

Left out: the SHAKE instantiation (`slh_shake.c`, `sha3_*`), the pre-hash
modes (`slh_prehash.*`), the Makefiles, the test drivers, the proofs and
the nix files. `runtime/lotus_slhdsa.c` is the glue and
`src/slhdsa_runtime.rs` assembles and links the units.

## Licence

Every file carries `SPDX-License-Identifier: Apache-2.0 OR ISC OR MIT`;
`LICENSE` is upstream's, with the three texts. The code was written by
Markku-Juhani O. Saarinen and donated to the slhdsa-c project
("Copyright (c) The slhdsa-c project authors").

Why slhdsa-c: portable C99 with no assembly, no allocation and no platform
code (only `memcpy`/`memset`/`memmove`/`memcmp` from libc), its SHA-2 its
own, the final FIPS 205 (context strings, pure SLH-DSA), and it matches
NIST's ACVP vectors (`SLH-DSA-keyGen-FIPS205`, `SLH-DSA-sigGen-FIPS205`,
`SLH-DSA-sigVer-FIPS205`) through the glue. PQClean carries only the
pre-standard SPHINCS+.
