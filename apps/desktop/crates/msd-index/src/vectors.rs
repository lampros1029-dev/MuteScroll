//! In-memory int8 vectors for hybrid search. EmbeddingGemma-2 fills these when
//! the model is on disk. Until then a local hash encoder keeps hybrid search
//! testable. Keyword search does not need vectors.

pub const EMBED_PROMPT_V: u32 = 1;
pub const EMBED_DIMS: usize = 768;
pub const EMBED_PREFILTER_DIMS: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub struct QuantizedEmbedding {
    pub v768: Vec<i8>,
    pub s768: f32,
    pub v256: Vec<i8>,
    pub s256: f32,
}

pub fn document_prompt(title: Option<&str>, text: &str) -> String {
    format!("title: {} | text: {text}", title.unwrap_or("none"))
}

pub fn query_prompt(query: &str) -> String {
    format!("task: search result | query: {query}")
}

pub fn l2_normalize(values: &mut [f32]) {
    let norm = values.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > 0.0 {
        for value in values.iter_mut() {
            *value /= norm;
        }
    }
}

pub fn matryoshka_256(values: &[f32]) -> Vec<f32> {
    let mut cut: Vec<f32> = values.iter().copied().take(EMBED_PREFILTER_DIMS).collect();
    l2_normalize(&mut cut);
    cut
}

pub fn quantize_scaled(values: &[f32]) -> (Vec<i8>, f32) {
    let max = values
        .iter()
        .map(|value| value.abs())
        .fold(0.0f32, f32::max)
        .max(1e-6);
    let scale = max / 127.0;
    let quantized = values
        .iter()
        .map(|value| (value / scale).round().clamp(-127.0, 127.0) as i8)
        .collect();
    (quantized, scale)
}

/// IEEE 754 binary16 bits → f32 (schema v2 stored full vectors as f16; the v3 migration reads
/// them once to convert to int8).
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits & 0x8000) as u32) << 16;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let mant = (bits & 0x03ff) as u32;
    let out = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut e: i32 = 127 - 15 + 1;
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

/// Deterministic stand-in encoder used until EmbeddingGemma-2 is on disk.
pub fn hash_embed(text: &str) -> Vec<f32> {
    let mut values = vec![0.0f32; EMBED_DIMS];
    for token in text.split_whitespace() {
        let mut hash = 0xcbf29ce484222325u64;
        for byte in token.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        let index = (hash as usize) % EMBED_DIMS;
        let sign = if hash & 1 == 0 { 1.0 } else { -1.0 };
        values[index] += sign;
    }
    l2_normalize(&mut values);
    values
}

pub fn encode_text(text: &str) -> QuantizedEmbedding {
    let full = hash_embed(text);
    let short = matryoshka_256(&full);
    let (v768, s768) = quantize_scaled(&full);
    let (v256, s256) = quantize_scaled(&short);
    QuantizedEmbedding {
        v768,
        s768,
        v256,
        s256,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Int8Vector {
    pub public_id: String,
    pub values: Vec<i8>,
}

pub fn vectors_ready(store: &[Int8Vector]) -> bool {
    !store.is_empty()
}

pub fn quantize_unit(values: &[f32]) -> Vec<i8> {
    values
        .iter()
        .map(|value| {
            let scaled = (value.clamp(-1.0, 1.0) * 127.0).round();
            scaled as i8
        })
        .collect()
}

pub fn cosine_i8(left: &[i8], right: &[i8]) -> f32 {
    if left.is_empty() || left.len() != right.len() {
        return 0.0;
    }
    let mut dot = 0i32;
    let mut left_norm = 0i32;
    let mut right_norm = 0i32;
    for (a, b) in left.iter().zip(right.iter()) {
        let a = i32::from(*a);
        let b = i32::from(*b);
        dot += a * b;
        left_norm += a * a;
        right_norm += b * b;
    }
    if left_norm == 0 || right_norm == 0 {
        return 0.0;
    }
    (dot as f32) / ((left_norm as f32).sqrt() * (right_norm as f32).sqrt())
}

pub fn brute_force<'a>(
    query: &[i8],
    store: &'a [Int8Vector],
    limit: usize,
) -> Vec<(&'a Int8Vector, f32)> {
    let mut scored: Vec<_> = store
        .iter()
        .map(|item| (item, cosine_i8(query, &item.values)))
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(limit);
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_vectors_score_near_one() {
        let values = quantize_unit(&[0.2, 0.4, 0.4]);
        assert!(cosine_i8(&values, &values) > 0.99);
        let store = vec![
            Int8Vector {
                public_id: "a".into(),
                values: values.clone(),
            },
            Int8Vector {
                public_id: "b".into(),
                values: quantize_unit(&[-0.4, 0.1, 0.0]),
            },
        ];
        let hits = brute_force(&values, &store, 1);
        assert_eq!(hits[0].0.public_id, "a");
        assert!(vectors_ready(&store));
    }

    #[test]
    fn prompts_and_hash_encoder_are_stable() {
        assert_eq!(
            document_prompt(Some("Talk"), "hello"),
            "title: Talk | text: hello"
        );
        assert_eq!(
            query_prompt("pricing"),
            "task: search result | query: pricing"
        );
        let encoded = encode_text(&document_prompt(None, "kept the words"));
        assert_eq!(encoded.v768.len(), EMBED_DIMS);
        assert_eq!(encoded.v256.len(), EMBED_PREFILTER_DIMS);
        assert_eq!(EMBED_PROMPT_V, 1);
    }
}
