//! Generalize an initialized word accumulator as the value to substitute
//! for a distinguished result. Neither the initial value nor a branch
//! condition suffices to close a case without a checked induction.
use super::*;

pub(super) fn discover(ir: &Program, target: usize, reference: usize) -> Option<Derivation> {
    // Opening the two entries must expose exactly the generalization
    // specialized at its seed. Never rely on a further simplification
    // of a caller's operands to recover that specialization in replay.
    let wrapper = &ir.functions[target];
    let original = &ir.functions[reference];
    let Equations::Return(actual @ Apply(f, args)) = wrapper.equations.as_ref().ok()? else {
        return None;
    };
    let arity = wrapper.inputs.len();
    let Sort::Data(family) = *wrapper.inputs.first()? else {
        return None;
    };
    // Only the initializer can intervene between forwarded inputs.
    let seed_at = args.iter().position(|v| matches!(v, Lit(_)))?;
    let mut forwarded = (0..arity).map(Slot).collect::<Vec<_>>();
    if wrapper.result != Sort::Word
        || original.result != Sort::Word
        || wrapper.inputs != original.inputs
        || !matches!(ir.functions[*f].equations, Ok(Equations::Cases(_)))
        || seed_at == 0
        || args.len() != arity + 1
    {
        return None;
    }
    forwarded.insert(seed_at, args[seed_at].clone());
    if *args != forwarded {
        return None;
    }
    let mut fuel = NORMALIZATION;
    let mut params = (1..arity)
        .map(|i| (wrapper.inputs[i], Slot(i)))
        .collect::<Vec<_>>();
    let left = abstract_context(ir, actual, &mut params).ok()?;
    let [(Sort::Word, seed @ Lit(_))] = &params[arity - 1..] else {
        return None;
    };
    let result = Apply(reference, (0..arity).map(Slot).collect());
    let right = Branch(
        Compare::Eq,
        Box::new([result.clone(), seed.clone()]),
        Slot(arity).into(),
        result.into(),
    );
    let mut lemma = Lemma {
        left,
        right,
        params,
        bits: vec![],
        guarded: vec![],
    };
    let open = induct_case(
        ir,
        family,
        &mut lemma,
        &mut fuel,
        false,
        Reduction::DefaultWord,
        |_, _, _| Ok(None),
    )
    .ok()?;
    open.is_none().then_some(Derivation::Direct(lemma))
}

// Treat residual word calls as arbitrary inputs. Identical resolved
// applications share a variable, different operands never do.
pub(super) fn compare(
    ir: &Program,
    mut left: Value,
    mut right: Value,
    params: &[(Sort, Value)],
    fields: &[Sort],
    fuel: &mut usize,
) -> Option<Guarded> {
    let mut extra = Vec::new();
    let base = 1 + params.len() + fields.len();
    let mut nodes = vec![&mut left, &mut right];
    while let Some(v) = nodes.pop() {
        spend(fuel, 1).ok()?;
        match v {
            Apply(id, _) if ir.functions[*id].result == Sort::Word => {
                let index = match extra.iter().position(|x| x == v) {
                    Some(i) => i,
                    None => {
                        if extra.len() >= CONTEXT {
                            return None;
                        }
                        extra.push(std::mem::replace(v, Slot(0)));
                        extra.len() - 1
                    }
                };
                *v = Slot(base + index);
            }
            Branch(_, test, yes, no) => {
                nodes.extend(test.iter_mut());
                nodes.extend([yes.as_mut(), no.as_mut()]);
            }
            Binary(_, a, b) => nodes.extend([a.as_mut(), b.as_mut()]),
            _ => {}
        }
    }
    let mut types = fields.to_vec();
    types.resize(fields.len() + extra.len(), Sort::Word);
    guarded::guarded(left, right, params, &types, fuel, false)
}
