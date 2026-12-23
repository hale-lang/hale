//! The Rust/Lean differential over generated programs (RFC #2332 P6 step 5,
//! F.69 LN5): random locus graphs with random claims, each judged by the
//! compiler, every certified claim proved by the kernel from the compiler's
//! certificate, the model's relations re-derived by the kernel from the
//! program's lower rows (`--lean-derive`), and the generator's own reading
//! of its graph — an oracle that knows nothing of the compiler — holding
//! the compiler to the same verdict on every claim.
//!
//! The shape is `ownership_matrix`'s: axes and a renderer, not cases. A
//! cell is a seed; the default run takes a sample of them (the `lean` job
//! of every pull request), `HALE_MATRIX=full` takes them all (the nightly
//! `lean-corpus` workflow). Without `lake` the Lean half is skipped and
//! said so; the compiler/oracle half still holds.
//!
//! What a disagreement means: the oracle and the compiler differ on a
//! verdict — a bug in the judgment or the derivation (or the generator,
//! which the failing program, printed whole, settles); the kernel refuses a
//! certificate — a soundness bug; the kernel refuses `derivation_checked`
//! — the stated relations are not what the lower rows derive to.
//!
//! Its own binary (`Cargo.toml`): CI's `lean` job names it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

fn hale() -> Command {
    Command::new(env!("CARGO_BIN_EXE_hale"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hale_lean_differential_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn lake() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let c = dir.join("lake");
            if c.is_file() {
                return Some(c);
            }
        }
    }
    let home = std::env::var_os("HOME")?;
    let c = Path::new(&home).join(".elan/bin/lake");
    c.is_file().then_some(c)
}

fn run(args: &[&str], cwd: &Path) -> (i32, String, String) {
    let out = hale().args(args).current_dir(cwd).output().expect("hale runs");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

/// A small deterministic generator (xorshift64*), so a cell is its seed.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, num: u32, den: u32) -> bool {
        (self.next() % u64::from(den)) < u64::from(num)
    }
}

/// What a method's body does: call a child's method, publish a topic the
/// locus declares, or count.
#[derive(Clone, Copy, Debug)]
enum Act {
    Call(usize),
    Publish(usize),
    Count,
}

/// One generated program: `n` loci `L0..`, each holding the loci it owns
/// (a forest over the index order), publishing and subscribing topics
/// `T0..` (never both of one topic), with a method `m` and a handler per
/// subscription; a main locus holding the roots.
struct Program {
    loci: usize,
    topics: usize,
    /// locus → the loci it holds as params
    holds: Vec<Vec<usize>>,
    /// locus → the topics it declares publishing
    publishes: Vec<BTreeSet<usize>>,
    /// Topics received on the wire without a named endpoint.
    literal: BTreeSet<usize>,
    /// locus → the topics it subscribes
    subscribes: Vec<BTreeSet<usize>>,
    /// (locus, function name) → acts; `m` and `on_<t>`
    bodies: BTreeMap<(usize, String), Vec<Act>>,
    claims: Vec<Claim>,
}

#[derive(Clone, Debug)]
enum Claim {
    ForbidReaches { src: usize, dst: usize },
    RequireSubscribes { group: usize, topic: usize },
    RequirePublishes { group: usize, topic: usize },
    CountPublishers { topic: usize, n: usize },
    CountSubscribers { topic: usize, n: usize },
}

impl Claim {
    fn name(&self, i: usize) -> String {
        format!("c{}", i)
    }
    fn render(&self, i: usize) -> String {
        let body = match self {
            Claim::ForbidReaches { src, dst } => format!("forbid reaches(g{}, g{});", src, dst),
            Claim::RequireSubscribes { group, topic } => format!("require subscribes(some g{}, topic T{});", group, topic),
            Claim::RequirePublishes { group, topic } => format!("require publishes(some g{}, topic T{});", group, topic),
            Claim::CountPublishers { topic, n } => format!("count publishers(topic T{}) == {};", topic, n),
            Claim::CountSubscribers { topic, n } => format!("count subscribers(topic T{}) == {};", topic, n),
        };
        format!("        {}: {}", self.name(i), body)
    }
}

fn generate(seed: u64) -> Program {
    let mut r = Rng::new(seed);
    let loci = 2 + r.below(4);
    let topics = 1 + r.below(3);
    // The forest: each locus but the first may be held by one earlier locus.
    let mut holds: Vec<Vec<usize>> = vec![Vec::new(); loci];
    for l in 1..loci {
        if r.chance(2, 3) {
            let owner = r.below(l);
            holds[owner].push(l);
        }
    }
    let mut publishes: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); loci];
    let mut subscribes: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); loci];
    for t in 0..topics {
        // Every topic has a publisher and a subscriber, so a count is never
        // over nothing and a route always exists; no locus publishes a
        // topic it subscribes, which the check refuses as a re-entrant
        // synchronous cycle (a handler publishing onto itself).
        let s = r.below(loci);
        let p = (s + 1 + r.below(loci - 1)) % loci;
        subscribes[s].insert(t);
        publishes[p].insert(t);
        for l in 0..loci {
            if l != s && l != p && r.chance(1, 4) {
                subscribes[l].insert(t);
            }
        }
        for l in 0..loci {
            if !subscribes[l].contains(&t) && r.chance(1, 4) {
                publishes[l].insert(t);
            }
        }
        for l in 0..loci {
            assert!(
                !(publishes[l].contains(&t) && subscribes[l].contains(&t)),
                "seed {seed}: L{l} both publishes and subscribes T{t}, a re-entrant cycle the check refuses"
            );
        }
    }
    let mut bodies: BTreeMap<(usize, String), Vec<Act>> = BTreeMap::new();
    let mut body = |r: &mut Rng, l: usize| -> Vec<Act> {
        let mut acts = Vec::new();
        for &c in &holds[l] {
            if r.chance(2, 3) {
                acts.push(Act::Call(c));
            }
        }
        for &t in &publishes[l] {
            if r.chance(2, 3) {
                acts.push(Act::Publish(t));
            }
        }
        if acts.is_empty() || r.chance(1, 2) {
            acts.push(Act::Count);
        }
        acts
    };
    for l in 0..loci {
        let acts = body(&mut r, l);
        bodies.insert((l, "m".to_string()), acts);
        for &t in &subscribes[l].clone() {
            let acts = body(&mut r, l);
            bodies.insert((l, format!("on_t{}", t)), acts);
        }
    }
    let mut claims: Vec<Claim> = Vec::new();
    let n_claims = 2 + r.below(4);
    for _ in 0..n_claims {
        let c = match r.below(5) {
            0 => Claim::ForbidReaches { src: r.below(loci), dst: r.below(loci) },
            1 => Claim::RequireSubscribes { group: r.below(loci), topic: r.below(topics) },
            2 => Claim::RequirePublishes { group: r.below(loci), topic: r.below(topics) },
            3 => {
                let topic = r.below(topics);
                let truth = (0..loci).filter(|l| publishes[*l].contains(&topic)).count();
                Claim::CountPublishers { topic, n: if r.chance(1, 2) { truth } else { truth + 1 } }
            }
            _ => {
                let topic = r.below(topics);
                let truth = (0..loci).filter(|l| subscribes[*l].contains(&topic)).count();
                Claim::CountSubscribers { topic, n: if r.chance(1, 2) { truth } else { truth + 1 } }
            }
        };
        claims.push(c);
    }
    if claims.is_empty() {
        claims.push(Claim::CountPublishers { topic: 0, n: (0..loci).filter(|l| publishes[*l].contains(&0)).count() });
    }
    Program { loci, topics, holds, publishes, subscribes, bodies, claims, literal: BTreeSet::new() }
}

impl Program {
    fn render(&self) -> String {
        let mut s = String::new();
        s.push_str("// Generated by crates/hale-cli/tests/lean_differential.rs.\n");
        for t in 0..self.topics {
            s.push_str(&format!("type P{} {{ v: Int = 0; }}\n", t));
        }
        for t in 0..self.topics {
            let suffix = if self.literal.contains(&t) { ".item" } else { "" };
            s.push_str(&format!("topic T{t} {{ payload: P{t}; subject: \"d.t{t}{suffix}\"; }}\n"));
        }
        s.push('\n');
        // Loci in reverse index order, so a holder follows what it holds.
        for l in (0..self.loci).rev() {
            s.push_str(&format!("locus L{} {{\n    params {{ n: Int = 0;", l));
            for &c in &self.holds[l] {
                s.push_str(&format!(" c{c}: L{c} = L{c} {{ }};"));
            }
            s.push_str(" }\n");
            if !self.publishes[l].is_empty() || !self.subscribes[l].is_empty() {
                s.push_str("    bus {");
                for &t in &self.publishes[l] {
                    s.push_str(&format!(" publish T{};", t));
                }
                for &t in &self.subscribes[l] {
                    if self.literal.contains(&t) {
                        let suffix = if l % 2 == 0 { "**" } else { "item" };
                        s.push_str(&format!(" subscribe \"d.t{t}.{suffix}\" as on_t{t} of type P{t};"));
                    } else {
                        s.push_str(&format!(" subscribe T{t} as on_t{t};"));
                    }
                }
                s.push_str(" }\n");
            }
            let render_body = |acts: &[Act]| -> String {
                let mut b = String::new();
                for a in acts {
                    match a {
                        Act::Call(c) => b.push_str(&format!("        self.c{}.m();\n", c)),
                        Act::Publish(t) => b.push_str(&format!("        T{t} <- P{t} {{ }};\n")),
                        Act::Count => b.push_str("        self.n = self.n + 1;\n"),
                    }
                }
                b
            };
            s.push_str(&format!("    fn m() {{\n{}    }}\n", render_body(&self.bodies[&(l, "m".to_string())])));
            for &t in &self.subscribes[l] {
                s.push_str(&format!("    fn on_t{t}(p: P{t}) {{\n{}    }}\n", render_body(&self.bodies[&(l, format!("on_t{}", t))])));
            }
            s.push_str("}\n\n");
        }
        for l in 0..self.loci {
            s.push_str(&format!("group g{l} = {{ L{l} }};\n"));
        }
        s.push_str("\nmain locus Main {\n    params {");
        let roots: Vec<usize> = (0..self.loci).filter(|l| !self.holds.iter().any(|h| h.contains(l))).collect();
        for &l in &roots {
            s.push_str(&format!(" r{l}: L{l} = L{l} {{ }};"));
        }
        s.push_str(" }\n    claims {\n");
        for (i, c) in self.claims.iter().enumerate() {
            s.push_str(&c.render(i));
            s.push('\n');
        }
        s.push_str("    }\n    run() {\n");
        for &l in &roots {
            s.push_str(&format!("        self.r{}.m();\n", l));
        }
        s.push_str("    }\n}\n\nfn main() { Main { }; }\n");
        s
    }

    /// The oracle: the graph the generator knows it wrote, read as the
    /// claims read the model — a function is `(locus, name)`; a call edge
    /// is a method calling a child's `m`; a bus hop is a publish reaching
    /// every handler of a subscribing locus; `reaches` is zero or more steps.
    fn oracle(&self, c: &Claim) -> bool {
        match c {
            Claim::ForbidReaches { src, dst } => {
                let fns: Vec<(usize, String)> = self.bodies.keys().cloned().collect();
                let succ = |f: &(usize, String)| -> Vec<(usize, String)> {
                    let mut out = Vec::new();
                    for a in &self.bodies[f] {
                        match a {
                            Act::Call(c) => out.push((*c, "m".to_string())),
                            Act::Publish(t) => {
                                for l in 0..self.loci {
                                    if self.subscribes[l].contains(t) {
                                        out.push((l, format!("on_t{}", t)));
                                    }
                                }
                            }
                            Act::Count => {}
                        }
                    }
                    out
                };
                let mut seen: BTreeSet<(usize, String)> = BTreeSet::new();
                let mut frontier: Vec<(usize, String)> = fns.into_iter().filter(|f| f.0 == *src).collect();
                while let Some(f) = frontier.pop() {
                    if !seen.insert(f.clone()) {
                        continue;
                    }
                    frontier.extend(succ(&f));
                }
                !seen.iter().any(|f| f.0 == *dst)
            }
            Claim::RequireSubscribes { group, topic } => !self.literal.contains(topic) && self.subscribes[*group].contains(topic),
            Claim::RequirePublishes { group, topic } => self.publishes[*group].contains(topic),
            Claim::CountPublishers { topic, n } => (0..self.loci).filter(|l| self.publishes[*l].contains(topic)).count() == *n,
            Claim::CountSubscribers { topic, n } => (0..self.loci).filter(|l| !self.literal.contains(topic) && self.subscribes[*l].contains(topic)).count() == *n,
        }
    }
}

fn full() -> bool {
    matches!(std::env::var("HALE_MATRIX").as_deref(), Ok("full"))
}

/// Every cell: the compiler's verdict per claim is the oracle's; the
/// package states the derivation; and, with `lake`, the kernel proves every
/// certified claim and the derivation.
#[test]
fn generated_programs_agree_with_the_compiler_and_the_kernel() {
    let cells: u64 = if full() { 96 } else { 10 };
    let lake = lake();
    if lake.is_none() {
        eprintln!("`lake` is not installed: the kernel half is skipped; the compiler is still held to the oracle");
    }
    let dir = scratch("cells");
    let mut checked_in_lean = 0usize;
    let mut verdicts: BTreeMap<&'static str, usize> = BTreeMap::new();
    // Keep the named-endpoint matrix and add two independent graphs.
    // A wire receiver still participates in the graph oracle, but is
    // absent from the declaration count. Require a real crossing even
    // when the random body did not use its publish permission.
    for seed in (0..cells).chain([96, 97]) {
        let mut program = generate(seed);
        if seed >= 96 {
            let topic = 0;
            program.literal.insert(topic);
            let src = program.publishes.iter().position(|ts| ts.contains(&topic)).unwrap();
            program.bodies.get_mut(&(src, "m".to_string())).unwrap().push(Act::Publish(topic));
            for (dst, ts) in program.subscribes.iter().enumerate() {
                if ts.contains(&topic) {
                    program.claims.push(Claim::ForbidReaches { src, dst });
                    program.claims.push(Claim::RequireSubscribes { group: dst, topic });
                }
            }
            program.claims.push(Claim::CountSubscribers { topic, n: 0 });
        }
        let text = program.render();
        let src = dir.join(format!("cell_{}.hl", seed));
        std::fs::write(&src, &text).unwrap();
        let pkg = dir.join(format!("cell_{}.lean", seed));
        let (code, out, err) = run(
            &["verify", src.file_name().unwrap().to_str().unwrap(), "--lean", pkg.to_str().unwrap(), "--lean-derive", "--lean-derive-budget", "none"],
            &dir,
        );
        assert!(
            out.contains("wrote the Lean package"),
            "cell {seed}: the compiler did not emit a package (exit {code}); a generated program must typecheck and have no hole:\n{out}\n{err}\n--- program ---\n{text}"
        );
        assert!(!err.contains("cannot be certified"), "cell {seed}: a generated program must leave no hole:\n{err}\n--- program ---\n{text}");
        assert!(!err.contains("re-entrant synchronous bus cycle"), "cell {seed}: a generated program must not publish onto its own subscription:\n{err}\n--- program ---\n{text}");
        let m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(pkg.join("MANIFEST.json")).unwrap()).unwrap();
        assert_eq!(m["derivation"]["theorem"], "derivation_checked", "cell {seed}: {}", m["derivation"]);
        assert_eq!(
            m["derivation"]["mismatches"].as_array().unwrap().len(),
            0,
            "cell {seed}: the compiler's relations differ from their derivation: {}\n--- program ---\n{text}",
            m["derivation"]["mismatches"]
        );
        let theorems: BTreeSet<String> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        let not_emitted: BTreeMap<String, String> = m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t["name"].as_str().unwrap().to_string(), t["verdict"].as_str().unwrap().to_string()))
            .collect();
        for (i, c) in program.claims.iter().enumerate() {
            let name = c.name(i);
            let compiler = if theorems.contains(&name) {
                "holds"
            } else {
                match not_emitted.get(&name).map(String::as_str) {
                    Some("violated") => "violated",
                    other => panic!("cell {seed}: claim {name} ({c:?}) is neither a theorem nor violated: {other:?}\n{}\n--- program ---\n{text}", m["not_emitted"]),
                }
            };
            let oracle = if program.oracle(c) { "holds" } else { "violated" };
            assert_eq!(
                compiler, oracle,
                "cell {seed}: claim {name} ({c:?}): the compiler says {compiler}, the oracle says {oracle}\n--- program ---\n{text}"
            );
            *verdicts.entry(compiler).or_default() += 1;
        }
        if lake.is_some() {
            // `verify` exits 1 for the violated claims whatever the kernel
            // says; the kernel's verdict is the `ok:` line, and a refusal
            // is named as a soundness bug or a build failure.
            let (_, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
            assert!(
                out.contains("Lean checked") && !err.contains("soundness bug") && !err.contains("did not build"),
                "cell {seed}: the kernel refused the package:\n{out}\n{err}\n--- program ---\n{text}"
            );
            assert!(out.contains("and the derivation of its relations"), "cell {seed}: {out}");
            checked_in_lean += 1;
        }
    }
    eprintln!(
        "lean_differential: {} cell(s), verdicts {:?}, {} package(s) checked by the kernel",
        cells + 2, verdicts, checked_in_lean
    );
    assert!(verdicts.get("holds").copied().unwrap_or(0) > 0 && verdicts.get("violated").copied().unwrap_or(0) > 0, "the sample must exercise both verdicts: {verdicts:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The oracle itself is held to a hand-checked cell, so a generator that
/// drifted would be caught by its own test rather than by the compiler.
#[test]
fn the_oracle_reads_a_known_graph() {
    let p = Program {
        loci: 3,
        topics: 1,
        holds: vec![vec![1], vec![], vec![]],
        publishes: vec![BTreeSet::new(), BTreeSet::from([0]), BTreeSet::new()],
        literal: BTreeSet::new(),
        subscribes: vec![BTreeSet::new(), BTreeSet::new(), BTreeSet::from([0])],
        bodies: BTreeMap::from([
            ((0, "m".to_string()), vec![Act::Call(1)]),
            ((1, "m".to_string()), vec![Act::Publish(0)]),
            ((2, "m".to_string()), vec![Act::Count]),
            ((2, "on_t0".to_string()), vec![Act::Count]),
        ]),
        claims: Vec::new(),
    };
    // L0 calls L1, which publishes T0, which L2 handles: L0 reaches L2.
    assert!(!p.oracle(&Claim::ForbidReaches { src: 0, dst: 2 }));
    assert!(!p.oracle(&Claim::ForbidReaches { src: 1, dst: 2 }));
    assert!(p.oracle(&Claim::ForbidReaches { src: 2, dst: 0 }));
    assert!(!p.oracle(&Claim::ForbidReaches { src: 2, dst: 2 }));
    assert!(p.oracle(&Claim::RequireSubscribes { group: 2, topic: 0 }));
    assert!(!p.oracle(&Claim::RequirePublishes { group: 0, topic: 0 }));
    assert!(p.oracle(&Claim::CountPublishers { topic: 0, n: 1 }));
    assert!(!p.oracle(&Claim::CountSubscribers { topic: 0, n: 2 }));
    assert!(p.render().contains("forbid") == false);
}

/// No generated locus publishes a topic it subscribes, over every seed the
/// full matrix takes: the check refuses such a program as a re-entrant
/// cycle, and a cell the compiler refuses holds nothing to a verdict.
#[test]
fn no_generated_locus_publishes_its_own_subscription() {
    for seed in 0..96u64 {
        let p = generate(seed);
        for l in 0..p.loci {
            for t in 0..p.topics {
                assert!(!(p.publishes[l].contains(&t) && p.subscribes[l].contains(&t)), "seed {seed}: L{l} publishes and subscribes T{t}");
            }
        }
        for (l, acts) in p.bodies.iter().flat_map(|((l, _), acts)| acts.iter().map(move |a| (*l, a))) {
            if let Act::Publish(t) = acts {
                assert!(!p.subscribes[l].contains(t), "seed {seed}: L{l} publishes T{t} from a body while subscribing it");
            }
        }
    }
}
