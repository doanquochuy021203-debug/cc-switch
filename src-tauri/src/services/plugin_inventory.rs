//! Read-only inventory of installed host plugins for cross-feature reuse.
//!
//! Used by both B01 (plugin skill extraction/sync) and D01 (sub-agents).
//! Delegates strictly to `services::plugin_manager`'s read-only listing APIs,
//! never modifies plugin caches, and never acquires database locks.
//!
//! For hosts whose CLI omits `install_path` (e.g. Codex `plugin list --json`,
//! MCode `plugin list --json`), resolves strictly confined fallback paths under
//! the host's configured `plugins/` root using exact plugin identity/version
//! matching without symlinks or whole-disk scanning.

use crate::app_config::AppType;
use crate::services::plugin_manager::{self, PluginApp, PluginEntry, CLI_NOT_INSTALLED};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// All host apps supported by `services::plugin_manager`.
pub const ALL_PLUGIN_APPS: [PluginApp; 7] = [
    PluginApp::Claude,
    PluginApp::Codex,
    PluginApp::Grok,
    PluginApp::Mcode,
    PluginApp::Openclaw,
    PluginApp::Pi,
    PluginApp::Agy,
];

const MAX_VERSION_CHILDREN: usize = 64;
const MANIFEST_DIRS: [&str; 6] = [
    "",
    ".codex-plugin",
    ".mcode-plugin",
    ".minimax-plugin",
    ".claude-plugin",
    ".cursor-plugin",
];

/// Read-only origin record for an installed plugin across supported hosts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginOriginRecord {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Canonical app id matching TypeScript `AppId` and `PluginApp` serde.
    pub app: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<String>,
}

/// Result of scanning installed plugins across supported hosts.
///
/// `ok_apps` lists the canonical app ids whose plugin inventory returned `Ok`
/// authoritatively. Callers MUST only reconcile/remove stale origin records for
/// apps present in `ok_apps`, so transient CLI errors never cause destructive
/// assumptions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginInventorySnapshot {
    pub plugins: Vec<PluginOriginRecord>,
    pub ok_apps: HashSet<String>,
    pub warnings: Vec<String>,
}

/// Canonical app id string matching frontend `AppId` and `PluginApp` serde.
pub fn plugin_app_id(app: PluginApp) -> &'static str {
    match app {
        PluginApp::Claude => "claude",
        PluginApp::Codex => "codex",
        PluginApp::Grok => "grokbuild",
        PluginApp::Mcode => "mcode",
        PluginApp::Openclaw => "openclaw",
        PluginApp::Pi => "pi",
        PluginApp::Agy => "agy",
    }
}

/// Convert a `PluginApp` to its corresponding `AppType`.
pub fn plugin_app_to_app_type(app: PluginApp) -> AppType {
    match app {
        PluginApp::Claude => AppType::Claude,
        PluginApp::Codex => AppType::Codex,
        PluginApp::Grok => AppType::GrokBuild,
        PluginApp::Mcode => AppType::Mcode,
        PluginApp::Openclaw => AppType::OpenClaw,
        PluginApp::Pi => AppType::Pi,
        PluginApp::Agy => AppType::Agy,
    }
}

/// Map an `AppType` to `PluginApp` if that host supports plugins.
pub fn app_type_to_plugin_app(app: &AppType) -> Option<PluginApp> {
    match app {
        AppType::Claude => Some(PluginApp::Claude),
        AppType::Codex => Some(PluginApp::Codex),
        AppType::GrokBuild => Some(PluginApp::Grok),
        AppType::Mcode => Some(PluginApp::Mcode),
        AppType::OpenClaw => Some(PluginApp::Openclaw),
        AppType::Pi => Some(PluginApp::Pi),
        AppType::Agy => Some(PluginApp::Agy),
        _ => None,
    }
}

/// Parse a canonical app id string back into a `PluginApp`.
pub fn plugin_app_from_id(id: &str) -> Option<PluginApp> {
    match id {
        "claude" => Some(PluginApp::Claude),
        "codex" => Some(PluginApp::Codex),
        "grokbuild" => Some(PluginApp::Grok),
        "mcode" => Some(PluginApp::Mcode),
        "openclaw" => Some(PluginApp::Openclaw),
        "pi" => Some(PluginApp::Pi),
        "agy" => Some(PluginApp::Agy),
        _ => None,
    }
}

/// Build a `PluginOriginRecord` from a `plugin_manager::PluginEntry`.
pub fn record_from_entry(app: PluginApp, entry: PluginEntry) -> PluginOriginRecord {
    PluginOriginRecord {
        id: entry.id,
        name: entry.name,
        version: entry.version,
        app: plugin_app_id(app).to_string(),
        enabled: entry.enabled,
        install_path: entry.install_path,
    }
}

/// Collect installed plugins for a single host app via `plugin_manager::list_installed`.
pub fn list_installed_plugins_for_app(app: PluginApp) -> Result<Vec<PluginOriginRecord>, String> {
    let entries = plugin_manager::list_installed(app)?;
    Ok(entries
        .into_iter()
        .filter(|entry| entry.installed)
        .map(|entry| record_from_entry(app, entry))
        .collect())
}

/// Collect installed plugins across all CC Switch-enabled plugin hosts.
///
/// Missing CLIs (`PLUGIN_CLI_NOT_INSTALLED`) are skipped quietly without
/// marking the app authoritative. Unexpected errors are recorded in `warnings`
/// and never abort the remaining hosts.
pub fn collect_installed_plugins() -> PluginInventorySnapshot {
    let enabled_apps: Vec<PluginApp> = ALL_PLUGIN_APPS
        .iter()
        .copied()
        .filter(|app| crate::scope::app_enabled(&plugin_app_to_app_type(*app)))
        .collect();

    let results: Vec<(PluginApp, Result<Vec<PluginOriginRecord>, String>)> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = enabled_apps
                .iter()
                .map(|&app| scope.spawn(move || (app, list_installed_plugins_for_app(app))))
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .collect()
        });

    let mut snapshot = PluginInventorySnapshot::default();
    for (app, result) in results {
        let app_id = plugin_app_id(app);
        match result {
            Ok(records) => {
                snapshot.ok_apps.insert(app_id.to_string());
                snapshot.plugins.extend(records);
            }
            Err(err) if err == CLI_NOT_INSTALLED => {
                log::debug!("Plugin inventory: CLI not installed for {app_id}, skipping");
            }
            Err(err) => {
                let msg = format!("Plugin inventory failed for {app_id}: {err}");
                log::warn!("{msg}");
                snapshot.warnings.push(msg);
            }
        }
    }
    snapshot
}

// ───────────────────── Safe confined cache resolution ─────────────────────

pub(crate) fn compare_version_labels(a: &str, b: &str) -> Ordering {
    fn split_pre(s: &str) -> (&str, Option<&str>) {
        let s = s.trim();
        let s = s
            .strip_prefix('v')
            .or_else(|| s.strip_prefix('V'))
            .unwrap_or(s);
        let no_build = s.split('+').next().unwrap_or(s);
        match no_build.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (no_build, None),
        }
    }
    let (core_a, pre_a) = split_pre(a);
    let (core_b, pre_b) = split_pre(b);
    let core_ord = compare_dot_segments(core_a, core_b);
    if core_ord != Ordering::Equal {
        return core_ord;
    }
    match (pre_a, pre_b) {
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(pa), Some(pb)) => compare_dot_segments(pa, pb),
        (None, None) => Ordering::Equal,
    }
}

fn compare_dot_segments(a: &str, b: &str) -> Ordering {
    let segs_a: Vec<&str> = a.split('.').collect();
    let segs_b: Vec<&str> = b.split('.').collect();
    let max_len = segs_a.len().max(segs_b.len());
    for i in 0..max_len {
        let sa = segs_a.get(i).copied().unwrap_or("0");
        let sb = segs_b.get(i).copied().unwrap_or("0");
        let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
            (Ok(na), Ok(nb)) => na.cmp(&nb),
            _ => sa.cmp(sb),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

fn normalize_version_key(raw: &str) -> String {
    raw.trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or(raw.trim())
        .to_ascii_lowercase()
}

fn is_safe_identity_segment(segment: &str) -> bool {
    let mut chars = segment.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && segment != "."
        && segment != ".."
        && !segment.contains("..")
}

fn is_safe_version_segment(segment: &str) -> bool {
    let trimmed = segment.trim();
    !trimmed.is_empty()
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.contains("..")
        && !trimmed.chars().any(|c| {
            c.is_ascii_control()
                || matches!(
                    c,
                    '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*' | ' '
                )
        })
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
}

fn join_confined_real_dir(
    plugins_root: &Path,
    canonical_root: &Path,
    segments: &[&str],
) -> Option<PathBuf> {
    let mut current = plugins_root.to_path_buf();
    for seg in segments {
        if seg.is_empty() || *seg == "." || *seg == ".." || seg.contains(['/', '\\', ':']) {
            return None;
        }
        current.push(seg);
        let meta = std::fs::symlink_metadata(&current).ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
    }
    let canon = current.canonicalize().ok()?;
    if !canon.starts_with(canonical_root) || !canon.is_dir() {
        return None;
    }
    Some(current)
}

#[derive(Default)]
struct PluginManifestMeta {
    name: Option<String>,
    version: Option<String>,
}

fn read_plugin_manifest_meta(dir: &Path) -> Option<PluginManifestMeta> {
    for manifest_dir in MANIFEST_DIRS {
        let path = if manifest_dir.is_empty() {
            dir.join("plugin.json")
        } else {
            dir.join(manifest_dir).join("plugin.json")
        };
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let trimmed = text.trim_start_matches('\u{feff}');
        let Ok(value) =
            serde_json::from_str::<Value>(trimmed).or_else(|_| json5::from_str::<Value>(trimmed))
        else {
            continue;
        };
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let version = value
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return Some(PluginManifestMeta { name, version });
    }
    None
}

fn has_real_subdir(dir: &Path, name: &str) -> bool {
    let sub = dir.join(name);
    std::fs::symlink_metadata(&sub)
        .map(|m| !m.file_type().is_symlink() && m.is_dir())
        .unwrap_or(false)
}

/// Returns `true` when `dir`'s manifest (if present) does not conflict with
/// `expected_name`. Rejects unrelated plugin IDs even under a matching path.
pub(crate) fn manifest_matches_plugin_name(dir: &Path, expected_name: &str) -> bool {
    match read_plugin_manifest_meta(dir) {
        Some(meta) => match meta.name.as_deref() {
            Some(found) => found.eq_ignore_ascii_case(expected_name),
            None => true,
        },
        None => true,
    }
}

fn looks_like_plugin_dir(dir: &Path) -> bool {
    read_plugin_manifest_meta(dir).is_some()
        || has_real_subdir(dir, "skills")
        || has_real_subdir(dir, "agents")
}

/// Resolve an installed plugin directory strictly confined under `plugins_root`
/// using exact identity/version matching and rejecting symlinks or unrelated IDs.
pub(crate) fn resolve_confined_plugin_dir(
    plugins_root: &Path,
    marketplace: &str,
    name: &str,
    version: Option<&str>,
) -> Option<PathBuf> {
    let name = name.trim();
    let marketplace = marketplace.trim();
    if !is_safe_identity_segment(name) {
        return None;
    }
    if !marketplace.is_empty() && !is_safe_identity_segment(marketplace) {
        return None;
    }
    let root_meta = std::fs::symlink_metadata(plugins_root).ok()?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return None;
    }
    let canonical_root = plugins_root.canonicalize().ok()?;

    let mut candidate_bases: Vec<Vec<&str>> = Vec::new();
    if !marketplace.is_empty() {
        candidate_bases.push(vec!["cache", marketplace, name]);
        candidate_bases.push(vec!["installed", marketplace, name]);
        candidate_bases.push(vec![marketplace, name]);
        candidate_bases.push(vec!["marketplaces", marketplace, "plugins", name]);
    }
    candidate_bases.push(vec!["installed", name]);
    candidate_bases.push(vec![name]);

    let wanted_ver = version.map(str::trim).filter(|s| !s.is_empty());
    let wanted_ver_norm = wanted_ver.map(normalize_version_key);

    for segments in candidate_bases {
        let Some(base_dir) = join_confined_real_dir(plugins_root, &canonical_root, &segments)
        else {
            continue;
        };

        // 1. Exact version subdirectory when version is provided and safe.
        if let Some(ver) = wanted_ver {
            if is_safe_version_segment(ver) {
                let mut ver_segments = segments.clone();
                ver_segments.push(ver);
                if let Some(ver_dir) =
                    join_confined_real_dir(plugins_root, &canonical_root, &ver_segments)
                {
                    if manifest_matches_plugin_name(&ver_dir, name)
                        && looks_like_plugin_dir(&ver_dir)
                    {
                        return Some(ver_dir);
                    }
                }
            }
        }

        // 2. Inspect bounded direct version children (handles `v1.0.0` vs `1.0.0`,
        //    manifest version matches, or newest version when version is omitted).
        let mut children: Vec<(String, PathBuf, Option<String>)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&base_dir) {
            for entry in entries.flatten().take(MAX_VERSION_CHILDREN) {
                let child_path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&child_path) else {
                    continue;
                };
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    continue;
                }
                let Some(dir_name) = entry.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                if dir_name.starts_with('.') || matches!(dir_name.as_str(), "skills" | "agents") {
                    continue;
                }
                let Ok(canon) = child_path.canonicalize() else {
                    continue;
                };
                if !canon.starts_with(&canonical_root) {
                    continue;
                }
                if !manifest_matches_plugin_name(&child_path, name) {
                    continue;
                }
                if !looks_like_plugin_dir(&child_path) {
                    continue;
                }
                let manifest_ver = read_plugin_manifest_meta(&child_path).and_then(|m| m.version);
                children.push((dir_name, child_path, manifest_ver));
            }
        }

        if let Some(ref target_norm) = wanted_ver_norm {
            if let Some((_, matched_path, _)) = children.iter().find(|(dir_name, _, mver)| {
                normalize_version_key(dir_name) == *target_norm
                    || mver
                        .as_deref()
                        .is_some_and(|v| normalize_version_key(v) == *target_norm)
            }) {
                return Some(matched_path.clone());
            }
        }

        // 3. Flat plugin directory directly under `<marketplace>/<name>` or `<name>`.
        if manifest_matches_plugin_name(&base_dir, name) && looks_like_plugin_dir(&base_dir) {
            return Some(base_dir);
        }

        // 4. Fallback to newest valid version subdir under the exact plugin identity dir.
        if !children.is_empty() {
            children.sort_by(|a, b| {
                let va = a.2.as_deref().unwrap_or(a.0.as_str());
                let vb = b.2.as_deref().unwrap_or(b.0.as_str());
                compare_version_labels(vb, va).then_with(|| a.0.cmp(&b.0))
            });
            return Some(children[0].1.clone());
        }
    }

    None
}

fn split_plugin_identity(id: &str, name: &str) -> (String, String) {
    let trimmed_name = name.trim();
    if let Some((id_name, market)) = id.split_once('@') {
        let resolved_name = if trimmed_name.is_empty() {
            id_name.trim()
        } else {
            trimmed_name
        };
        (resolved_name.to_string(), market.trim().to_string())
    } else {
        (trimmed_name.to_string(), String::new())
    }
}

/// Resolve a Codex plugin directory strictly confined under `<codex_root>/plugins`.
pub fn resolve_codex_plugin_root(
    id: &str,
    name: &str,
    marketplace: &str,
    version: Option<&str>,
    codex_root: &Path,
) -> Option<PathBuf> {
    let (resolved_name, id_market) = split_plugin_identity(id, name);
    let market = if marketplace.trim().is_empty() {
        id_market.as_str()
    } else {
        marketplace.trim()
    };
    let plugins_root = codex_root.join("plugins");
    resolve_confined_plugin_dir(&plugins_root, market, &resolved_name, version)
}

/// Resolve an MCode plugin directory strictly confined under `<mcode_root>/plugins`.
pub fn resolve_mcode_plugin_root(
    id: &str,
    name: &str,
    marketplace: &str,
    version: Option<&str>,
    mcode_root: &Path,
) -> Option<PathBuf> {
    let (resolved_name, id_market) = split_plugin_identity(id, name);
    let market = if marketplace.trim().is_empty() {
        id_market.as_str()
    } else {
        marketplace.trim()
    };
    let plugins_root = mcode_root.join("plugins");
    resolve_confined_plugin_dir(&plugins_root, market, &resolved_name, version)
}

/// Resolve a plugin record's `install_path` (including WSL UNC paths on Windows)
/// to a readable existing directory without modifying it. When `install_path` is
/// omitted for Codex or MCode, falls back to strictly confined cache resolution
/// under that host's configured `plugins/` root.
pub fn resolve_plugin_root(record: &PluginOriginRecord) -> Option<PathBuf> {
    let app = plugin_app_from_id(&record.app)?;
    if let Some(raw) = record
        .install_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let wsl_root = plugin_manager::wsl_root_for_app(app);
        let resolved = plugin_manager::resolve_cli_path(raw, wsl_root.as_deref())?;
        let meta = std::fs::symlink_metadata(&resolved).ok()?;
        if meta.is_dir() {
            return Some(resolved);
        }
        if meta.file_type().is_symlink() {
            return std::fs::metadata(&resolved)
                .ok()
                .filter(|m| m.is_dir())
                .map(|_| resolved);
        }
        return None;
    }

    match app {
        PluginApp::Codex => {
            let root = crate::codex_config::get_codex_config_dir();
            resolve_codex_plugin_root(
                &record.id,
                &record.name,
                "",
                record.version.as_deref(),
                &root,
            )
        }
        PluginApp::Mcode => {
            let root = crate::mcode_config::data_dir();
            resolve_mcode_plugin_root(
                &record.id,
                &record.name,
                "",
                record.version.as_deref(),
                &root,
            )
        }
        _ => None,
    }
}

fn resolve_plugin_subdir(record: &PluginOriginRecord, subdir: &str) -> Option<PathBuf> {
    let root = resolve_plugin_root(record)?;
    let canonical_root = root.canonicalize().ok()?;
    let target = root.join(subdir);
    let meta = std::fs::symlink_metadata(&target).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    let canonical_target = target.canonicalize().ok()?;
    canonical_target
        .starts_with(&canonical_root)
        .then_some(target)
}

/// Resolve the read-only `skills/` directory inside a plugin root, if present.
pub fn resolve_plugin_skills_dir(record: &PluginOriginRecord) -> Option<PathBuf> {
    resolve_plugin_subdir(record, "skills")
}

/// Resolve the read-only `agents/` directory inside a plugin root, if present.
/// Works independently of `skills/` so agents-only plugins resolve cleanly for D01.
pub fn resolve_plugin_agents_dir(record: &PluginOriginRecord) -> Option<PathBuf> {
    resolve_plugin_subdir(record, "agents")
}
