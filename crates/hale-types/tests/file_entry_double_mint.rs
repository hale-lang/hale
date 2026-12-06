//! The file-entry verbs (`hale run <file>`, `hale test`, `hale replay`,
//! `hale bench`) mint the snapshot before any desugar runs, and the
//! resolved-program step then runs the desugars and mints again. A
//! desugar that copies a subtree with its identities makes the second
//! mint find one id on two sites, which is a panic (the api surface's
//! copies did exactly that, review of phase 1, finding 19). Every
//! desugar that copies clears the copy's ids; nothing guards the rule
//! itself except this: every corpus program, minted first and resolved
//! second, resolves without a panic.

#[path = "support/entries.rs"]
mod entries;

/// How many slices the corpus is walked in. One walk of every program
/// took 275-342 s on CI's quick runners against a 480 s limit
/// (`.config/nextest.toml`) and grows with every program added (a DNA
/// test or a `dna/*.hl` change is a corpus program): a change that adds a
/// large one crossed it (GH #2317, >480 s). Each slice is its own test,
/// so nextest runs them as parallel processes and none nears the limit;
/// raise SLICES, never the timeout, when one does.
const SLICES: usize = 8;

/// The programs of slice `k`: every SLICES-th of the sorted corpus,
/// starting at `k`, so the large programs (which cluster by directory)
/// spread over the slices instead of landing in one.
fn slice(k: usize) -> Vec<hale_corpus::Program> {
    let programs = hale_corpus::parseable(|s| hale_syntax::parse_source(s).is_ok());
    assert!(programs.len() > 1000, "the corpus is not there ({})", programs.len());
    programs.into_iter().enumerate().filter(|(i, _)| i % SLICES == k).map(|(_, p)| p).collect()
}

/// Every program of slice `k`, minted first and resolved second, resolves
/// without a panic; and enough of them resolve that the walk is real.
fn survives_a_mint_before_the_resolved_program(k: usize) {
    let programs = slice(k);
    let mut resolved = 0usize;
    for p in &programs {
        let Ok(mut program) = hale_syntax::parse_source(&p.source) else {
            continue;
        };
        // The file-entry order: mint over the raw program, no source map
        // (its seed is the program's ordinal), no desugar before it.
        let _ = hale_types::snapshot::mint([(p.origin.as_str(), &mut program)], &[]);
        // Then the resolved-program step, which runs every desugar and
        // mints again. A refusal (`Err`) is a program the resolver
        // refuses on its merits; a panic here is a copied identity.
        if entries::resolve_program(&program, &[], &[], &hale_types::form_rows::FormRows::default(), &hale_types::binding_rows::BindingRows::default(), &hale_types::placement::PlacementTable::default(), &hale_types::typed_bodies::TypedBodies::default()).is_ok() {
            resolved += 1;
        }
    }
    // the whole walk asserted more than 500 of more than 1000: a slice
    // holds its share of that
    assert!(resolved > 500 / SLICES, "slice {k}: too few programs resolved ({resolved} of {})", programs.len());
}

macro_rules! mint_slices {
    ($($name:ident => $k:expr),* $(,)?) => { $( #[test] fn $name() { survives_a_mint_before_the_resolved_program($k); } )* };
}
mint_slices! {
    every_corpus_program_survives_a_mint_slice_0 => 0,
    every_corpus_program_survives_a_mint_slice_1 => 1,
    every_corpus_program_survives_a_mint_slice_2 => 2,
    every_corpus_program_survives_a_mint_slice_3 => 3,
    every_corpus_program_survives_a_mint_slice_4 => 4,
    every_corpus_program_survives_a_mint_slice_5 => 5,
    every_corpus_program_survives_a_mint_slice_6 => 6,
    every_corpus_program_survives_a_mint_slice_7 => 7,
}

/// The slices are the corpus: every program lands in exactly one.
#[test]
fn the_mint_slices_cover_the_corpus_once() {
    let all = hale_corpus::parseable(|s| hale_syntax::parse_source(s).is_ok());
    let mut seen: Vec<String> = (0..SLICES).flat_map(|k| slice(k).into_iter().map(|p| p.origin)).collect();
    seen.sort();
    let mut want: Vec<String> = all.into_iter().map(|p| p.origin).collect();
    want.sort();
    assert_eq!(seen, want);
}
