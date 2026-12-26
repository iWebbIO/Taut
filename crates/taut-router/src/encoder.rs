use std::fmt;

/// Default feature-hash vector dimension for local zero-token routing.
pub const DEFAULT_VECTOR_DIM: u16 = 128;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;
const SIGN_SEED: u64 = 0x9e37_79b9_7f4a_7c15;

const WEIGHT_WORD_UNIGRAM: f32 = 2.0;
const WEIGHT_WORD_BIGRAM: f32 = 1.5;
const WEIGHT_CHAR_TRIGRAM: f32 = 0.75;

/// Errors returned by the local feature encoder, quantizer, and routing engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouterError {
    /// Encoder or vector dimension was zero.
    ZeroDimension,
    /// Input slice for quantization was empty.
    EmptyVector,
    /// Input slice contained a `NaN` or infinite `f32` value.
    NonFiniteInput,
    /// Two vectors compared for similarity had different dimensions.
    DimensionMismatch { expected: usize, actual: usize },
    /// Configured ambiguity margin was non-finite or outside `[0.0, 1.0]`.
    InvalidAmbiguityMargin,
}

impl fmt::Display for RouterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroDimension => write!(f, "vector dimension must be greater than zero"),
            Self::EmptyVector => write!(f, "cannot quantize an empty vector"),
            Self::NonFiniteInput => write!(f, "vector contains non-finite f32 values"),
            Self::DimensionMismatch { expected, actual } => {
                write!(
                    f,
                    "vector dimension mismatch: expected {expected}, got {actual}"
                )
            }
            Self::InvalidAmbiguityMargin => {
                write!(f, "ambiguity margin must be finite and within [0.0, 1.0]")
            }
        }
    }
}

impl std::error::Error for RouterError {}

/// Symmetric `int8` quantized unit vector compatible with `taut_format::VectorEntry`.
#[derive(Debug, Clone, PartialEq)]
pub struct QuantizedVector {
    /// Positive scale factor mapping `i8` values back into `f32` (`value_f32 ≈ q * scale`).
    pub scale: f32,
    /// Quantized signed 8-bit components in `[-127, 127]`.
    pub values: Vec<i8>,
}

impl QuantizedVector {
    /// Returns the dimension of this quantized vector.
    pub fn dim(&self) -> usize {
        self.values.len()
    }

    /// Reconstructs the approximate floating-point vector (`q as f32 * scale`).
    pub fn dequantize(&self) -> Vec<f32> {
        self.values
            .iter()
            .map(|&q| f32::from(q) * self.scale)
            .collect()
    }

    /// Computes the approximate cosine similarity between two quantized unit vectors
    /// using an integer `i32` dot product followed by scale multiplication.
    pub fn quantized_dot(&self, other: &Self) -> Result<f32, RouterError> {
        quantized_dot_slices(&self.values, self.scale, &other.values, other.scale)
    }
}

/// Computes the approximate cosine similarity between two symmetric `int8` quantized
/// unit vectors represented as raw slices and positive scale factors.
pub fn quantized_dot_slices(
    lhs: &[i8],
    lhs_scale: f32,
    rhs: &[i8],
    rhs_scale: f32,
) -> Result<f32, RouterError> {
    if lhs.len() != rhs.len() {
        return Err(RouterError::DimensionMismatch {
            expected: lhs.len(),
            actual: rhs.len(),
        });
    }
    if !lhs_scale.is_finite() || !rhs_scale.is_finite() {
        return Err(RouterError::NonFiniteInput);
    }
    let acc: i32 = lhs
        .iter()
        .zip(rhs.iter())
        .map(|(&a, &b)| i32::from(a) * i32::from(b))
        .sum();
    Ok((acc as f32 * lhs_scale * rhs_scale).clamp(-1.0, 1.0))
}

/// Zero-dependency, deterministic local text feature encoder.
///
/// Combines signed feature hashing over word unigrams, word bigrams, and
/// word-boundary character 3-grams with L2 normalization and symmetric `int8`
/// quantization. Produces bit-identical vectors across platforms and runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureEncoder {
    dim: u16,
}

impl Default for FeatureEncoder {
    fn default() -> Self {
        Self {
            dim: DEFAULT_VECTOR_DIM,
        }
    }
}

impl FeatureEncoder {
    /// Creates a new deterministic encoder with the given fixed vector dimension.
    pub fn new(dim: u16) -> Result<Self, RouterError> {
        if dim == 0 {
            return Err(RouterError::ZeroDimension);
        }
        Ok(Self { dim })
    }

    /// Returns the configured output vector dimension.
    pub const fn dim(&self) -> u16 {
        self.dim
    }

    /// Encodes arbitrary UTF-8 text into a deterministic L2-normalized `f32` vector.
    ///
    /// Returns an all-zero vector if the text contains no alphanumeric tokens.
    pub fn encode_f32(&self, text: &str) -> Vec<f32> {
        let dim = usize::from(self.dim);
        let mut buf = vec![0.0_f32; dim];
        let tokens = tokenize(text);
        if tokens.is_empty() {
            return buf;
        }

        for word in &tokens {
            accumulate_feature(&mut buf, b"w:", word.as_bytes(), WEIGHT_WORD_UNIGRAM);

            // Word-boundary character trigrams provide typo and morphology resilience.
            let mut bounded = String::with_capacity(word.len() + 2);
            bounded.push('^');
            bounded.push_str(word);
            bounded.push('$');
            let chars: Vec<char> = bounded.chars().collect();
            if chars.len() >= 3 {
                let mut trigram = String::with_capacity(12);
                for win in chars.windows(3) {
                    trigram.clear();
                    trigram.push(win[0]);
                    trigram.push(win[1]);
                    trigram.push(win[2]);
                    accumulate_feature(&mut buf, b"c3:", trigram.as_bytes(), WEIGHT_CHAR_TRIGRAM);
                }
            }
        }

        for pair in tokens.windows(2) {
            let mut bigram = String::with_capacity(pair[0].len() + pair[1].len() + 1);
            bigram.push_str(&pair[0]);
            bigram.push(' ');
            bigram.push_str(&pair[1]);
            accumulate_feature(&mut buf, b"b:", bigram.as_bytes(), WEIGHT_WORD_BIGRAM);
        }

        l2_normalize(&mut buf);
        buf
    }

    /// Encodes arbitrary UTF-8 text directly into a symmetric `int8` quantized unit vector.
    pub fn encode_quantized(&self, text: &str) -> QuantizedVector {
        let dense = self.encode_f32(text);
        quantize_symmetric_i8(&dense).unwrap_or_else(|_| QuantizedVector {
            scale: 1.0 / 127.0,
            values: vec![0; usize::from(self.dim)],
        })
    }
}

/// Quantizes a finite `f32` vector into symmetric `int8` (`[-127, 127]`) with a positive scale.
pub fn quantize_symmetric_i8(vector: &[f32]) -> Result<QuantizedVector, RouterError> {
    if vector.is_empty() {
        return Err(RouterError::EmptyVector);
    }
    let mut max_abs = 0.0_f32;
    for &v in vector {
        if !v.is_finite() {
            return Err(RouterError::NonFiniteInput);
        }
        let a = v.abs();
        if a > max_abs {
            max_abs = a;
        }
    }

    if max_abs == 0.0 {
        return Ok(QuantizedVector {
            scale: 1.0 / 127.0,
            values: vec![0; vector.len()],
        });
    }

    let scale = max_abs / 127.0;
    let inv_scale = 127.0 / max_abs;
    let values = vector
        .iter()
        .map(|&v| (v * inv_scale).round().clamp(-127.0, 127.0) as i8)
        .collect();

    Ok(QuantizedVector { scale, values })
}

/// Computes exact cosine similarity between two equal-length `f32` vectors.
pub fn cosine_similarity_f32(a: &[f32], b: &[f32]) -> Result<f32, RouterError> {
    if a.len() != b.len() {
        return Err(RouterError::DimensionMismatch {
            expected: a.len(),
            actual: b.len(),
        });
    }
    let mut dot = 0.0_f32;
    let mut norm_a = 0.0_f32;
    let mut norm_b = 0.0_f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        if !x.is_finite() || !y.is_finite() {
            return Err(RouterError::NonFiniteInput);
        }
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    let denom = (norm_a * norm_b).sqrt();
    if denom == 0.0 {
        return Ok(0.0);
    }
    Ok((dot / denom).clamp(-1.0, 1.0))
}

fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn fnv1a_64(seed: u64, prefix: &[u8], payload: &[u8]) -> u64 {
    let mut hash = seed;
    for &b in prefix.iter().chain(payload.iter()) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn accumulate_feature(buf: &mut [f32], prefix: &[u8], payload: &[u8], weight: f32) {
    let bucket_hash = fnv1a_64(FNV_OFFSET_BASIS, prefix, payload);
    let sign_hash = fnv1a_64(FNV_OFFSET_BASIS ^ SIGN_SEED, prefix, payload);
    let idx = (bucket_hash as usize) % buf.len();
    let sign = if (sign_hash & 1) == 0 { 1.0 } else { -1.0 };
    buf[idx] += sign * weight;
}

fn l2_normalize(buf: &mut [f32]) {
    let norm_sq: f32 = buf.iter().map(|&v| v * v).sum();
    if norm_sq > 0.0 {
        let inv_norm = norm_sq.sqrt().recip();
        for v in buf.iter_mut() {
            *v *= inv_norm;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_is_deterministic_and_unit_normalized() {
        let enc = FeatureEncoder::default();
        let a = enc.encode_f32("Issue a refund for order 4821");
        let b = enc.encode_f32("Issue a refund for order 4821");
        assert_eq!(a, b);
        assert_eq!(a.len(), usize::from(DEFAULT_VECTOR_DIM));

        let norm = a.iter().map(|&v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5, "expected unit norm, got {norm}");

        let qa = enc.encode_quantized("Issue a refund for order 4821");
        let qb = enc.encode_quantized("Issue a refund for order 4821");
        assert_eq!(qa, qb);
        assert!(qa.scale.is_finite() && qa.scale > 0.0);
        assert_eq!(qa.dim(), usize::from(DEFAULT_VECTOR_DIM));
    }

    #[test]
    fn encoder_separates_related_vs_unrelated_intents_and_handles_morphology() {
        let enc = FeatureEncoder::new(128).unwrap();
        let refund_query = enc.encode_quantized("please refund my damaged order");
        let refund_trigger = enc.encode_quantized("issue refund for damaged order");
        let refund_morph = enc.encode_quantized("refunding orders that arrived damaged");
        let pr_trigger = enc.encode_quantized("open github pull request review diff");

        let sim_same = refund_query.quantized_dot(&refund_trigger).unwrap();
        let sim_morph = refund_query.quantized_dot(&refund_morph).unwrap();
        let sim_unrelated = refund_query.quantized_dot(&pr_trigger).unwrap();

        assert!(
            sim_same > 0.55,
            "expected high similarity for matching intent, got {sim_same}"
        );
        assert!(
            sim_morph > sim_unrelated + 0.15,
            "expected morphological match ({sim_morph}) >> unrelated ({sim_unrelated})"
        );
        assert!(
            sim_same > sim_unrelated + 0.40,
            "expected strong margin between matching ({sim_same}) and unrelated ({sim_unrelated})"
        );
    }

    #[test]
    fn symmetric_int8_quantization_preserves_cosine_similarity() {
        let enc = FeatureEncoder::new(128).unwrap();
        let pairs = [
            (
                "check open pull requests on github",
                "list open github pull requests",
            ),
            (
                "cancel subscription and refund invoice",
                "refund invoice for canceled plan",
            ),
            (
                "check open pull requests on github",
                "reset user password email",
            ),
        ];

        for (lhs, rhs) in pairs {
            let fa = enc.encode_f32(lhs);
            let fb = enc.encode_f32(rhs);
            let exact = cosine_similarity_f32(&fa, &fb).unwrap();

            let qa = quantize_symmetric_i8(&fa).unwrap();
            let qb = quantize_symmetric_i8(&fb).unwrap();
            let approx = qa.quantized_dot(&qb).unwrap();

            assert!(
                (exact - approx).abs() < 0.02,
                "quantized cosine ({approx}) drifted from exact ({exact}) for ({lhs:?}, {rhs:?})"
            );
        }
    }

    #[test]
    fn edge_cases_and_validation_errors_are_handled() {
        assert_eq!(FeatureEncoder::new(0), Err(RouterError::ZeroDimension));
        assert_eq!(quantize_symmetric_i8(&[]), Err(RouterError::EmptyVector));
        assert_eq!(
            quantize_symmetric_i8(&[0.5, f32::NAN]),
            Err(RouterError::NonFiniteInput)
        );
        assert_eq!(
            quantize_symmetric_i8(&[f32::INFINITY, 0.1]),
            Err(RouterError::NonFiniteInput)
        );

        let enc = FeatureEncoder::new(16).unwrap();
        let empty = enc.encode_quantized("   !!! ---   ");
        assert_eq!(empty.values, vec![0; 16]);
        assert!(empty.scale > 0.0);

        let other = FeatureEncoder::new(32).unwrap().encode_quantized("hello");
        assert_eq!(
            empty.quantized_dot(&other),
            Err(RouterError::DimensionMismatch {
                expected: 16,
                actual: 32,
            })
        );
    }
}
