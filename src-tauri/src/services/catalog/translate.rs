//! Google Translate free endpoint client with bounded batching, concurrency,
//! global proxy support, timeouts, and per-entry fallback.

use futures::stream::{self, StreamExt};
use std::collections::HashMap;
use std::time::Duration;

pub(crate) const GOOGLE_TRANSLATE_BASE_URL: &str =
    "https://translate.googleapis.com/translate_a/single";
const TRANSLATE_TIMEOUT: Duration = Duration::from_secs(8);
const TRANSLATE_BATCH_SIZE: usize = 8;
const TRANSLATE_BATCH_MAX_CHARS: usize = 1600;
const TRANSLATE_MAX_CONCURRENCY: usize = 4;

/// Translate unique `(source_hash, original_text)` pairs to Vietnamese (`vi`).
/// Entries that fail are omitted rather than failing the whole batch.
pub(crate) async fn translate_batch_with_base(
    base_url: &str,
    items: &[(String, String)],
) -> HashMap<String, String> {
    if items.is_empty() {
        return HashMap::new();
    }

    let batches = chunk_batches(items);
    let results: Vec<Vec<(String, String)>> = stream::iter(batches)
        .map(|batch| {
            let base = base_url.to_string();
            async move { translate_chunk_with_fallback(&base, batch).await }
        })
        .buffer_unordered(TRANSLATE_MAX_CONCURRENCY)
        .collect()
        .await;

    let mut map = HashMap::new();
    for entries in results {
        for (hash, vi) in entries {
            map.insert(hash, vi);
        }
    }
    map
}

fn chunk_batches(items: &[(String, String)]) -> Vec<Vec<(String, String)>> {
    let mut batches = Vec::new();
    let mut current = Vec::new();
    let mut current_chars = 0usize;

    for (hash, text) in items {
        let single_line = to_single_line(text);
        if single_line.is_empty() {
            continue;
        }
        let len = single_line.chars().count();
        if !current.is_empty()
            && (current.len() >= TRANSLATE_BATCH_SIZE
                || current_chars + len + 1 > TRANSLATE_BATCH_MAX_CHARS)
        {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        current_chars += len + 1;
        current.push((hash.clone(), single_line));
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

fn to_single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn translate_chunk_with_fallback(
    base_url: &str,
    batch: Vec<(String, String)>,
) -> Vec<(String, String)> {
    if batch.len() == 1 {
        let (hash, text) = &batch[0];
        return match translate_single(base_url, text).await {
            Some(vi) => vec![(hash.clone(), vi)],
            None => Vec::new(),
        };
    }

    let joined = batch
        .iter()
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    if let Some(translated) = translate_single(base_url, &joined).await {
        let lines: Vec<&str> = translated.split('\n').map(str::trim).collect();
        if lines.len() == batch.len() && lines.iter().all(|l| !l.is_empty()) {
            return batch
                .into_iter()
                .zip(lines)
                .map(|((hash, _), line)| (hash, line.to_string()))
                .collect();
        }
    }

    // Per-entry fallback when batch alignment fails or the combined request errors.
    let mut resolved = Vec::new();
    for (hash, text) in batch {
        if let Some(vi) = translate_single(base_url, &text).await {
            resolved.push((hash, vi));
        }
    }
    resolved
}

pub(crate) async fn translate_single(base_url: &str, text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    let url = url::Url::parse_with_params(
        base_url,
        &[
            ("client", "gtx"),
            ("sl", "auto"),
            ("tl", "vi"),
            ("dt", "t"),
            ("q", trimmed),
        ],
    )
    .ok()?;

    let client = crate::proxy::http_client::get_for_url(url.as_str());
    let resp = client
        .get(url)
        .timeout(TRANSLATE_TIMEOUT)
        .header("accept", "application/json")
        .header("accept-encoding", "identity")
        .send()
        .await
        .ok()?;

    if !resp.status().is_success() {
        return None;
    }

    let json: serde_json::Value = resp.json().await.ok()?;
    parse_google_translate_response(&json)
}

/// Parse Google Translate `translate_a/single` JSON array into a single string.
pub(crate) fn parse_google_translate_response(json: &serde_json::Value) -> Option<String> {
    let segments = json.get(0)?.as_array()?;
    let mut out = String::new();
    for seg in segments {
        if let Some(part) = seg.get(0).and_then(|v| v.as_str()) {
            out.push_str(part);
        }
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}
