//! Losslessly pack the complete lower call table and memberships.
//! No transitive reduction. The two helper kinds have distinct ordinals.
use super::{frontend::Graph, EFFECTS};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const BLOCK: usize = 8192;

struct Blocks<'a> {
    writer: &'a mut BufWriter<File>,
    count: usize,
}

impl Blocks<'_> {
    fn row(&mut self, values: &[usize]) -> io::Result<()> {
        if self.count % BLOCK == 0 {
            if self.count > 0 {
                self.writer.write_all(b"\",")?;
            }
            self.writer.write_all(b"\n    \"")?;
        }
        for &value in values {
            let mut n = value;
            while n >= 32 {
                self.writer.write_all(&[ALPHABET[n % 32 + 32]])?;
                n >>= 5;
            }
            self.writer.write_all(&[ALPHABET[n]])?;
        }
        self.count += 1;
        Ok(())
    }

    fn end(self) -> io::Result<usize> {
        if self.count > 0 {
            self.writer.write_all(b"\"")?;
        }
        self.writer.write_all(b"\n  ]\n")?;
        Ok(self.count)
    }
}

pub(super) struct Counts {
    pub sites: usize,
    pub methods: usize,
    pub edges: [usize; 2],
    pub max: usize,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(super) fn encode(g: &Graph, path: &Path) -> io::Result<Counts> {
    let loci = &g.tower.loci;
    let max = loci
        .last()
        .ok_or_else(|| invalid("empty theory group"))?
        .layer;
    let headline = g
        .nodes
        .len()
        .checked_mul(3)
        .filter(|n| *n < usize::MAX)
        .ok_or_else(|| invalid("too many methods"))?;
    let main = headline + 1;
    let mut w = BufWriter::new(File::create_new(path)?);
    writeln!(w,"import TowerData\n\ndef data : HaleTower.Data := {{\n  layers := {max}\n  main := {main}\n  headline := {headline}")?;
    write!(w, "  loci := [")?;
    let mut rows = Blocks {
        writer: &mut w,
        count: 0,
    };
    for (i, l) in loci.iter().enumerate() {
        if l.members.is_empty() {
            return Err(invalid("empty theory"));
        }
        rows.row(&[i, l.layer])?;
    }
    rows.end()?;
    let layer = |id: usize| loci[g.tower.owners[id]].layer;
    write!(w, "  members := [")?;
    let mut rows = Blocks {
        writer: &mut w,
        count: 0,
    };
    for (i, n) in g.nodes.iter().enumerate() {
        // Every declaration is reachable in this closed, single-root cone.
        // Reject flags before constructing the clean label table.
        if n.flags != 0 {
            let tags = EFFECTS
                .iter()
                .enumerate()
                .filter_map(|(j, t)| (n.flags & (1 << j) != 0).then_some(*t))
                .collect::<Vec<_>>();
            return Err(invalid(format!(
                "reachable forbidden effects at decl_{i}: {tags:?}"
            )));
        }
        let owner = g.tower.owners[i];
        rows.row(&[3 * i, owner, layer(i)])?;
        for (j, out) in n.out.iter().enumerate() {
            if !out.is_empty() {
                rows.row(&[3 * i + 1 + j, owner, layer(i)])?;
            }
        }
    }
    let methods = rows.end()? + 2;
    write!(w, "  sites := [")?;
    let mut rows = Blocks {
        writer: &mut w,
        count: 0,
    };
    let mut edges = [0usize; 2];
    for (i, n) in g.nodes.iter().enumerate() {
        for (j, out) in n.out.iter().enumerate() {
            if !out.is_empty() {
                rows.row(&[3 * i, 3 * i + 1 + j, layer(i), 0])?;
            }
        }
        for (j, out) in n.out.iter().enumerate() {
            edges[j] += out.len();
            for &d in out {
                let d = d as usize;
                let target = layer(d);
                let delta = layer(i)
                    .checked_sub(target)
                    .ok_or_else(|| invalid("upward call"))?;
                if delta == 0 && g.tower.owners[i] != g.tower.owners[d] {
                    return Err(invalid("non-descending cross-locus edge"));
                }
                rows.row(&[3 * i + 1 + j, 3 * d, target, delta])?;
            }
        }
    }
    rows.row(&[headline, 3 * g.root, layer(g.root), max + 1 - layer(g.root)])?;
    rows.row(&[main, headline, max + 1, 0])?;
    let sites = rows.end()?;
    writeln!(w, "}}")?;
    w.flush()?;
    Ok(Counts {
        sites,
        methods,
        edges,
        max,
    })
}
