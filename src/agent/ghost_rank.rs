//! BM25Okapi in-memory scorer .
//!
//! Used to re-rank FTS5 candidates with term-frequency-aware scoring before
//! Reciprocal Rank Fusion (RRF) merges both ranked lists.

/// BM25 parameters: k1=1.5 (term-saturation), b=0.75 (length-normalisation).
const K1: f64 = 1.5;
const B: f64 = 0.75;

/// Tokenise text into lowercase words, stripping non-alphanumeric chars.
/// Works for Latin, Devanagari, and CJK because Unicode alpha includes them.
pub fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect()
}

pub struct Bm25 {
    /// IDF for each term in the corpus vocabulary.
    idf: std::collections::HashMap<String, f64>,
    /// Term frequencies per document.
    tf_per_doc: Vec<std::collections::HashMap<String, f64>>,
}

impl Bm25 {
    /// Build from a slice of document texts.
    pub fn build(docs: &[&str]) -> Self {
        if docs.is_empty() {
            return Self {
                idf: Default::default(),
                tf_per_doc: vec![],
            };
        }
        let n = docs.len() as f64;
        let mut df: std::collections::HashMap<String, usize> = Default::default();
        let mut lengths = Vec::with_capacity(docs.len());
        let mut tfs: Vec<std::collections::HashMap<String, usize>> = Vec::with_capacity(docs.len());

        for doc in docs {
            let tokens = tokenize(doc);
            lengths.push(tokens.len());
            let mut tf: std::collections::HashMap<String, usize> = Default::default();
            for tok in tokens {
                *tf.entry(tok).or_insert(0) += 1;
            }
            for key in tf.keys() {
                *df.entry(key.clone()).or_insert(0) += 1;
            }
            tfs.push(tf);
        }

        let avgdl = lengths.iter().sum::<usize>() as f64 / n;

        // IDF = log((N - df + 0.5) / (df + 0.5) + 1)
        let idf: std::collections::HashMap<String, f64> = df
            .into_iter()
            .map(|(term, df_t)| {
                let score = ((n - df_t as f64 + 0.5) / (df_t as f64 + 0.5) + 1.0).ln();
                (term, score.max(0.0))
            })
            .collect();

        // Normalise TF by doc length for scoring.
        let tf_per_doc: Vec<std::collections::HashMap<String, f64>> = tfs
            .into_iter()
            .zip(lengths.iter())
            .map(|(tf, &len)| {
                let dl = len as f64;
                tf.into_iter()
                    .map(|(term, count)| {
                        let tf_norm = (count as f64 * (K1 + 1.0))
                            / (count as f64 + K1 * (1.0 - B + B * dl / avgdl.max(1.0)));
                        (term, tf_norm)
                    })
                    .collect()
            })
            .collect();

        Self { idf, tf_per_doc }
    }

    /// Score all documents against `query`; returns a vec parallel to the doc slice.
    pub fn score_all(&self, query: &str) -> Vec<f64> {
        if self.tf_per_doc.is_empty() {
            return vec![];
        }
        let q_terms = tokenize(query);
        self.tf_per_doc
            .iter()
            .map(|tf| {
                q_terms
                    .iter()
                    .map(|t| {
                        let idf = self.idf.get(t).copied().unwrap_or(0.0);
                        let tf_val = tf.get(t).copied().unwrap_or(0.0);
                        idf * tf_val
                    })
                    .sum()
            })
            .collect()
    }
}

/// Reciprocal Rank Fusion (k=60).  Input: two rank vectors (0-based index = rank).
/// Returns fused scores indexed by document position.
pub fn rrf_fuse(rank_a: &[usize], rank_b: &[usize], n_docs: usize) -> Vec<f64> {
    const K: f64 = 60.0;
    let mut scores = vec![0.0f64; n_docs];
    for (rank, &doc_idx) in rank_a.iter().enumerate() {
        if doc_idx < n_docs {
            scores[doc_idx] += 1.0 / (K + rank as f64 + 1.0);
        }
    }
    for (rank, &doc_idx) in rank_b.iter().enumerate() {
        if doc_idx < n_docs {
            scores[doc_idx] += 1.0 / (K + rank as f64 + 1.0);
        }
    }
    scores
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_relevant_higher() {
        let docs = [
            "the cat sat on the mat",
            "dogs are great pets",
            "cats and dogs are common pets",
        ];
        let bm25 = Bm25::build(&docs);
        let scores = bm25.score_all("cat");
        // doc[0] has "cat", doc[2] has "cats" — both should beat doc[1]
        assert!(scores[0] > scores[1]);
    }

    #[test]
    fn rrf_combines_ranks() {
        let rank_a = vec![0usize, 2, 1];
        let rank_b = vec![2usize, 0, 1];
        let fused = rrf_fuse(&rank_a, &rank_b, 3);
        // doc 0: rank 0 in A, rank 1 in B => higher than doc 1 (rank 2 in A, rank 2 in B)
        assert!(fused[0] > fused[1]);
    }
}
