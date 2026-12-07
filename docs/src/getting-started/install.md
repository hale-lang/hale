# Install

You can install `hale` using a **prebuilt release archive** (fastest) or by **building from source**. Because `hale` compiles programs to native machine code and links the C runtime (`lotus`), every host also requires a standard C toolchain (`clang`, `openssl`, `zlib`) to build and run `.hl` programs.

---

## 1. Install Prebuilt Binary (Recommended)

Run the install script to download the latest release for your platform into `~/.hale/bin`:

```sh
curl -fsSL https://hale-lang.org/install.sh | sh
```

- Set `HALE_INSTALL=/custom/dir` to change the installation directory.
- Set `HALE_VERSION=v0.41.0` to pin a specific version, or `HALE_VERSION=nightly` for the newest [nightly build](#nightly-builds).

### Verified Downloads

Releases are signed, from the first one made after the release key was committed (`release/pubkey`). Each asset (the archives, their `.sha256` files, the verifier, the image's digest) has a `.sig` beside it: an ML-DSA-65 signature (FIPS 204, post-quantum) by the release key, whose public half is that file, served at `https://hale-lang.org/release/pubkey`, and shipped with each release as `hale-release-pubkey.pem`.

The install script carries that key itself. It downloads `hale-verify` (a tiny static verifier every release ships for each platform), checks the verifier against a sha256 the script pins, and installs the archive only when its signature verifies against the script's key. A release published before releases were signed has no signature; the script refuses it unless you set `HALE_ALLOW_UNSIGNED_TOOLCHAIN=1`, in which case it installs against the sha256 alone and says so. A signature that does not verify is refused regardless. (Until the key exists, the script checks the sha256 alone and says so.)

To check an archive by hand, with a `hale-verify` you trust (from a release you verified, or built from source with `cargo build --release -p hale-verify`):

```sh
hale-verify hale-release-pubkey.pem hale-<version>-<triple>.tar.gz hale-<version>-<triple>.tar.gz.sig
# verified hale-<version>-<triple>.tar.gz: signed by the release key <key id>
```

It exits 0 when the signature holds and non-zero, saying why, when it does not. The habitat checks the toolchains it installs on hosts, and the published image it pulls, against the key built into your `hale` the same way.

### Nightly Builds

Releases are milestones. Between them, a **nightly build** of `main` is published every day that `main` has changed: the same archives as a release, as a GitHub pre-release tagged `nightly-YYYY-MM-DD`, and the same image as `ghcr.io/hale-lang/hale:nightly-YYYYMMDD` (`:nightly` is always the newest). A nightly reports its own version, such as `hale 0.37.1-nightly.20261121+8fd8d68`: the next release's version, the day, and the commit it was built from.

```sh
curl -fsSL https://hale-lang.org/install.sh | HALE_VERSION=nightly sh              # the newest nightly
curl -fsSL https://hale-lang.org/install.sh | HALE_VERSION=nightly-2026-11-21 sh   # that day's
```

Nightlies are signed like releases. The newest 14 nightlies are kept. A nightly has had the full test suite (nothing reaches `main` without it) but none of a release's settling, and its changes are listed in its release notes rather than in `CHANGELOG.md` until the next release folds them in. Without `HALE_VERSION`, the script installs the latest release, never a nightly.

### Manual Archive Installation

Download the tarball for your platform from the [GitHub Releases page](https://github.com/hale-lang/hale/releases):

| Platform | Release Asset |
|---|---|
| Linux x86_64 (glibc) | `hale-<version>-x86_64-unknown-linux-gnu.tar.gz` |
| Linux ARM64 (glibc) | `hale-<version>-aarch64-unknown-linux-gnu.tar.gz` |
| macOS Apple Silicon | `hale-<version>-aarch64-apple-darwin.tar.gz` |

Check its signature (above), then extract the archive and add the directory to your `PATH`:

```sh
mkdir -p ~/.hale/bin
tar -xzf hale-<version>-<triple>.tar.gz -C ~/.hale/bin
export PATH="$HOME/.hale/bin:$PATH"
hale --help
```

> [!IMPORTANT]
> Keep all extracted files (`hale`, `libhale_ts_shim.a`, and any bundled macOS dylibs) in the **same directory**. The compiler looks for `libhale_ts_shim.a` alongside its own executable when linking `std::ts` programs.

The prebuilt `hale` binary statically links LLVM 18; you do not need LLVM installed to run the prebuilt compiler. The Linux archives also link OpenSSL 3.5 statically for the compiler's own TLS (`hale api import` of an `https://` URL), so it does not depend on the OpenSSL your machine has; they ask for glibc 2.39 or later (Ubuntu 24.04, Debian 13). The macOS archive carries Homebrew's `openssl@3` (3.5 or later) beside the binary. (Intel macOS does not have a prebuilt archive—use [Build from Source](#3-build-from-source) below.)

---

## 2. Host Dependencies for Compiling `.hl` Programs

When you run `hale build` or `hale run`, the compiler emits native object code, compiles the C runtime, and links against OpenSSL and zlib. Install these packages on your machine:

| OS | Required Host Packages | Install Command |
|---|---|---|
| **Ubuntu / Debian** | `clang`, `libssl-dev`, `zlib1g-dev` (`lld` optional for faster linking / LTO / WASM) | `sudo apt install clang lld libssl-dev zlib1g-dev` |
| **Fedora / RHEL** | `clang`, `lld`, `openssl-devel`, `zlib-devel` | `sudo dnf install clang lld openssl-devel zlib-devel` |
| **macOS (Homebrew)** | Xcode Command Line Tools (`clang`) + `openssl@3` | `brew install openssl@3` |

A program links OpenSSL (the system's `libssl` on Linux; Homebrew's `openssl@3`, statically, on macOS), and the OpenSSL it runs with decides whether `std::io::tls` offers hybrid post-quantum key exchange (`X25519MLKEM768`): OpenSSL 3.5 or later has it (Ubuntu 26.04, Debian 13, Homebrew's `openssl@3`, the toolchain image `ghcr.io/hale-lang/hale`); Ubuntu 24.04 and Debian 12 ship 3.0, and `hale build` there warns that the default falls back to X25519 and P-256 ([TLS Options and Post-Quantum Key Exchange](../everyday/sockets.md#tls-options-and-post-quantum-key-exchange)).

> **Debian/Ubuntu note:** Ensure the binary named `clang` is on your `PATH` (installing `clang-18` alone only provides `/usr/bin/clang-18`; install the `clang` wrapper package as well).

> **macOS note:** clang links against the newest macOS SDK installed, with the linker of the developer tools `xcode-select -p` names. An older Xcode selected beside newer Command Line Tools cannot read their SDK: every link fails with `tapi error: malformed file … unknown architecture`, a plain C program's too. When `SDKROOT` is unset, `hale` notices this once per toolchain and links against an SDK that linker reads (the selected Xcode's own, say), so builds work without you doing anything; an `SDKROOT` you set is used as given. If no installed SDK links, `hale` says so, names the SDKs it tried, and names the fix: `sudo xcode-select -s /Library/Developer/CommandLineTools`, or update Xcode, or set `SDKROOT`.

---

## 3. Build from Source

Building the `hale` compiler from source requires:

- **Rust 1.95+**
- **LLVM 18 development libraries** (`llvm-config-18` on `PATH` or `LLVM_SYS_180_PREFIX` set, with its `llc` beside it, which the build reads for the CPU names `--target-cpu` accepts; LLVM 17, 19, and 20 are not compatible)
- **clang**, **lld**, **OpenSSL** headers, **zlib** headers, and **git**

### Install Build Dependencies

**Debian / Ubuntu (24.04+):**

```sh
sudo apt install llvm-18-dev libpolly-18-dev libzstd-dev \
                 clang clang-18 libclang-18-dev lld-18 zlib1g-dev \
                 libssl-dev pkg-config git
```

**Fedora:**

```sh
sudo dnf install llvm18-devel clang18 lld openssl-devel zlib-devel git
```

**macOS (Homebrew):**

```sh
brew install llvm@18 openssl@3 git
export LLVM_SYS_180_PREFIX="$(brew --prefix llvm@18)"
```

### Compile the Workspace

```sh
git clone https://github.com/hale-lang/hale
cd hale
cargo build --release
```

The compiled binary is placed at `target/release/hale` (with `libhale_ts_shim.a` alongside it). Always build the whole workspace (`cargo build --release`) rather than `cargo build -p hale-cli` so that `libhale_ts_shim.a` is built.

### Containerized Release Build

To build a self-contained Linux `x86_64` tarball inside a pinned Ubuntu 26.04 + LLVM 18 container, with OpenSSL 3.5 linked statically as the published archives have it (this one asks for glibc 2.43, the container's; the published archives are built on Ubuntu 24.04):

```sh
docker compose -f release/docker-compose.yml run --rm build
# Output: dist/hale-x86_64-unknown-linux-gnu.tar.gz
```

---

## 4. Platform & Target Matrix

Run `hale targets` (or `hale --list-targets`) to inspect all targets supported by your compiler binary.

| Target / Platform | Host Support | Target Codegen Support | Notes |
|---|---|---|---|
| **Linux x86_64 (`x86_64-unknown-linux-gnu`)** | Prebuilt & source | Native & cross-compiled | Full feature support (`epoll` for `async_io`, `SOCK_SEQPACKET` for `unix` bus bindings). |
| **Linux ARM64 (`aarch64-unknown-linux-gnu`)** | Prebuilt & source | Native & cross-compiled | Full feature support (AWS Graviton, Ampere, ARM servers). |
| **Linux musl (`x86_64` / `aarch64-unknown-linux-musl`)** | — | Cross-compiled static binary | Produces a zero-dependency static ELF binary. Note: `where async_io` pools are rejected on musl at check time because musl lacks `ucontext`. |
| **macOS Apple Silicon (`aarch64-apple-darwin`)** | Prebuilt & source | Native on macOS | Uses `kqueue` for `async_io` and length-framed stream sockets for `unix(...)` bindings. Emitted binaries statically link OpenSSL. |
| **macOS Intel (`x86_64-apple-darwin`)** | Build from source | Native on macOS | Build compiler from source with Homebrew `llvm@18`. |
| **WebAssembly (`wasm32`)** | — | `hale build --target wasm32` | Emits `.wasm` + `.mjs` loader from any host (requires `wasm-ld` / `lld`). |
| **Windows (`*-pc-windows-msvc`)** | Use WSL2 (Ubuntu) | Not yet supported ([GH #445](https://github.com/hale-lang/hale/issues/445)) | Refused at check/build time with an explicit target error. |

---

## 5. Cross-Compiling to Linux (from macOS or Linux)

To compile Linux binaries (`gnu` or static `musl`) from macOS or another architecture, Hale uses **Zig** as a cross-C compiler/linker plus a **target sysroot** containing static OpenSSL, zlib, and `libhale_ts_shim.a`:

1. **Install Zig:** `brew install zig` (or download from [ziglang.org](https://ziglang.org/)). Set `HALE_ZIG` if `zig` is not on `PATH`.
2. **Build the target sysroot once:** Run `scripts/target-sysroot.sh <triple>` (requires `zig`, `curl`, `perl`, and `make`). This populates `~/.cache/hale/sysroot/<triple>/` (override with `HALE_TARGET_SYSROOT`; set `HALE_TARGET_GLIBC` to customize the glibc version floor, default `2.31`).

```sh
# Build sysroot once per target triple:
scripts/target-sysroot.sh x86_64-unknown-linux-gnu
scripts/target-sysroot.sh x86_64-unknown-linux-musl

# Cross-compile for glibc >= 2.31:
hale build --target x86_64-unknown-linux-gnu app.hl

# Cross-compile a fully static binary for Alpine / scratch containers
# (a cross build at the default CPU is generic; for a container you
# build natively, say `--target-cpu portable`):
hale build --target x86_64-unknown-linux-musl app.hl
```

---

## 6. Verifying Your Installation

```sh
hale --help
```

If you built from a source checkout and want to run the compiler's test suite:

```sh
# On macOS, add Homebrew's lib path so test binaries find libzstd:
export LIBRARY_PATH="$(brew --prefix)/lib"

cargo nextest run --release --workspace
```

Next: [Hello World & the Toolchain](./first-run.md).
