use std::collections::HashMap;

/// Interns stat field names into dense indices so builds can use compact
/// `u16`-indexed vectors instead of string lookups.
#[derive(Default, Clone)]
pub struct StatVocab {
    names: Vec<String>,
    index: HashMap<String, u16>,
}

impl StatVocab {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, name: &str) -> u16 {
        if let Some(&i) = self.index.get(name) {
            return i;
        }
        let i = self.names.len() as u16;
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), i);
        i
    }

    pub fn get(&self, name: &str) -> Option<u16> {
        self.index.get(name).copied()
    }

    pub fn name(&self, idx: u16) -> &str {
        &self.names[idx as usize]
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// All stat names, for census/verification output.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(|s| s.as_str())
    }
}

/// A sparse stat delta: one (index, value) pair. Candidates and level tables
/// are kept sparse; the evaluator folds them onto a dense base vector.
pub type SparseStat = (u16, f32);

/// Accumulator that builds a sorted sparse vector from named fields.
#[derive(Default)]
pub struct SparseBuilder {
    acc: HashMap<u16, f32>,
}

impl SparseBuilder {
    pub fn add(&mut self, idx: u16, value: f32) {
        if value != 0.0 {
            *self.acc.entry(idx).or_default() += value;
        }
    }

    pub fn build(mut self) -> Vec<SparseStat> {
        let mut v: Vec<SparseStat> = self.acc.drain().collect();
        v.sort_unstable_by_key(|&(i, _)| i);
        v
    }
}

/// Fold a sparse vector onto a dense base (in place).
pub fn fold_dense(base: &mut [f32], sparse: &[SparseStat]) {
    for &(i, v) in sparse {
        base[i as usize] += v;
    }
}

/// Sum two sparse vectors into a new one (sorted merge).
pub fn sparse_add(a: &[SparseStat], b: &[SparseStat]) -> Vec<SparseStat> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].0.cmp(&b[j].0) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                let v = a[i].1 + b[j].1;
                if v != 0.0 {
                    out.push((a[i].0, v));
                }
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}
