//! Discover a linear writer whose branches prepend to the recursively
//! produced suffix. A retained helper becomes an invocation, an inlined
//! helper contributes its own writes and return copy. These are proposals
//! only. The linked interpreter must recover the same operations.
use super::*;

pub struct Writer {
    pub helpers: Vec<Helper>,
    pub arms: Vec<Arm>,
}

pub struct Helper {
    pub function: usize,
    pub pieces: Vec<Piece>,
}

pub enum Piece {
    Push(usize, Value),
    Invoke(usize, Value),
    Copy,
}

pub struct Arm {
    pub choice: Choice,
    pub window: Option<(i64, Choice)>,
}

#[derive(Clone)]
pub enum Choice {
    Test(Compare, [Value; 2], Box<Choice>, Box<Choice>),
    Call {
        helper: usize,
        word: Value,
        terminal: Option<usize>,
    },
}

impl Choice {
    fn abstract_over(&mut self, mask: &Value) -> Option<()> {
        match self {
            Self::Call { word, .. } => abstract_word(word, mask),
            Self::Test(_, [x, y], a, b) => {
                abstract_word(x, mask)?;
                abstract_word(y, mask)?;
                a.abstract_over(mask)?;
                b.abstract_over(mask)
            }
        }
    }
}

struct Search<'a> {
    p: &'a Program,
    retained: &'a dyn Fn(&str) -> bool,
    writer: usize,
    output: usize,
    helpers: Vec<Helper>,
    pending: Vec<usize>,
    fuel: usize,
}

impl Search<'_> {
    fn helper(&mut self, i: usize) -> Option<usize> {
        if let Some(j) = self.helpers.iter().position(|h| h.function == i) {
            return Some(j);
        }
        if !(self.retained)(&self.p.functions[i].name) {
            return None;
        }
        let mut pieces = vec![];
        self.expand(i, &Slot(0), &mut pieces)?;
        let index = self.helpers.len();
        if index >= CONTEXT {
            return None;
        }
        self.helpers.push(Helper {
            function: i,
            pieces,
        });
        Some(index)
    }

    fn expand(&mut self, i: usize, word: &Value, pieces: &mut Vec<Piece>) -> Option<()> {
        let f = &self.p.functions[i];
        let Ok(Equations::Return(body)) = &f.equations else {
            return None;
        };
        if self.pending.len() >= CONTEXT
            || self.pending.contains(&i)
            || f.inputs != [Sort::Word, Sort::Data(self.output)]
            || f.result != Sort::Data(self.output)
        {
            return None;
        }
        self.pending.push(i);
        let v = bind_with(
            Reduction::Conversion,
            body,
            &[word.clone(), Slot(1)],
            &mut self.fuel,
        )
        .ok()?;
        self.prepend(&v, pieces)?;
        pieces.push(Piece::Copy);
        self.pending.pop();
        Some(())
    }

    fn prepend(&mut self, v: &Value, pieces: &mut Vec<Piece>) -> Option<()> {
        spend(&mut self.fuel, 1).ok()?;
        let args = match v {
            Slot(1) => return Some(()),
            Apply(_, xs) | Construct(_, _, xs) => xs,
            _ => return None,
        };
        let [word, tail] = args.as_slice() else {
            return None;
        };
        // Only the word is in scope in the operation check. A helper
        // that inspects the suffix needs a stronger frame relation.
        if !transport::independent(word, 1) {
            return None;
        }
        self.prepend(tail, pieces)?;
        if pieces.len() >= DEPTH as usize {
            return None;
        }
        match v {
            Construct(k, t, _) if *k == self.output => pieces.push(Piece::Push(*t, word.clone())),
            Apply(i, _) if (self.retained)(&self.p.functions[*i].name) => {
                let j = self.helper(*i)?;
                pieces.push(Piece::Invoke(j, word.clone()));
            }
            Apply(i, _) => self.expand(*i, word, pieces)?,
            _ => return None,
        }
        Some(())
    }

    fn choice(&mut self, v: &Value, child: bool) -> Option<Choice> {
        spend(&mut self.fuel, 1).ok()?;
        match v {
            Branch(op, test, y, n) if child => Some(Choice::Test(
                *op,
                *test.clone(),
                self.choice(y, child)?.into(),
                self.choice(n, child)?.into(),
            )),
            Apply(i, args) => {
                let [word, tail] = args.as_slice() else {
                    return None;
                };
                let terminal = match tail {
                    Apply(k, xs) if child && *k == self.writer && xs == &[Slot(2)] => None,
                    Construct(k, t, xs)
                        if !child
                            && *k == self.output
                            && xs.is_empty()
                            && transport::independent(word, 0) =>
                    {
                        Some(*t)
                    }
                    _ => return None,
                };
                Some(Choice::Call {
                    helper: self.helper(*i)?,
                    word: word.clone(),
                    terminal,
                })
            }
            _ => None,
        }
    }
}

pub(super) fn writer(
    p: &Program,
    writer: usize,
    retained: &dyn Fn(&str) -> bool,
) -> Option<Writer> {
    let f = &p.functions[writer];
    let ([Sort::Data(k)], Sort::Data(output), Ok(Equations::Cases(cases))) =
        (f.inputs.as_slice(), f.result, &f.equations)
    else {
        return None;
    };
    if !linear(p, *k) || !linear(p, output) {
        return None;
    }
    let mut search = Search {
        p,
        retained,
        writer,
        output,
        helpers: vec![],
        pending: vec![],
        fuel: NORMALIZATION,
    };
    let mut arms = vec![];
    for ((_, slots), arm) in p.families[*k].variants.iter().zip(cases) {
        let child = match slots.as_slice() {
            [] => false,
            [Sort::Word, Sort::Data(_)] => true,
            _ => return None,
        };
        let choice = search.choice(arm, child)?;
        let window = if child {
            let mask = masked::windows(arm, &Lit(0), &mut search.fuel)?
                .into_iter()
                .next()?;
            let Binary(_, a, b) = &mask else { return None };
            let (Slot(1), Lit(bits)) = (&**a, &**b) else {
                return None;
            };
            let mut projected = choice.clone();
            projected.abstract_over(&mask)?;
            Some((*bits, projected))
        } else {
            None
        };
        arms.push(Arm { choice, window });
    }
    (arms.len() == cases.len()).then_some(Writer {
        helpers: search.helpers,
        arms,
    })
}

#[test]
fn prefix_words_may_not_read_the_suffix() {
    let p = Program::default();
    let mut s = Search {
        p: &p,
        retained: &|_| false,
        writer: 0,
        output: 1,
        pending: vec![],
        helpers: vec![],
        fuel: NORMALIZATION,
    };
    let cell = |v| Construct(1, 1, vec![v, Slot(1)]);
    assert!(s.prepend(&cell(Slot(0)), &mut vec![]).is_some());
    let reads_tail = Apply(2, vec![Slot(1)]);
    assert!(s.prepend(&cell(reads_tail), &mut vec![]).is_none());
}
