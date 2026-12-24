//! Dense retrieval (ULTRAPLAN 3.7): an int8 Matryoshka prefilter (first 256 dims, renormalized)
//! over a contiguous in-memory matrix, then exact rescoring with the full vector stored as f16.

use std::collections::{HashMap, HashSet};

pub const PREFILTER_DIMS: usize = 256;
pub const PREFILTER_CANDIDATES: usize = 300;

#[derive(Debug, Clone, PartialEq)]
pub struct DenseHit {
    pub public_id: String,
    pub score: f32,
}

/// One encoded vector (schema v3). Only `vfull` and `sfull` are stored; the 256-d prefilter
/// prefix is derived from them, so a vector read back from the database is identical to the
/// one encoded.
#[derive(Debug, Clone, PartialEq)]
pub struct EncodedVector {
    pub dim: usize,
    /// Matryoshka prefix (first 256 dims, renormalized), int8, derived from `vfull`.
    pub v256: Vec<i8>,
    pub s256: f32,
    /// The L2-normalized full vector, int8 with one scale (`value ≈ vfull[i] × sfull`).
    pub vfull: Vec<i8>,
    pub sfull: f32,
}

impl EncodedVector {
    /// Bytes stored in `chunk_vec.v`.
    pub fn stored_bytes(&self) -> Vec<u8> {
        self.vfull.iter().map(|v| *v as u8).collect()
    }

    /// Rebuild from `chunk_vec.v` and `chunk_vec.scale`.
    pub fn from_stored(dim: usize, v: &[u8], scale: f32) -> Option<Self> {
        if v.len() != dim || dim == 0 || !scale.is_finite() {
            return None;
        }
        Some(Self::from_full(v.iter().map(|b| *b as i8).collect(), scale))
    }

    fn from_full(vfull: Vec<i8>, sfull: f32) -> Self {
        let mut prefix: Vec<f32> = vfull
            .iter()
            .take(PREFILTER_DIMS)
            .map(|q| f32::from(*q) * sfull)
            .collect();
        l2_normalize(&mut prefix);
        let (v256, s256) = quantize_i8(&prefix);
        Self {
            dim: vfull.len(),
            v256,
            s256,
            vfull,
            sfull,
        }
    }
}

pub fn l2_normalize(values: &mut [f32]) {
    let norm = values.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > 0.0 && norm.is_finite() {
        for value in values.iter_mut() {
            *value /= norm;
        }
    }
}

/// Symmetric int8 quantization with one scale per vector: `value ≈ q * scale`.
pub fn quantize_i8(values: &[f32]) -> (Vec<i8>, f32) {
    let max = values
        .iter()
        .map(|value| value.abs())
        .fold(0.0f32, f32::max)
        .max(1e-12);
    let scale = max / 127.0;
    let quantized = values
        .iter()
        .map(|value| (value / scale).round().clamp(-127.0, 127.0) as i8)
        .collect();
    (quantized, scale)
}

/// Normalize and quantize the full vector to int8 (one scale); the prefilter prefix is derived
/// from that (see [`EncodedVector::from_stored`]).
pub fn encode(values: &[f32]) -> EncodedVector {
    let mut full: Vec<f32> = values
        .iter()
        .map(|v| if v.is_finite() { *v } else { 0.0 })
        .collect();
    l2_normalize(&mut full);
    let (vfull, sfull) = quantize_i8(&full);
    EncodedVector::from_full(vfull, sfull)
}

/// f32 → IEEE 754 binary16 bits (round to nearest even; overflow saturates to infinity).
pub fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x007f_ffff;
    if exp == 0xff {
        // Inf or NaN.
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 0x1f {
        return sign | 0x7c00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let mant = mant | 0x0080_0000;
        let shift = (14 - half_exp) as u32;
        let half_mant = mant >> shift;
        let round_bit = 1u32 << (shift - 1);
        let rounded = if (mant & round_bit) != 0 && ((mant & (3 * round_bit - 1)) != 0) {
            half_mant + 1
        } else {
            half_mant
        };
        return sign | rounded as u16;
    }
    let half = (sign as u32) | ((half_exp as u32) << 10) | (mant >> 13);
    let round_bit = 0x0000_1000u32;
    if (mant & round_bit) != 0 && (mant & (3 * round_bit - 1)) != 0 {
        (half + 1) as u16
    } else {
        half as u16
    }
}

/// IEEE 754 binary16 bits → f32.
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let mant = (bits & 0x03ff) as u32;
    let out = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            // Subnormal: normalize.
            let mut e = 127 - 15 + 1;
            let mut m = mant;
            while m & 0x0400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | ((e as u32) << 23) | ((m & 0x03ff) << 13)
        }
    } else if exp == 0x1f {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(out)
}

fn dot_i8(left: &[i8], right: &[i8]) -> i32 {
    let mut acc = 0i32;
    for (a, b) in left.iter().zip(right.iter()) {
        acc += i32::from(*a) * i32::from(*b);
    }
    acc
}

/// In-memory vector matrix for one embedding model, keyed by chunk row id.
#[derive(Debug, Clone, Default)]
pub struct VectorIndex {
    model_id: String,
    dim: usize,
    pre_dim: usize,
    ids: Vec<i64>,
    pos: HashMap<i64, usize>,
    pre: Vec<i8>,
    pre_scale: Vec<f32>,
    full: Vec<i8>,
    /// Per row: scale ÷ norm of the dequantized vector, so a dot product is a true cosine.
    full_scale: Vec<f32>,
}

fn row_factor(v: &[i8], scale: f32) -> f32 {
    let norm = v
        .iter()
        .map(|q| {
            let x = f32::from(*q) * scale;
            x * x
        })
        .sum::<f32>()
        .sqrt();
    if norm > 0.0 && norm.is_finite() {
        scale / norm
    } else {
        0.0
    }
}

impl VectorIndex {
    pub fn new(model_id: impl Into<String>, dim: usize) -> Self {
        Self {
            model_id: model_id.into(),
            dim,
            pre_dim: dim.min(PREFILTER_DIMS),
            ..Default::default()
        }
    }

    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn contains(&self, chunk_id: i64) -> bool {
        self.pos.contains_key(&chunk_id)
    }

    /// Insert or replace. Vectors of another dimension are refused.
    pub fn upsert(&mut self, chunk_id: i64, vector: &EncodedVector) -> bool {
        if vector.dim != self.dim
            || vector.v256.len() != self.pre_dim
            || vector.vfull.len() != self.dim
        {
            return false;
        }
        let factor = row_factor(&vector.vfull, vector.sfull);
        if let Some(&at) = self.pos.get(&chunk_id) {
            self.pre[at * self.pre_dim..(at + 1) * self.pre_dim].copy_from_slice(&vector.v256);
            self.pre_scale[at] = vector.s256;
            self.full[at * self.dim..(at + 1) * self.dim].copy_from_slice(&vector.vfull);
            self.full_scale[at] = factor;
            return true;
        }
        self.pos.insert(chunk_id, self.ids.len());
        self.ids.push(chunk_id);
        self.pre.extend_from_slice(&vector.v256);
        self.pre_scale.push(vector.s256);
        self.full.extend_from_slice(&vector.vfull);
        self.full_scale.push(factor);
        true
    }

    /// The 256-d prefix of a stored vector, as f32 with unit length (MMR similarity).
    pub fn prefix_vector(&self, chunk_id: i64) -> Option<Vec<f32>> {
        let at = *self.pos.get(&chunk_id)?;
        let row = &self.pre[at * self.pre_dim..(at + 1) * self.pre_dim];
        let mut out: Vec<f32> = row
            .iter()
            .map(|q| f32::from(*q) * self.pre_scale[at])
            .collect();
        l2_normalize(&mut out);
        Some(out)
    }

    /// Remove by swapping the last row into the hole.
    pub fn remove(&mut self, chunk_id: i64) -> bool {
        let Some(at) = self.pos.remove(&chunk_id) else {
            return false;
        };
        let last = self.ids.len() - 1;
        if at != last {
            let moved = self.ids[last];
            self.ids[at] = moved;
            self.pos.insert(moved, at);
            let (pd, d) = (self.pre_dim, self.dim);
            self.pre.copy_within(last * pd..(last + 1) * pd, at * pd);
            self.pre_scale[at] = self.pre_scale[last];
            self.full.copy_within(last * d..(last + 1) * d, at * d);
            self.full_scale[at] = self.full_scale[last];
        }
        self.ids.pop();
        self.pre.truncate(last * self.pre_dim);
        self.pre_scale.pop();
        self.full.truncate(last * self.dim);
        self.full_scale.pop();
        true
    }

    /// Full-precision cosine of a stored vector with `query` (already normalized).
    pub fn cosine(&self, chunk_id: i64, query: &[f32]) -> Option<f32> {
        let at = *self.pos.get(&chunk_id)?;
        Some(self.full_dot(at, query))
    }

    fn full_dot(&self, at: usize, query: &[f32]) -> f32 {
        let row = &self.full[at * self.dim..(at + 1) * self.dim];
        let dot: f32 = row
            .iter()
            .zip(query.iter())
            .map(|(v, q)| f32::from(*v) * q)
            .sum();
        dot * self.full_scale[at]
    }

    /// Top `limit` chunks by cosine. `allowed` restricts candidates (filters). The query is
    /// normalized here; its dimension must match the index.
    pub fn search(
        &self,
        query: &[f32],
        allowed: Option<&HashSet<i64>>,
        limit: usize,
    ) -> Vec<(i64, f32)> {
        if self.is_empty() || query.len() != self.dim || limit == 0 {
            return Vec::new();
        }
        let mut q = query.to_vec();
        l2_normalize(&mut q);
        let mut prefix: Vec<f32> = q.iter().copied().take(self.pre_dim).collect();
        l2_normalize(&mut prefix);
        let (q8, qs) = quantize_i8(&prefix);
        let mut scored: Vec<(usize, f32)> = Vec::with_capacity(self.ids.len().min(4096));
        for (at, id) in self.ids.iter().enumerate() {
            if let Some(set) = allowed {
                if !set.contains(id) {
                    continue;
                }
            }
            let row = &self.pre[at * self.pre_dim..(at + 1) * self.pre_dim];
            let approx = dot_i8(&q8, row) as f32 * qs * self.pre_scale[at];
            scored.push((at, approx));
        }
        let keep = PREFILTER_CANDIDATES.max(limit).min(scored.len());
        if keep < scored.len() {
            scored.select_nth_unstable_by(keep, |a, b| b.1.total_cmp(&a.1));
            scored.truncate(keep);
        }
        let mut exact: Vec<(i64, f32)> = scored
            .into_iter()
            .map(|(at, _)| (self.ids[at], self.full_dot(at, &q)))
            .collect();
        exact.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        exact.truncate(limit);
        exact
    }
}

/// Kept for older callers: brute-force cosine over raw int8 rows.
pub fn dense_ready(store_len: usize) -> bool {
    store_len > 0
}

pub fn cosine_i8(left: &[i8], right: &[i8]) -> f32 {
    if left.is_empty() || left.len() != right.len() {
        return 0.0;
    }
    let dot = dot_i8(left, right);
    let ln = dot_i8(left, left);
    let rn = dot_i8(right, right);
    if ln == 0 || rn == 0 {
        return 0.0;
    }
    (dot as f32) / ((ln as f32).sqrt() * (rn as f32).sqrt())
}

pub fn dense_search(query: &[i8], store: &[(String, Vec<i8>)], limit: usize) -> Vec<DenseHit> {
    let mut hits: Vec<_> = store
        .iter()
        .map(|(public_id, values)| DenseHit {
            public_id: public_id.clone(),
            score: cosine_i8(query, values),
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(dim: usize, hot: &[(usize, f32)]) -> Vec<f32> {
        let mut v = vec![0.0f32; dim];
        for (i, x) in hot {
            v[*i] = *x;
        }
        l2_normalize(&mut v);
        v
    }

    #[test]
    fn f16_round_trips_typical_embedding_values() {
        for value in [
            0.0f32, 1.0, -1.0, 0.5, 0.0312, -0.0007, 0.333_333, 65504.0, 1e-6,
        ] {
            let back = f16_to_f32(f32_to_f16(value));
            let tolerance = value.abs() * 1e-3 + 1e-7;
            assert!((back - value).abs() <= tolerance, "{value} -> {back}");
        }
        assert!(f16_to_f32(f32_to_f16(1e9)).is_infinite());
    }

    #[test]
    fn encode_keeps_cosine_close_to_f32() {
        let a: Vec<f32> = (0..768)
            .map(|i| ((i * 37 % 101) as f32 - 50.0) / 50.0)
            .collect();
        let b: Vec<f32> = (0..768)
            .map(|i| ((i * 53 % 97) as f32 - 48.0) / 48.0)
            .collect();
        let mut an = a.clone();
        let mut bn = b.clone();
        l2_normalize(&mut an);
        l2_normalize(&mut bn);
        let exact: f32 = an.iter().zip(&bn).map(|(x, y)| x * y).sum();
        let mut index = VectorIndex::new("m", 768);
        index.upsert(7, &encode(&b));
        let got = index.cosine(7, &an).unwrap();
        assert!((got - exact).abs() < 1e-2, "{got} vs {exact}");
        let enc = encode(&a);
        assert_eq!(enc.v256.len(), 256);
        assert_eq!(
            enc.stored_bytes().len(),
            768,
            "one byte per dimension is stored"
        );
        let round = EncodedVector::from_stored(768, &enc.stored_bytes(), enc.sfull).unwrap();
        assert_eq!(round, enc);
        assert!(EncodedVector::from_stored(768, &enc.stored_bytes()[..10], enc.sfull).is_none());
        // A vector is (almost exactly) its own nearest neighbour after the round trip.
        let mut self_index = VectorIndex::new("m", 768);
        self_index.upsert(1, &round);
        assert!(self_index.cosine(1, &an).unwrap() > 0.999);
        let prefix = self_index.prefix_vector(1).unwrap();
        assert_eq!(prefix.len(), 256);
        assert!((prefix.iter().map(|v| v * v).sum::<f32>() - 1.0).abs() < 1e-3);
    }

    #[test]
    fn search_ranks_filters_and_removes() {
        let dim = 300;
        let mut index = VectorIndex::new("m", dim);
        index.upsert(1, &encode(&unit(dim, &[(0, 1.0)])));
        index.upsert(2, &encode(&unit(dim, &[(0, 0.7), (1, 0.7)])));
        index.upsert(3, &encode(&unit(dim, &[(1, 1.0)])));
        let query = unit(dim, &[(0, 1.0), (1, 0.1)]);
        let hits = index.search(&query, None, 3);
        assert_eq!(hits.iter().map(|h| h.0).collect::<Vec<_>>(), vec![1, 2, 3]);
        let allowed: HashSet<i64> = [2, 3].into_iter().collect();
        assert_eq!(index.search(&query, Some(&allowed), 1)[0].0, 2);
        assert!(index.remove(1));
        assert!(!index.remove(1));
        assert_eq!(index.len(), 2);
        assert_eq!(index.search(&query, None, 1)[0].0, 2);
        // Replace in place.
        index.upsert(3, &encode(&unit(dim, &[(0, 1.0)])));
        assert_eq!(index.search(&query, None, 1)[0].0, 3);
        // Wrong dimension is refused.
        assert!(!index.upsert(9, &encode(&unit(10, &[(0, 1.0)]))));
        assert!(index.search(&unit(10, &[(0, 1.0)]), None, 1).is_empty());
    }

    #[test]
    fn prefilter_keeps_the_true_best_among_many() {
        fn pseudo(id: u64, dim: usize) -> Vec<f32> {
            let mut state = id
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (0..dim)
                .map(|_| {
                    state = state
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    ((state >> 33) as f32 / (1u64 << 31) as f32) - 0.5
                })
                .collect()
        }
        let dim = 64;
        let mut index = VectorIndex::new("m", dim);
        for id in 0..2000u64 {
            index.upsert(id as i64, &encode(&pseudo(id, dim)));
        }
        let hits = index.search(&pseudo(1234, dim), None, 5);
        assert_eq!(hits[0].0, 1234);
        assert!(hits[0].1 > 0.99);
        assert!(hits[1].1 < 0.9);
    }

    #[test]
    fn legacy_brute_force_still_ranks() {
        assert!(!dense_ready(0));
        let store = vec![
            ("near".into(), vec![120, 10]),
            ("far".into(), vec![-80, 40]),
        ];
        let hits = dense_search(&[127, 0], &store, 1);
        assert_eq!(hits[0].public_id, "near");
    }
}
