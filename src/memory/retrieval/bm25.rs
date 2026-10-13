//! BM25 关键词检索
//!
//! 使用 char 2-gram 分词 + BM25 评分公式

use std::collections::HashMap;

/// BM25 参数
const K1: f64 = 1.5;
const B: f64 = 0.75;

/// BM25 检索结果
pub(crate) struct Bm25Result {
    pub id: String,
    pub score: f64,
}

/// BM25 搜索
pub(crate) fn search(
    query: &str,
    documents: &[(String, String)], // (id, content)
    top_k: usize,
) -> Vec<Bm25Result> {
    if documents.is_empty() || query.is_empty() {
        return Vec::new();
    }

    let query_tokens = tokenize(query);
    if query_tokens.is_empty() {
        return Vec::new();
    }

    // 每个文档只分词一次：平均长度、IDF 和 TF 计算全部复用结果。
    // 旧实现为这三个阶段分别分词，在记忆条目较多时会反复分配字符串。
    let tokenized: Vec<(&String, Vec<String>)> = documents
        .iter()
        .map(|(id, content)| (id, tokenize(content)))
        .collect();

    // 计算文档平均长度
    let total_len: usize = tokenized.iter().map(|(_, tokens)| tokens.len()).sum();
    let avg_len = total_len as f64 / documents.len() as f64;

    // 计算 IDF
    let n = documents.len() as f64;
    let mut df: HashMap<&str, usize> = HashMap::new();
    for (_, tokens) in &tokenized {
        let unique_tokens: std::collections::HashSet<&str> =
            tokens.iter().map(String::as_str).collect();
        for token in unique_tokens {
            *df.entry(token).or_insert(0) += 1;
        }
    }

    let idf: HashMap<&str, f64> = query_tokens
        .iter()
        .map(|token| {
            let d = df.get(token.as_str()).copied().unwrap_or(0) as f64;
            let idf_val = ((n - d + 0.5) / (d + 0.5) + 1.0).ln();
            (token.as_str(), idf_val)
        })
        .collect();

    // 计算每个文档的 BM25 分数
    let mut results: Vec<Bm25Result> = documents
        .iter()
        .zip(&tokenized)
        .map(|((id, _), (_, doc_tokens))| {
            let doc_len = doc_tokens.len() as f64;

            // 计算每个查询词的 TF
            let mut tf: HashMap<&str, usize> = HashMap::new();
            for token in doc_tokens {
                *tf.entry(token.as_str()).or_insert(0) += 1;
            }

            let mut score = 0.0;
            for qtoken in &query_tokens {
                let tf_val = tf.get(qtoken.as_str()).copied().unwrap_or(0) as f64;
                if tf_val > 0.0 {
                    let idf_val = idf.get(qtoken.as_str()).copied().unwrap_or(0.0);
                    let tf_norm =
                        (tf_val * (K1 + 1.0)) / (tf_val + K1 * (1.0 - B + B * doc_len / avg_len));
                    score += idf_val * tf_norm;
                }
            }

            Bm25Result {
                id: id.clone(),
                score,
            }
        })
        .filter(|r| r.score > 0.0)
        .collect();

    results.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    results.truncate(top_k);
    results
}

/// char 2-gram 分词
fn tokenize(text: &str) -> Vec<String> {
    let compact: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect();

    if compact.chars().count() < 2 {
        return vec![compact];
    }

    let chars: Vec<char> = compact.chars().collect();
    (0..chars.len() - 1)
        .map(|i| format!("{}{}", chars[i], chars[i + 1]))
        .collect()
}
