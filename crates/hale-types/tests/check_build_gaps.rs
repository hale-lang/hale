//! Three shapes `hale check` passed and `hale build` refused, from a
//! verification pass over the project's technical articles: a `Drain<T>`
//! batch handler on a topic no `shm_ring` carries (GH #2434), an index on a
//! locus such as a `replicas` field (GH #2435), and a `Drain<T>` bound by
//! `let` (GH #2436). Each is refused at the check now.

#[path = "support/entries.rs"]
mod entries;
use entries::check_program;
use hale_frontend::frontend::LoadMode;
use hale_frontend::snapshot::{Config, Snapshot};
use hale_frontend::source::Disk;
use hale_syntax::parse_source;

fn messages(src: &str) -> Vec<String> {
    let prog = parse_source(src).expect("parse");
    check_program(&prog).into_iter().map(|d| d.message).collect()
}

#[test]
fn a_drain_handler_on_an_unbound_topic_is_refused() {
    let src = "type Update { n: Int = 0; }\ntopic Updates { payload: Update; subject: \"u\"; }\nlocus Agg {\n    params { total: Int = 0; }\n    bus { subscribe Updates as on_updates; }\n    fn on_updates(feed: Drain<Update>) { for u in feed { self.total = self.total + u.n; } }\n}\nfn main() { Agg { }; }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("`Drain<T>` batch handler") && m.contains("no binding carries this topic")), "{got:?}");
}

#[test]
fn an_index_on_a_locus_is_refused() {
    let src = "locus Worker {\n    params { n: Int = 0; }\n}\nmain locus App {\n    params { w: Worker = Worker { }; }\n    run() { println(self.w[0].n); }\n}\nfn main() { App { }; }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("`self.w[i]`") && m.contains("has no index")), "{got:?}");
}

#[test]
fn a_drain_bound_by_let_is_refused() {
    let src = "type Update { n: Int = 0; }\ntopic Updates { payload: Update; subject: \"u\"; }\nlocus Agg {\n    params { total: Int = 0; }\n    bus { subscribe Updates as on_updates; }\n    fn on_updates(feed: Drain<Update>) {\n        let f = feed;\n        for u in f { self.total = self.total + u.n; }\n    }\n}\nfn main() { Agg { }; }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("is no storable value")), "{got:?}");
}

/// #2466 review: `Drain<Update>` is named `Drain_Update` inside the check,
/// so a type the program declares under that name is refused where it is
/// declared, and a real drain bound by `let` is still refused beside it.
#[test]
fn a_type_named_like_a_drain_is_refused() {
    let src = "type Update { n: Int = 0; }\ntype Drain_Update { label: Int = 0; }\ntopic Updates { payload: Update; subject: \"u\"; }\nlocus Agg {\n    params { total: Int = 0; }\n    bus { subscribe Updates as on_updates; }\n    fn on_updates(feed: Drain<Update>) {\n        let f = if true { feed } else { feed };\n        for u in f { self.total = self.total + u.n; }\n    }\n}\nfn main() { Agg { }; }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.starts_with("type `Drain_Update`: a name starting `Drain_` is the batch drain's")), "{got:?}");
    assert!(got.iter().any(|m| m.starts_with("let `f`") && m.contains("is no storable value")), "{got:?}");
}

/// A generic under the prefix is refused too: its instance `Drain_Box<Int>`
/// is named `Drain_Box_Int`, as `Drain<Box_Int>` is (#2466 review).
#[test]
fn a_generic_under_the_drain_prefix_is_refused() {
    let src = "locus Box_Int { params { y: Int = 0; } }\ntype Drain_Box<T> { x: T; }\nfn keep(r: Drain_Box<Int>) { let copy = r; println(copy.x); }\nfn main() { let r: Drain_Box<Int> = Drain_Box { x: 42 }; keep(r); }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.starts_with("type `Drain_Box`: a name starting `Drain_`")), "{got:?}");
}

/// An imported seed's declaration under the prefix is refused where it is
/// consumed as where it is written: the check sees it under its merged name
/// (#2466 review).
#[test]
fn a_library_type_under_the_drain_prefix_is_refused_in_its_consumer() {
    let d = std::env::temp_dir().join(format!("hale_drain_prefix_import_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("helper")).unwrap();
    std::fs::write(d.join("hale.toml"), "[deps]\n").unwrap();
    std::fs::write(d.join("helper/hale.toml"), "[deps]\n").unwrap();
    std::fs::write(
        d.join("helper/main.hl"),
        "type Drain_State { value: Int = 24; }\nfn sample() -> Int { let state = Drain_State { }; return state.value; }\n",
    )
    .unwrap();
    std::fs::write(d.join("main.hl"), "import \"helper\" as helper;\nfn main() { println(helper::sample()); }\n").unwrap();
    let snap = Snapshot::load(&d, LoadMode::WholeSeed, &Disk, Config::check(false, false)).ok().expect("it loads");
    let diags = match snap.demand_check() {
        Ok(c) => c.diags.clone(),
        Err(b) => b.because.clone(),
    };
    let _ = std::fs::remove_dir_all(&d);
    let got: Vec<String> = diags.iter().filter(|d| d.is_error()).map(|d| d.message.clone()).collect();
    assert!(got.iter().any(|m| m.starts_with("type `Drain_State`: a name starting `Drain_`")), "{got:?}");
}

/// A name the program writes itself is read as written, even one that
/// looks merged (#2466 review): `__lib_Drain_State` is no `Drain_` name.
#[test]
fn a_local_name_that_looks_merged_is_read_as_written() {
    let src = "type __lib_Drain_State { value: Int = 24; }\nfn main() { let state = __lib_Drain_State { }; println(state.value); }\n";
    let got = messages(src);
    assert!(!got.iter().any(|m| m.contains("a name starting `Drain_`")), "{got:?}");
}

/// The errors of the seed at `d` (its files written by `files`, each
/// directory given a manifest), the directory removed after.
fn seed_errors(d: &std::path::Path, files: &[(&str, &str)]) -> Vec<String> {
    seed_errors_at(d, files, "app")
}

/// The same, loading `target` (a directory, or a file as a seed of one).
fn seed_errors_at(d: &std::path::Path, files: &[(&str, &str)], target: &str) -> Vec<String> {
    let _ = std::fs::remove_dir_all(d);
    for (path, text) in files {
        let f = d.join(path);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f.parent().unwrap().join("hale.toml"), "[deps]\n").unwrap();
        std::fs::write(&f, text).unwrap();
    }
    let snap = Snapshot::load(&d.join(target), LoadMode::WholeSeed, &Disk, Config::check(false, false)).ok().expect("it loads");
    let diags = match snap.demand_check() {
        Ok(c) => c.diags.clone(),
        Err(b) => b.because.clone(),
    };
    let _ = std::fs::remove_dir_all(d);
    diags.iter().filter(|d| d.is_error()).map(|d| d.message.clone()).collect()
}

/// A re-export's alias is no declaration (#2466 review): a library's
/// `Item` re-exported as `Drain_View` passes wherever it is consumed, and a
/// library's `Drain_State` re-exported as `Row` is refused there, whatever
/// the other imports' aliases are.
#[test]
fn a_re_export_alias_neither_makes_nor_hides_a_drain_name() {
    let base = std::env::temp_dir().join(format!("hale_drain_reexport_{}", std::process::id()));
    let reserved = |errs: &[String]| errs.iter().any(|m| m.contains("a name starting `Drain_`"));
    let errs = seed_errors(
        &base,
        &[
            ("leaf/main.hl", "type Item { value: Int = 24; }\n"),
            ("wrapper/main.hl", "import \"../leaf\" as inner { Item as Drain_View };\nfn get() -> Int { let v = Drain_View { }; return v.value; }\n"),
            ("other/main.hl", "import \"../leaf\" as inner;\nfn two() -> Int { let i = inner::Item { }; return i.value; }\n"),
            ("app/main.hl", "import \"../wrapper\" as wrapper;\nimport \"../other\" as other;\nfn main() { println(wrapper::get() + other::two()); }\n"),
        ],
    );
    assert!(!reserved(&errs), "{errs:?}");
    let errs = seed_errors(
        &base,
        &[
            ("leaf/main.hl", "type Drain_State { value: Int = 24; }\n"),
            ("wrapper/main.hl", "import \"../leaf\" as inner { Drain_State as Row };\nfn get() -> Int { let v = Row { }; return v.value; }\n"),
            ("other/main.hl", "import \"../leaf\" as inner;\nfn two() -> Int { return 2; }\n"),
            ("app/main.hl", "import \"../wrapper\" as wrapper;\nimport \"../other\" as other;\nfn main() { println(wrapper::get() + other::two()); }\n"),
        ],
    );
    assert!(reserved(&errs), "{errs:?}");
}

/// A single-file library beside its entry, whose stem starts with `x`
/// (encoded `x78…` as its library id), is read through too (#2466 review).
#[test]
fn a_single_file_library_named_x_is_read_through() {
    let base = std::env::temp_dir().join(format!("hale_drain_xml_{}", std::process::id()));
    let errs = seed_errors_at(
        &base,
        &[
            ("app/xml.hl", "type Drain_State { value: Int = 24; }\nfn sample() -> Int { let s = Drain_State { }; return s.value; }\n"),
            ("app/main.hl", "import \"xml\" as helper;\nfn main() { println(helper::sample()); }\n"),
        ],
        "app/main.hl",
    );
    assert!(errs.iter().any(|m| m.starts_with("type `Drain_State`: a name starting `Drain_`")), "{errs:?}");
}

#[test]
fn an_index_on_a_generic_locus_is_refused() {
    let src = "locus Worker<T> { params { n: Int = 1; } }\nfn get(w: Worker<Int>) -> Int { return w[0].n; }\nfn main() { println(get(Worker<Int> { })); }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("`w[i]`") && m.contains("has no index")), "{got:?}");
}
