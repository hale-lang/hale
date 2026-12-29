//! Discover when a right fold has finished consuming a suffix. From
//! then on, another input must prepend its original word and preserve
//! the remaining fields. Both equations are rechecked by induction.
use super::*;
use hale_model::proof::Compare;

pub(super) struct Selection {
    pub suffix: usize,
    pub first: usize,
    pub select: usize,
    pub args: String,
    pub guards: Vec<String>,
    pub proof: String,
}

// Reuse the actual two-step preparation. Keep the call at the end of
// the accepting branch opaque until its input has a known constructor.
pub(super) fn discover(ir: &Program, frame: &Json, input: &List) -> Option<Selection> {
    let fold = frame["guarded_return"]["deferred"].as_u64()? as usize;
    let [start, project] = frame["parser_call"].as_array()?.as_slice() else {
        return None;
    };
    let first = start["function"].as_u64()? as usize;
    let select = project["function"].as_u64()? as usize;
    let [p, q] = start["words"].as_array()?.as_slice() else {
        return None;
    };
    let (p, q) = (Lit(p.as_i64()?), Lit(q.as_i64()?));
    let prep = Apply(
        first,
        vec![
            input.cons(Slot(0), input.cons(Slot(1), Slot(2))),
            p.clone(),
            q.clone(),
        ],
    );
    let keep = (0..ir.functions.len())
        .filter(|i| *i != first)
        .collect::<Vec<_>>();
    let mut route = reduce(ir, &prep, &[Slot(0), Slot(1), Slot(2)], &keep, &mut 512)?;
    let mut guards = vec![];
    while let Branch(Compare::Eq, test, yes, no) = route {
        if !matches!(*no, Construct(_, _, _)) {
            return None;
        }
        guards.push(format!("{} = {}", term(&test[0]), term(&test[1])));
        route = *yes;
    }
    if !matches!(route, Apply(f,ref args) if f == fold && matches!(args.as_slice(), [Slot(2), _]))
        || guards.is_empty()
        || !project["words"].as_array()?.is_empty()
    {
        return None;
    }
    let mut proof = String::new();
    let suffix = stabilize(&mut proof, ir, input, fold, select)?;
    let end = suffix + 2;
    let k = input.family;
    let xs = vars(0..end);
    let tail = vars(2..end);
    let args = format!("{} {}", term(&p), term(&q));
    let gates = conditions("gate", &guards);
    let rules = (0..guards.len())
        .map(|j| format!(", gate{j}"))
        .collect::<String>();
    let raw = input.prepend(0..2, format!("(finish {tail} payload)"));
    writeln!(
        proof,
        "
theorem selected ({xs} : BitVec 64) (payload : D{k}){gates} :
    f{select} (f{first} {raw} {args}) = payload := by
  simp +decide only [f{first}, ite_true, ite_false{rules}]
  rw [restore]
  rfl"
    )
    .unwrap();
    Some(Selection {
        suffix,
        first,
        select,
        args,
        guards,
        proof,
    })
}

fn stabilize(
    out: &mut String,
    ir: &Program,
    input: &List,
    fold: usize,
    select: usize,
) -> Option<usize> {
    let List {
        family: k,
        empty,
        cell,
    } = *input;
    let Equations::Cases(arms) = ir.functions[fold].equations.as_ref().ok()? else {
        return None;
    };
    let Apply(combine, args) = &arms[cell] else {
        return None;
    };
    if args != &[Apply(fold, vec![Slot(3), Slot(1)]), Slot(2), Slot(1)] {
        return None;
    }
    // The abstract slots are the carried word, payload and suffix
    // words. Derive the first reachable state retaining the empty spine.
    for n in 1..=machine::STAGES_PER_PROOF {
        let suffix = (2..n + 2)
            .rev()
            .fold(input.nil(), |xs, i| input.cons(Slot(i), xs));
        let params = (0..n + 2).map(Slot).collect::<Vec<_>>();
        let call = |xs| Apply(fold, vec![xs, Slot(0)]);
        let mut state = reduce(ir, &call(suffix.clone()), &params, &[], &mut 2048)?;
        let Construct(_, _, fields) = &mut state else {
            return None;
        };
        let Some(child) = fields.iter_mut().find(|v| **v == input.nil()) else {
            continue;
        };
        *child = Slot(1);
        if reduce(
            ir,
            &Apply(select, vec![state.clone()]),
            &params,
            &[],
            &mut 128,
        )? != Slot(1)
        {
            return None;
        }
        let head = Slot(n + 2);
        let step = Apply(*combine, vec![state.clone(), head.clone(), Slot(0)]);
        let mut bind = params;
        bind.push(head.clone());
        let actual = reduce(ir, &step, &bind, &[], &mut 2048)?;
        bind[1] = input.cons(head, Slot(1));
        if actual != reduce(ir, &state, &bind, &[], &mut 2048)? {
            return None;
        }
        let trailer = term(&suffix);
        let xs = vars(2..n + 2);
        let result = term(&state);
        writeln!(
            out,
            "
def finish ({xs} : BitVec 64) : D{k} → D{k}
  | .c{empty} => {trailer}
  | .c{cell} a t => .c{cell} a (finish {xs} t)

theorem restore (x0 {xs} : BitVec 64) (x1 : D{k}) :
    f{fold} (finish {xs} x1) x0 = {result} := by
  induction x1 with
  | c{empty} => rfl
  | c{cell} a t ih =>
    rw [finish, f{fold}, ih]
    rfl"
        )
        .unwrap();
        return Some(n);
    }
    None
}
