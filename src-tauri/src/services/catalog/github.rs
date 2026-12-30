//! Bounded public GitHub raw SKILL.md header fetcher and frontmatter parser.

use super::CatalogGithubRef;
use crate::services::skill::SkillService;
use serde::Deserialize;
use std::time::Duration;

pub(crate) const GITHUB_RAW_BASE_URL: &str = "https://raw.githubusercontent.com";
const GITHUB_FETCH_TIMEOUT: Duration = Duration::from_secs(7);
const MAX_SKILL_HEADER_BYTES: usize = 16 * 1024;
const RANGE_HEADER_VALUE: &str = "bytes=0-8191";
const MAX_DESCRIPTION_CHARS: usize = 600;

#[derive(Debug, Deserialize)]
struct SkillFrontmatter {
    description: Option<String>,
}

/// Validate a relative skill folder path and reject traversal, absolute paths,
/// URL control characters, or control bytes.
pub(crate) fn validate_skill_folder_path(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return None;
    }
    if trimmed.starts_with('/') || trimmed.contains('\\') || trimmed.contains(':') {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c.is_ascii_control() || "?#%".contains(c))
    {
        return None;
    }
    let relative = trimmed.trim_end_matches('/');
    if relative.is_empty() {
        return None;
    }
    let mut segments = Vec::new();
    for seg in relative.split('/') {
        let seg = seg.trim();
        if seg.is_empty() || seg == "." || seg == ".." {
            return None;
        }
        segments.push(seg.to_string());
    }
    (!segments.is_empty()).then_some(segments)
}

/// Build validated, deduplicated candidate relative paths for `SKILL.md`.
/// Handles direct folder layout as well as common nested `skills/` layouts.
pub(crate) fn candidate_skill_md_paths(segments: &[String]) -> Vec<Vec<String>> {
    let mut candidates = Vec::new();

    let mut direct = segments.to_vec();
    direct.push("SKILL.md".to_string());
    candidates.push(direct);

    let first = segments.first().map(String::as_str);
    let second = segments.get(1).map(String::as_str);

    if first != Some("skills") {
        let mut nested = vec!["skills".to_string()];
        nested.extend(segments.iter().cloned());
        nested.push("SKILL.md".to_string());
        candidates.push(nested);
    }

    if !(first == Some(".agents") && second == Some("skills")) {
        let mut nested = vec![".agents".to_string(), "skills".to_string()];
        nested.extend(segments.iter().cloned());
        nested.push("SKILL.md".to_string());
        candidates.push(nested);
    }

    if !(first == Some(".claude") && second == Some("skills")) {
        let mut nested = vec![".claude".to_string(), "skills".to_string()];
        nested.extend(segments.iter().cloned());
        nested.push("SKILL.md".to_string());
        candidates.push(nested);
    }

    candidates
}

/// Build a safe raw GitHub URL using `url::Url::path_segments_mut`.
pub(crate) fn build_raw_github_url(
    base_url: &str,
    gh: &CatalogGithubRef,
    path_segments: &[String],
) -> Option<String> {
    let owner = gh.owner.trim();
    let repo = gh.repo.trim();
    let raw_branch = gh.branch.as_deref().unwrap_or("").trim();

    SkillService::validate_repo_ref(owner, repo, raw_branch).ok()?;

    let branch = if raw_branch.is_empty() || raw_branch.eq_ignore_ascii_case("HEAD") {
        "HEAD"
    } else {
        raw_branch
    };

    let mut url = url::Url::parse(base_url).ok()?;
    {
        let mut segs = url.path_segments_mut().ok()?;
        segs.push(owner);
        segs.push(repo);
        for branch_seg in branch.split('/') {
            segs.push(branch_seg);
        }
        for seg in path_segments {
            segs.push(seg);
        }
    }
    Some(url.to_string())
}

/// Fetch a bounded header of a public GitHub `SKILL.md` and return its parsed description.
/// Never sends auth tokens or arbitrary user-supplied URLs.
pub(crate) async fn fetch_github_description_with_base(
    base_url: &str,
    gh: &CatalogGithubRef,
) -> Option<String> {
    let folder_segments = validate_skill_folder_path(&gh.path)?;
    let candidates = candidate_skill_md_paths(&folder_segments);

    for candidate in candidates {
        let Some(url) = build_raw_github_url(base_url, gh, &candidate) else {
            return None;
        };
        if let Some(body) = fetch_bounded_text(&url).await {
            if let Some(desc) = parse_frontmatter_description(&body) {
                return Some(desc);
            }
            // File was found (HTTP 200) without a description field; stop probing.
            return None;
        }
    }
    None
}

async fn fetch_bounded_text(url: &str) -> Option<String> {
    let client = crate::proxy::http_client::no_redirect_for_url(url).ok()?;
    let mut resp = client
        .get(url)
        .timeout(GITHUB_FETCH_TIMEOUT)
        .header("accept", "text/plain, text/markdown;q=0.9, */*;q=0.1")
        .header("accept-encoding", "identity")
        .header("range", RANGE_HEADER_VALUE)
        .send()
        .await
        .ok()?;

    let status = resp.status();
    if !(status.is_success() || status == reqwest::StatusCode::PARTIAL_CONTENT) {
        return None;
    }

    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = MAX_SKILL_HEADER_BYTES.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        if chunk.len() > remaining {
            buf.extend_from_slice(&chunk[..remaining]);
            break;
        }
        buf.extend_from_slice(&chunk);
        // Stop early once we have a complete YAML frontmatter block.
        if has_closing_frontmatter(&buf) {
            break;
        }
    }

    let text = String::from_utf8_lossy(&buf).into_owned();
    Some(text)
}

fn has_closing_frontmatter(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return false;
    }
    lines.any(|line| matches!(line.trim(), "---" | "..."))
}

/// Extract `description` from YAML frontmatter of a `SKILL.md` header.
/// Handles BOM, CRLF, `---`/`...` delimiters on their own lines, and falls back
/// to simple line parsing if YAML contains unquoted colons.
pub(crate) fn parse_frontmatter_description(content: &str) -> Option<String> {
    let content = content.trim_start_matches('\u{feff}');
    let mut lines = content.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }

    let mut fm_lines = Vec::new();
    let mut closed = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            closed = true;
            break;
        }
        fm_lines.push(line);
    }
    if !closed && fm_lines.is_empty() {
        return None;
    }

    let fm = fm_lines.join("\n");
    let raw = serde_yaml::from_str::<SkillFrontmatter>(&fm)
        .ok()
        .and_then(|meta| meta.description)
        .or_else(|| fallback_description_line(&fm_lines))?;

    normalize_description(&raw)
}

fn fallback_description_line(lines: &[&str]) -> Option<String> {
    for line in lines {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("description:") {
            let value = rest.trim().trim_matches('"').trim_matches('\'').trim();
            if !value.is_empty() && value != "|" && value != ">" && value != "|-" && value != ">-" {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn normalize_description(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() > MAX_DESCRIPTION_CHARS {
        let mut truncated: String = collapsed.chars().take(MAX_DESCRIPTION_CHARS).collect();
        truncated.push('…');
        Some(truncated)
    } else {
        Some(collapsed)
    }
}
