//! YAML frontmatter parsing, cross-agent adaptation, SKILL.md rendering,
//! hashing, and safe filename/path confinement helpers for sub-agents.

use crate::app_config::AppType;
use crate::error::AppError;
use serde_yaml::{Mapping, Value as YamlValue};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Maximum allowed size of a single sub-agent markdown file (1 MiB).
pub const MAX_AGENT_FILE_BYTES: u64 = 1024 * 1024;

/// Maximum allowed length of a canonical agent filename (including `.md`).
pub const MAX_AGENT_FILENAME_LEN: usize = 128;

/// Keys known to be host-specific / incompatible when synced across different
/// native agent runtimes (e.g. Claude `model: sonnet`, `tools: Read, Bash`).
const INCOMPATIBLE_NATIVE_KEYS: [&str; 6] = [
    "model",
    "tools",
    "disallowedTools",
    "disallowed_tools",
    "permissionMode",
    "permission_mode",
];

const WINDOWS_RESERVED_STEMS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedAgentFrontmatter {
    pub name: Option<String>,
    pub description: String,
    pub has_frontmatter: bool,
    pub body: String,
}

/// Split optional leading YAML frontmatter (`---\n...\n---`) from markdown body.
/// Handles UTF-8 BOM, CRLF/LF line endings, and horizontal rules in the body.
pub fn split_frontmatter(markdown: &str) -> (Option<&str>, &str) {
    let text = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    let after_open = if let Some(rest) = text.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = text.strip_prefix("---\n") {
        rest
    } else {
        return (None, text);
    };

    let mut offset = 0usize;
    for segment in after_open.split_inclusive('\n') {
        let line_no_nl = segment
            .strip_suffix("\r\n")
            .or_else(|| segment.strip_suffix('\n'))
            .unwrap_or(segment);
        if line_no_nl == "---" {
            let yaml = &after_open[..offset];
            let body = &after_open[offset + segment.len()..];
            return (Some(yaml), body);
        }
        offset += segment.len();
    }

    // Check trailing `---` without terminating newline (degenerate empty body).
    if &after_open[offset..] == "---" {
        return (Some(&after_open[..offset]), "");
    }

    (None, text)
}

fn yaml_scalar_to_string(value: &YamlValue) -> Option<String> {
    match value {
        YamlValue::String(s) => {
            let trimmed = s.trim_end_matches(&['\r', '\n'][..]).trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        YamlValue::Number(n) => Some(n.to_string()),
        YamlValue::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn get_mapping_string(mapping: &Mapping, key: &str) -> Option<String> {
    mapping
        .get(YamlValue::String(key.to_string()))
        .and_then(yaml_scalar_to_string)
}

/// Parse `name`, `description` (including YAML multiline blocks), and body.
pub fn parse_agent_frontmatter(markdown: &str) -> ParsedAgentFrontmatter {
    let (yaml_opt, body) = split_frontmatter(markdown);
    let Some(yaml_raw) = yaml_opt else {
        return ParsedAgentFrontmatter {
            name: None,
            description: String::new(),
            has_frontmatter: false,
            body: body.to_string(),
        };
    };

    let parsed = serde_yaml::from_str::<Mapping>(yaml_raw).ok();
    let (name, description, has_frontmatter) = match parsed {
        Some(map) => (
            get_mapping_string(&map, "name"),
            get_mapping_string(&map, "description").unwrap_or_default(),
            true,
        ),
        None => (None, String::new(), false),
    };

    ParsedAgentFrontmatter {
        name,
        description,
        has_frontmatter,
        body: body.to_string(),
    }
}

/// Adapt sub-agent markdown for a native target app while leaving the SSOT
/// source untouched.
///
/// Claude Code supports the full frontmatter superset (`model`, `tools`, etc.).
/// For other native hosts, strips incompatible host-specific keys so loading
/// the sub-agent cannot fail due to mismatched model aliases or tool schemas.
pub fn adapt_markdown_for_target(markdown: &str, app: &AppType) -> String {
    if matches!(app, AppType::Claude) {
        return markdown.to_string();
    }
    let (Some(yaml_raw), body) = split_frontmatter(markdown) else {
        return markdown.to_string();
    };
    let Ok(mut map) = serde_yaml::from_str::<Mapping>(yaml_raw) else {
        return markdown.to_string();
    };

    let mut changed = false;
    for key in INCOMPATIBLE_NATIVE_KEYS {
        if map.remove(YamlValue::String(key.to_string())).is_some() {
            changed = true;
        }
    }

    if !changed {
        return markdown.to_string();
    }

    if map.is_empty() {
        return body.to_string();
    }

    match serde_yaml::to_string(&map) {
        Ok(serialized) => {
            let trimmed = serialized
                .strip_prefix("---\n")
                .unwrap_or(&serialized)
                .trim_end_matches('\n');
            if body.is_empty() {
                format!("---\n{trimmed}\n---\n")
            } else {
                format!("---\n{trimmed}\n---\n{body}")
            }
        }
        Err(_) => markdown.to_string(),
    }
}

/// Render a valid `SKILL.md` for exporting a sub-agent to an app as a skill.
pub fn render_skill_markdown(markdown: &str, name: &str, description: &str) -> String {
    let (_, body) = split_frontmatter(markdown);
    let mut map = Mapping::new();
    map.insert(
        YamlValue::String("name".to_string()),
        YamlValue::String(name.trim().to_string()),
    );
    map.insert(
        YamlValue::String("description".to_string()),
        YamlValue::String(description.trim().to_string()),
    );
    let yaml = serde_yaml::to_string(&map).unwrap_or_else(|_| {
        format!(
            "name: {}\ndescription: {}\n",
            name.trim(),
            description.trim()
        )
    });
    let trimmed = yaml
        .strip_prefix("---\n")
        .unwrap_or(&yaml)
        .trim_end_matches('\n');
    let body_clean = body.trim_start_matches(&['\r', '\n'][..]);
    if body_clean.is_empty() {
        format!("---\n{trimmed}\n---\n")
    } else {
        format!("---\n{trimmed}\n---\n\n{body_clean}")
    }
}

/// Compute lowercase hex SHA-256 of exact bytes (used for revisions & target integrity).
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Compute SHA-256 over line-ending-normalized text for cross-OS exact dedup.
pub fn normalized_content_hash(markdown: &str) -> String {
    let normalized = markdown
        .strip_prefix('\u{feff}')
        .unwrap_or(markdown)
        .replace("\r\n", "\n");
    let trimmed = normalized.trim_end_matches('\n');
    sha256_hex(trimmed.as_bytes())
}

/// Convert arbitrary text into a safe lowercase ASCII slug.
pub fn safe_slug(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_len));
    let mut prev_dash = false;
    for ch in raw.chars() {
        if out.len() >= max_len {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '_' {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        "agent".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Strip `.agent.md` or `.md` suffix to obtain a clean stem for slugging.
pub fn agent_file_stem(file_name: &str) -> &str {
    file_name
        .strip_suffix(".agent.md")
        .or_else(|| file_name.strip_suffix(".md"))
        .or_else(|| file_name.strip_suffix(".MD"))
        .unwrap_or(file_name)
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem);
    WINDOWS_RESERVED_STEMS
        .iter()
        .any(|reserved| base.eq_ignore_ascii_case(reserved))
}

/// Validate a single-segment `.md` filename, rejecting traversal, separators,
/// hidden dotfiles, control chars, and Windows reserved device names.
pub fn validate_agent_filename(file_name: &str) -> Result<String, AppError> {
    let trimmed = file_name.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_AGENT_FILENAME_LEN {
        return Err(AppError::InvalidInput(format!(
            "Invalid agent file name: {file_name}"
        )));
    }
    if trimmed.starts_with('.') || trimmed.contains("..") || trimmed == "." {
        return Err(AppError::InvalidInput(format!(
            "Invalid agent file name: {file_name}"
        )));
    }
    if trimmed.chars().any(|c| {
        c.is_ascii_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err(AppError::InvalidInput(format!(
            "Invalid characters in agent file name: {file_name}"
        )));
    }
    if !trimmed.to_ascii_lowercase().ends_with(".md") {
        return Err(AppError::InvalidInput(format!(
            "Agent file name must end with .md: {file_name}"
        )));
    }
    let stem = agent_file_stem(trimmed);
    if stem.is_empty()
        || stem.ends_with(' ')
        || stem.ends_with('.')
        || is_windows_reserved_stem(stem)
    {
        return Err(AppError::InvalidInput(format!(
            "Reserved or empty agent file name: {file_name}"
        )));
    }
    Ok(trimmed.to_string())
}

/// Validate a single-segment skill directory name used for `asSkill` export.
pub fn validate_skill_slug(slug: &str) -> Result<String, AppError> {
    let trimmed = slug.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return Err(AppError::InvalidInput(format!(
            "Invalid skill directory name: {slug}"
        )));
    }
    if trimmed.starts_with('.') || trimmed.contains("..") {
        return Err(AppError::InvalidInput(format!(
            "Invalid skill directory name: {slug}"
        )));
    }
    if trimmed
        .chars()
        .any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
    {
        return Err(AppError::InvalidInput(format!(
            "Invalid characters in skill directory name: {slug}"
        )));
    }
    if is_windows_reserved_stem(trimmed) {
        return Err(AppError::InvalidInput(format!(
            "Reserved skill directory name: {slug}"
        )));
    }
    Ok(trimmed.to_string())
}

/// Validate a path lies strictly inside `root` without crossing symlinks.
/// Works for both existing files and not-yet-created direct children of `root`.
pub fn ensure_confined_child(
    root: &Path,
    child_name: &str,
) -> Result<std::path::PathBuf, AppError> {
    let valid_name = validate_agent_filename(child_name)?;
    let root_meta = std::fs::symlink_metadata(root).map_err(|e| AppError::io(root, e))?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "Agent root must be a real directory: {}",
            root.display()
        )));
    }
    let canon_root = root.canonicalize().map_err(|e| AppError::io(root, e))?;
    let target = root.join(&valid_name);
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            return Err(AppError::InvalidInput(format!(
                "Refusing symlink target: {}",
                target.display()
            )));
        }
        let canon_target = target
            .canonicalize()
            .map_err(|e| AppError::io(&target, e))?;
        if !canon_target.starts_with(&canon_root) {
            return Err(AppError::InvalidInput(format!(
                "Target escapes root directory: {}",
                target.display()
            )));
        }
    }
    Ok(target)
}

/// Validate an existing file path stays inside `root` and is not a symlink.
pub fn is_confined_regular_file(root: &Path, path: &Path) -> bool {
    let Ok(root_meta) = std::fs::symlink_metadata(root) else {
        return false;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return false;
    }
    let Ok(canon_root) = root.canonicalize() else {
        return false;
    };
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    let Ok(canon_target) = path.canonicalize() else {
        return false;
    };
    canon_target.starts_with(&canon_root)
}

/// Build a canonical `.md` filename from frontmatter `name`, avoiding collisions
/// against `taken` (case-insensitive set of existing filenames).
pub fn choose_unique_filename(
    preferred_stem: &str,
    disambiguator: &str,
    taken_lower: &std::collections::HashSet<String>,
) -> String {
    let base_slug = safe_slug(preferred_stem, 72);
    let candidate = format!("{base_slug}.md");
    if !taken_lower.contains(&candidate.to_ascii_lowercase())
        && validate_agent_filename(&candidate).is_ok()
    {
        return candidate;
    }
    let disamb = safe_slug(disambiguator, 32);
    let with_disamb = format!("{disamb}--{base_slug}.md");
    if with_disamb.len() <= MAX_AGENT_FILENAME_LEN
        && !taken_lower.contains(&with_disamb.to_ascii_lowercase())
        && validate_agent_filename(&with_disamb).is_ok()
    {
        return with_disamb;
    }
    for idx in 2..10_000 {
        let numbered = format!("{base_slug}-{idx}.md");
        if numbered.len() <= MAX_AGENT_FILENAME_LEN
            && !taken_lower.contains(&numbered.to_ascii_lowercase())
            && validate_agent_filename(&numbered).is_ok()
        {
            return numbered;
        }
    }
    format!("agent-{}.md", &sha256_hex(preferred_stem.as_bytes())[..12])
}
