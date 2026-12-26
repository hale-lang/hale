use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Disk,
};
use hale_model::proof::structural::{Equations, Program, Value};
use hale_types::proof::structural::spine::{composition, Framed, Piece, Producer, Reader};
use std::path::Path;
use Value::*;

fn source() -> Program {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/lean/verification/stored.hl");
    let snap = Snapshot::load(
        &file,
        LoadMode::WholeSeed,
        &Disk,
        Config::check(true, false),
    )
    .ok()
    .unwrap();
    snap.demand_model()
        .unwrap()
        .analyses
        .proof_bodies
        .structural
        .clone()
}

fn heads(pieces: &[Piece]) -> Vec<Value> {
    let [pieces @ .., Piece::Copy] = pieces else {
        panic!("missing final copy")
    };
    assert_eq!(pieces.len() % 2, 0);
    pieces
        .chunks_exact(2)
        .map(|pair| {
            let [Piece::Push(1, w), Piece::Copy] = pair else {
                panic!("expected a copied head")
            };
            w.clone()
        })
        .collect()
}

fn framed(p: &Program, member: usize) -> Option<Framed> {
    let c = composition(p, member, |_| true)?;
    let Producer::Framed(w) = c.first else {
        return None;
    };
    assert_eq!(
        c.inner,
        if w.inline {
            member
        } else {
            p.symbols["encode"]
        }
    );
    let Reader::Initialized(m) = c.second else {
        panic!()
    };
    assert_eq!(m.forwarded, p.functions[member].inputs.len() - 1);
    assert_eq!(m.phases.len(), 13);
    Some(w)
}

#[test]
fn initialized_writers_bind_the_terminal_to_the_callers_flag() {
    let mut p = source();
    let inline = p.symbols["corrupt"];
    let piped = framed(&p, inline).unwrap();
    assert!(piped.inline);
    assert_eq!(piped.initial, [1, 0, 1]);
    assert!(matches!(
        piped.prefix.as_slice(),
        [
            Piece::Push(1, Lit(1)),
            Piece::Copy,
            Piece::Push(1, Lit(120)),
            Piece::Copy
        ]
    ));
    assert!(composition(&p, inline, |name| name != "corrupt").is_none());
    let member = p.symbols["direct"];
    for missing in ["blocks", "trailer"] {
        assert!(composition(&p, member, |name| name != missing).is_none());
    }
    assert!(framed(&p, p.symbols["transcode"]).is_some());
    for flip in [0, 1, 37] {
        let Ok(Equations::Return(Apply(_, a))) = &mut p.functions[p.symbols["encode"]].equations
        else {
            panic!()
        };
        let Apply(_, b) = &mut a[1] else { panic!() };
        let Apply(_, args) = &mut b[1] else { panic!() };
        args[3] = Lit(flip);
        let w = framed(&p, member).unwrap();
        assert_eq!(w.worker, p.symbols["blocks"]);
        assert_eq!(w.initial, [1, 0, flip]);
        assert_eq!(w.fixed, [false, false, true]);
        assert_eq!(w.terminal, p.symbols["trailer"]);
        assert_eq!(heads(&w.prefix), [Lit(1), Lit(120)]);
        let [end, step] = w.arms.as_slice() else {
            panic!()
        };
        assert_eq!(
            heads(&end.pieces),
            [Lit(255), Lit(255), Lit(0), Lit(0), Lit(1)]
        );
        assert_eq!(end.arguments, [Slot(1), Slot(2), Lit(flip)]);
        let term = end.terminal.as_ref().unwrap();
        assert_eq!(term.function, p.symbols["trailer"]);
        let checksum = heads(&term.pieces);
        assert_eq!(checksum.len(), 4);
        if flip == 0 {
            assert!(matches!(&checksum[0],Binary(_,x,y) if **x==Slot(1) && **y==Lit(255)));
        } else {
            assert!(matches!(&checksum[0],Binary(_,_,y) if **y==Lit(flip)));
        }
        assert!(step.terminal.is_none());
        assert_eq!(heads(&step.pieces).len(), 6);
        assert_eq!(step.arguments[2], Lit(flip));
    }
}

fn recursive(p: &mut Program) -> &mut Vec<Value> {
    let worker = p.symbols["blocks"];
    let Ok(Equations::Cases(xs)) = &mut p.functions[worker].equations else {
        panic!()
    };
    let mut v = &mut xs[1];
    loop {
        let Apply(i, ys) = v else { panic!() };
        if *i == worker {
            return ys;
        }
        v = &mut ys[1];
    }
}

#[test]
fn a_successor_must_preserve_the_same_slot_on_the_immediate_child() {
    let mut p = source();
    let member = p.symbols["direct"];
    recursive(&mut p)[3] = Slot(1);
    let w = framed(&p, member).unwrap();
    assert_eq!(w.fixed, [false; 3]);
    assert_eq!(w.arms[0].arguments[2], Slot(3));
    assert!(matches!(
        heads(&w.arms[0].terminal.as_ref().unwrap().pieces)[0],
        Branch(..)
    ));
    recursive(&mut p)[0] = Slot(0);
    assert!(framed(&p, member).is_none());
    let mut p = source();
    let Ok(Equations::Return(Apply(_, xs))) = &mut p.functions[member].equations else {
        panic!()
    };
    xs[0] = Slot(0);
    assert!(framed(&p, member).is_none());
}
