//! F.66: the bundled stdlib's `bounded` list operations are written as
//! the calls a program's snapshot writes for its own, by the shaping
//! (`receiver_calls::rewrite_stdlib_bounded`), since no check settles the
//! stdlib. The checker's walk of the stdlib copy holds the shaping to what
//! the check would decide: it resolves no method call as an operation
//! (one the shaping missed would reach lowering as a method on a value
//! that has none), and it refuses no written operation (one the shaping
//! wrote on something that is no list).

use hale_types::stdlib_bodies::bounded_call_disagreements;

#[test]
fn stdlib_bounded_calls_are_written() {
    let (unwritten, wrong) = bounded_call_disagreements();
    assert_eq!(
        unwritten, 0,
        "the stdlib's shaping left {unwritten} list operation(s) as method calls the check resolved: teach \
         `rewrite_stdlib_bounded` the list's declaration"
    );
    assert!(wrong.is_empty(), "the stdlib's shaping wrote operations on values that are no list: {wrong:?}");
}

/// The shaping writes what it finds: the stdlib uses each operation, so a
/// shaping that wrote none would pass the test above only by finding no
/// method call at all.
#[test]
fn the_stdlib_writes_its_lists_operations() {
    let program = hale_types::stdlib_bodies::program().expect("the stdlib parses");
    let mut ops = std::collections::BTreeSet::new();
    let mut items = program.items.clone();
    hale_syntax::json_gen::rewrite_items(&mut items, &mut |e| {
        if let Some((op, _)) = hale_syntax::bounded_ops::op_call(e) {
            ops.insert(op);
        }
    });
    for op in ["push", "at", "set", "count", "clear"] {
        assert!(ops.contains(op), "no `.{op}` written in the stdlib: {ops:?}");
    }
}
