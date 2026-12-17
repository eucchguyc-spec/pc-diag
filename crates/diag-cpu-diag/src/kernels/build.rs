//! Self-contained compilation chunks. The generated source order differs
//! from dependency order. Only idempotent definitions cross worker boundaries.
use super::{AtomicU64, Digest, black_box};
use std::{collections::VecDeque, fmt::Write, sync::atomic::Ordering};

pub(super) const EXPECTED: [u64; 4] = [
    0xed8c4e47016718ec,
    0x48427c986eb039ac,
    0xe94d6fd83dff8197,
    0xe1af09d2c033be23,
];
const N: usize = 256;

fn source(variant: usize) -> String {
    let mut src = String::with_capacity(12288);
    for line in 0..N {
        let id = (line * 59 + variant * 17) & 255;
        let lit = (id * 239 + variant * 373 + 97) & 65535;
        let _ = write!(src, "let sym_{id} = {lit}");
        if id > 0 {
            let left = (id * 7 / 13 + variant) % id;
            let right = (id * 5 / 17 + variant * 3) % id;
            let _ = write!(src, " + sym_{left} * sym_{right}");
        }
        src.push_str(";\n");
    }
    src
}

fn symbol(name: &str) -> Option<usize> {
    name.strip_prefix("sym_")?
        .parse::<usize>()
        .ok()
        .filter(|&n| n < N)
}

fn fingerprint(name: &str) -> u64 {
    name.bytes().fold(0xcbf29ce484222325_u64, |h, c| {
        (h ^ u64::from(c)).wrapping_mul(0x100000001b3)
    })
}

pub(super) struct Sources([String; 4]);
impl Sources {
    pub(super) fn new() -> Self {
        Self(std::array::from_fn(source))
    }
    pub(super) fn compile(&self, index: usize, symbols: &[AtomicU64]) -> Option<u64> {
        let symbols = symbols.first_chunk::<N>()?;
        let mut crc = Digest::default();
        let mut successors: [Vec<usize>; N] = std::array::from_fn(|_| Vec::new());
        let mut indegree = [0u16; N];
        let mut value = [0u64; N];
        for line in black_box(&self.0[index]).lines() {
            let mut lex = line.strip_suffix(';')?.split_ascii_whitespace();
            if lex.next()? != "let" {
                return None;
            }
            let name = lex.next()?;
            let id = symbol(name)?;
            // A perfect hash for exactly this generated symbol set. A
            // competing writer must see the same canonical declaration.
            let slot = (id * 197 + 29) & 255;
            let digest = fingerprint(name);
            if let Err(prior) =
                symbols[slot].compare_exchange(0, digest, Ordering::AcqRel, Ordering::Acquire)
                && prior != digest
            {
                return None;
            }
            if lex.next()? != "=" {
                return None;
            }
            value[id] = lex.next()?.parse().ok()?;
            while let Some(op) = lex.next() {
                if !matches!(op, "+" | "*") {
                    return None;
                }
                let parent = symbol(lex.next()?)?;
                successors[parent].push(id);
                indegree[id] = indegree[id].checked_add(1)?;
                crc.word(fingerprint(op));
            }
        }
        let mut ready = (0..N)
            .filter(|&n| indegree[n] == 0)
            .collect::<VecDeque<_>>();
        let mut visited = 0;
        while let Some(n) = ready.pop_front() {
            visited += 1;
            crc.word(n as u64);
            crc.word(value[n]);
            for &to in &successors[n] {
                let coeff = value[n].rotate_left(11).wrapping_mul(0x9e37_79b9);
                value[to] = value[to].wrapping_add(coeff);
                indegree[to] = indegree[to].checked_sub(1)?;
                if indegree[to] == 0 {
                    ready.push_back(to);
                }
            }
        }
        if visited != N {
            return None;
        }
        // All workers inserted every definition; completion order cannot
        // change this traversal, even if others are between their chunks.
        for slot in symbols {
            crc.word(slot.load(Ordering::Acquire));
        }
        Some(crc.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interleaved_definitions_have_one_canonical_fingerprint() {
        let table = std::array::from_fn::<_, 256, _>(|_| AtomicU64::new(0));
        let tasks = Sources::new();
        std::thread::scope(|scope| {
            for (index, &expected) in EXPECTED.iter().enumerate() {
                let (table, tasks) = (&table, &tasks);
                scope.spawn(move || assert_eq!(tasks.compile(index, table), Some(expected)));
            }
        });
        table[135].fetch_xor(1, Ordering::Relaxed);
        assert_eq!(tasks.compile(0, &table), None);
    }
}
