//! Plugin skill extraction, intelligent deduplication/versioning, cross-agent
//! auto-sync, per-cell opt-out exceptions, hide/unhide, and C01-integrated
//! plugin update preview/confirmation.
//!
//! Lock order strictly follows `services::skill`:
//! global sync operation lock -> `skill_state_lock` -> database mutex.
//! External plugin CLI discovery MUST always run outside `skill_state_lock`
//! and database locks.

use super::editor::{
    compute_workspace_revision, copy_dir_no_follow, diff_skill_dirs, is_skill_locally_modified,
    plan_copy_resync_targets_excluding, read_skill_md_lossy, resolve_verified_skill_dir,
    rollback_swapped_target, swap_staged_target_preserving_link, validate_editor_directory,
    validate_editor_relative_path,
};
use super::*;
use crate::services::plugin_inventory::{
    self, plugin_app_from_id, resolve_plugin_root, PluginInventorySnapshot, PluginOriginRecord,
};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

const MAX_PLUGIN_SKILL_DEPTH: usize = 4;
const MAX_PLUGIN_SKILLS_PER_PLUGIN: usize = 200;
const MAX_PLUGIN_SLUG_LEN: usize = 56;
const MAX_DIR_NAME_LEN: usize = 128;

// ========== Public DTOs (camelCase Tauri IPC) ==========

/// Stored row in `skill_plugin_origins` linking a skill to a host plugin origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillPluginOriginRow {
    pub skill_id: String,
    pub app: String,
    pub plugin_id: String,
    pub plugin_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<String>,
    pub skill_rel_path: String,
    pub enabled: bool,
    pub updated_at: i64,
}

/// Per-skill sync & plugin origin summary returned to the Skills UI matrix.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSyncEntry {
    pub id: String,
    pub plugin_apps: Vec<String>,
    pub plugin_names: Vec<String>,
    pub hidden: bool,
    pub modified: bool,
    pub local_override: bool,
    pub update_available: bool,
    pub excluded_apps: Vec<String>,
}

/// Snapshot returned by `skill_sync_status`, `skill_sync_now`, and `skill_set_auto_sync`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSyncStatus {
    pub auto_sync: bool,
    pub installed_apps: Vec<String>,
    pub entries: Vec<SkillSyncEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<String>>,
}

// ========== Single-flight bounded background rescan state ==========

const RESCAN_FOCUS_THROTTLE: Duration = Duration::from_secs(300);

#[derive(Default)]
struct RescanState {
    running: bool,
    dirty: bool,
    last_started: Option<Instant>,
}

fn rescan_state() -> &'static Mutex<RescanState> {
    static STATE: OnceLock<Mutex<RescanState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(RescanState::default()))
}

// ========== Internal discovery structures ==========

#[derive(Debug, Clone)]
struct DiscoveredPluginSkill {
    origin: PluginOriginRecord,
    plugin_identity: String,
    skill_rel_path: String,
    raw_dir_name: String,
    source_dir: PathBuf,
    source_hash: String,
    name: String,
    description: Option<String>,
}

#[derive(Debug, Clone)]
enum GroupTarget {
    ExistingSkill { skill_id: String, directory: String },
    NewSkill { directory: String },
}

#[derive(Debug, Clone)]
struct MergedPluginGroup {
    target: GroupTarget,
    plugin_identity: String,
    raw_dir_name_lower: String,
    winner_idx: usize,
    member_indices: Vec<usize>,
}

// ========== Version comparison & deterministic naming ==========

/// Compare two optional plugin version strings (`v1.2.3`, semver pre-releases,
/// or fallback lexical ordering). `Some(_)` always sorts newer than `None`.
pub(super) fn compare_plugin_versions(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (
        a.map(str::trim).filter(|s| !s.is_empty()),
        b.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(va), Some(vb)) => plugin_inventory::compare_version_labels(va, vb),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

fn safe_slug(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_len));
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '_' {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    let trimmed = out.trim_matches(['-', '.', ' ']).to_string();
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed
    }
}

fn plugin_identity_for(record: &PluginOriginRecord) -> String {
    let base = record
        .name
        .split_once('@')
        .map(|(n, _)| n)
        .unwrap_or(&record.name);
    safe_slug(base, MAX_PLUGIN_SLUG_LEN)
}

fn deterministic_collision_suffix(
    plugin_identity: &str,
    app: &str,
    plugin_id: &str,
    skill_rel_path: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(plugin_identity.as_bytes());
    hasher.update(b"\0");
    hasher.update(app.as_bytes());
    hasher.update(b"\0");
    hasher.update(plugin_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(skill_rel_path.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    digest[..8].to_string()
}

fn allocate_collision_dir(
    raw_dir_name: &str,
    candidate: &DiscoveredPluginSkill,
    used_lower: &mut HashSet<String>,
) -> String {
    let base = safe_slug(raw_dir_name, MAX_DIR_NAME_LEN);
    if validate_editor_directory(&base).is_ok() && !used_lower.contains(&base.to_ascii_lowercase())
    {
        used_lower.insert(base.to_ascii_lowercase());
        return base;
    }

    let plugin_slug = safe_slug(&candidate.plugin_identity, MAX_PLUGIN_SLUG_LEN);
    let skill_slug = safe_slug(raw_dir_name, MAX_PLUGIN_SLUG_LEN);
    let prefixed = format!("{plugin_slug}--{skill_slug}");
    if validate_editor_directory(&prefixed).is_ok()
        && !used_lower.contains(&prefixed.to_ascii_lowercase())
    {
        used_lower.insert(prefixed.to_ascii_lowercase());
        return prefixed;
    }

    let suffix = deterministic_collision_suffix(
        &candidate.plugin_identity,
        &candidate.origin.app,
        &candidate.origin.id,
        &candidate.skill_rel_path,
    );
    let max_head = MAX_DIR_NAME_LEN.saturating_sub(suffix.len() + 1);
    let head = prefixed.chars().take(max_head).collect::<String>();
    let head = head.trim_end_matches(['-', '.', ' ']);
    let with_hash = format!("{head}-{suffix}");
    if validate_editor_directory(&with_hash).is_ok()
        && !used_lower.contains(&with_hash.to_ascii_lowercase())
    {
        used_lower.insert(with_hash.to_ascii_lowercase());
        return with_hash;
    }

    let mut counter = 2usize;
    loop {
        let tag = format!("-{suffix}-{counter}");
        let max_head = MAX_DIR_NAME_LEN.saturating_sub(tag.len());
        let head = prefixed.chars().take(max_head).collect::<String>();
        let candidate_dir = format!("{}{tag}", head.trim_end_matches(['-', '.', ' ']));
        if validate_editor_directory(&candidate_dir).is_ok()
            && !used_lower.contains(&candidate_dir.to_ascii_lowercase())
        {
            used_lower.insert(candidate_dir.to_ascii_lowercase());
            return candidate_dir;
        }
        counter += 1;
    }
}

fn allocate_plugin_skill_id(directory: &str, existing_ids: &mut HashSet<String>) -> String {
    let base = format!("plugin:{directory}");
    if !existing_ids.contains(&base) {
        existing_ids.insert(base.clone());
        return base;
    }
    let mut counter = 2usize;
    loop {
        let next = format!("{base}-{counter}");
        if !existing_ids.contains(&next) {
            existing_ids.insert(next.clone());
            return next;
        }
        counter += 1;
    }
}

// ========== Safe read-only plugin root scanning ==========

fn is_regular_non_symlink_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| !meta.file_type().is_symlink() && meta.is_file())
        .unwrap_or(false)
}

fn is_safe_plugin_skill_dir(plugin_root: &Path, skill_dir: &Path) -> bool {
    let Ok(canonical_root) = plugin_root.canonicalize() else {
        return false;
    };
    let Ok(meta) = fs::symlink_metadata(skill_dir) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    let Ok(canonical_skill) = skill_dir.canonicalize() else {
        return false;
    };
    canonical_skill.starts_with(&canonical_root)
}

enum PluginSkillsScan {
    Skills(Vec<DiscoveredPluginSkill>),
    NoSkillsDir,
    Unresolved(String),
}

fn scan_skills_subtree(
    plugin_root: &Path,
    current: &Path,
    depth: usize,
    record: &PluginOriginRecord,
    plugin_identity: &str,
    out: &mut Vec<DiscoveredPluginSkill>,
    scan_error: &mut Option<String>,
) {
    if depth > MAX_PLUGIN_SKILL_DEPTH || out.len() >= MAX_PLUGIN_SKILLS_PER_PLUGIN {
        return;
    }
    if !is_safe_plugin_skill_dir(plugin_root, current) {
        return;
    }

    let skill_md = current.join("SKILL.md");
    if is_regular_non_symlink_file(&skill_md) {
        let Ok(rel) = current.strip_prefix(plugin_root) else {
            return;
        };
        let rel_posix = rel.to_string_lossy().replace('\\', "/");
        if validate_editor_relative_path(&rel_posix).is_err() {
            return;
        }
        let raw_dir_name = if rel_posix == "skills" {
            plugin_identity.to_string()
        } else {
            match current.file_name().and_then(|n| n.to_str()) {
                Some(n) if !n.trim().is_empty() && !n.starts_with('.') => n.to_string(),
                _ => return,
            }
        };
        let Ok(source_hash) = SkillService::compute_dir_hash(current) else {
            return;
        };
        let (name, description) = SkillService::read_skill_name_desc(&skill_md, &raw_dir_name);
        out.push(DiscoveredPluginSkill {
            origin: record.clone(),
            plugin_identity: plugin_identity.to_string(),
            skill_rel_path: rel_posix,
            raw_dir_name,
            source_dir: current.to_path_buf(),
            source_hash,
            name,
            description,
        });
        return;
    }

    let entries = match fs::read_dir(current) {
        Ok(entries) => entries,
        Err(err) => {
            if scan_error.is_none() {
                *scan_error = Some(format!(
                    "failed to read directory {}: {err}",
                    current.display()
                ));
            }
            return;
        }
    };
    let mut children: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            !name.starts_with('.') && name != "node_modules" && name != "__pycache__"
        })
        .collect();
    children.sort();
    for child in children {
        if out.len() >= MAX_PLUGIN_SKILLS_PER_PLUGIN {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&child) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        scan_skills_subtree(
            plugin_root,
            &child,
            depth + 1,
            record,
            plugin_identity,
            out,
            scan_error,
        );
    }
}

fn scan_plugin_record_skills(record: &PluginOriginRecord) -> PluginSkillsScan {
    if !record.enabled {
        return PluginSkillsScan::NoSkillsDir;
    }
    let Some(root) = resolve_plugin_root(record) else {
        return PluginSkillsScan::Unresolved("install path could not be resolved".to_string());
    };
    let skills_dir = root.join("skills");
    let skills_meta = match fs::symlink_metadata(&skills_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return PluginSkillsScan::NoSkillsDir;
        }
        Err(err) => {
            return PluginSkillsScan::Unresolved(format!(
                "failed to inspect skills directory: {err}"
            ));
        }
    };
    if skills_meta.file_type().is_symlink() {
        return PluginSkillsScan::Unresolved(
            "skills directory is a symlink or junction".to_string(),
        );
    }
    if !skills_meta.is_dir() {
        return PluginSkillsScan::Unresolved("skills path is not a directory".to_string());
    }
    let canonical_root = match root.canonicalize() {
        Ok(path) => path,
        Err(err) => {
            return PluginSkillsScan::Unresolved(format!("failed to resolve plugin root: {err}"));
        }
    };
    let canonical_skills = match skills_dir.canonicalize() {
        Ok(path) => path,
        Err(err) => {
            return PluginSkillsScan::Unresolved(format!(
                "failed to resolve skills directory: {err}"
            ));
        }
    };
    if !canonical_skills.starts_with(&canonical_root) {
        return PluginSkillsScan::Unresolved("skills directory escapes plugin root".to_string());
    }
    let identity = plugin_identity_for(record);
    let mut discovered = Vec::new();
    let mut scan_error = None;
    scan_skills_subtree(
        &root,
        &skills_dir,
        0,
        record,
        &identity,
        &mut discovered,
        &mut scan_error,
    );
    if let Some(reason) = scan_error {
        return PluginSkillsScan::Unresolved(reason);
    }
    PluginSkillsScan::Skills(discovered)
}

fn stage_swap_ssot_dir(ssot_dir: &Path, source: &Path, dest: &Path) -> Result<()> {
    let staging = tempfile::Builder::new()
        .prefix(".plugin-skill-sync-")
        .tempdir_in(ssot_dir)?;
    let staged_new = staging.path().join("new");
    copy_dir_no_follow(source, &staged_new)?;
    let skill_md = staged_new.join("SKILL.md");
    if !is_regular_non_symlink_file(&skill_md) {
        return Err(anyhow!(
            "Plugin skill source is missing SKILL.md: {}",
            source.display()
        ));
    }
    let existed = dest.exists() || SkillService::is_symlink(dest);
    let staged_old = staging.path().join("old");
    if existed {
        if SkillService::is_symlink(dest) {
            SkillService::remove_path(dest)?;
        } else {
            fs::rename(dest, &staged_old)?;
        }
    }
    if let Err(err) = fs::rename(&staged_new, dest) {
        if staged_old.exists() {
            let _ = fs::rename(&staged_old, dest);
        }
        return Err(err.into());
    }
    Ok(())
}

fn remove_verified_origin_deployment(
    ssot_dir: &Path,
    skill: &InstalledSkill,
    app: &AppType,
    warnings: &mut Vec<String>,
) -> bool {
    if !SkillService::is_sync_managed_app(app) {
        return true;
    }
    let Ok(directory) = SkillService::require_valid_directory(&skill.directory) else {
        return false;
    };
    let Ok(app_dir) = SkillService::get_distinct_app_skills_dir(ssot_dir, app) else {
        return false;
    };
    let dest = app_dir.join(&directory);
    if !dest.exists() && !SkillService::is_symlink(&dest) {
        return true;
    }
    if SkillService::is_own_deployment(ssot_dir, &dest, &directory, app) {
        if let Err(err) = SkillService::remove_path(&dest) {
            warnings.push(format!(
                "Failed to remove duplicate deployment for '{}' in {}: {err}",
                skill.directory,
                app.as_str()
            ));
            return false;
        }
        return true;
    }
    warnings.push(format!(
        "Preserved unrelated directory '{}' in {} while skipping duplicate plugin deployment",
        skill.directory,
        app.as_str()
    ));
    false
}

fn plugin_source_tag(record: &PluginOriginRecord) -> String {
    format!("{}:{}", record.app, record.id)
}

fn origin_identity_from_source(plugin_source: &str) -> Option<String> {
    let rest = plugin_source
        .split_once(':')
        .map(|(_, id)| id)
        .unwrap_or(plugin_source);
    let base = rest.split_once('@').map(|(n, _)| n).unwrap_or(rest);
    let slug = safe_slug(base, MAX_PLUGIN_SLUG_LEN);
    (!slug.is_empty()).then_some(slug)
}

fn raw_dir_base_match(existing_dir: &str, raw_dir_name_lower: &str) -> bool {
    existing_dir.to_ascii_lowercase() == raw_dir_name_lower
        || existing_dir
            .to_ascii_lowercase()
            .ends_with(&format!("--{raw_dir_name_lower}"))
}

fn candidate_is_better(new_c: &DiscoveredPluginSkill, cur_c: &DiscoveredPluginSkill) -> bool {
    match compare_plugin_versions(
        new_c.origin.version.as_deref(),
        cur_c.origin.version.as_deref(),
    ) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => {
            (
                new_c.origin.app.as_str(),
                new_c.origin.id.as_str(),
                new_c.skill_rel_path.as_str(),
            ) < (
                cur_c.origin.app.as_str(),
                cur_c.origin.id.as_str(),
                cur_c.skill_rel_path.as_str(),
            )
        }
    }
}

fn resolve_verified_source_dir_in_plugin(
    plugin_root: &Path,
    skill_rel_path: &str,
) -> Result<PathBuf> {
    let rel = validate_editor_relative_path(skill_rel_path)?;
    let mut current = plugin_root.to_path_buf();
    for segment in rel.split('/') {
        current.push(segment);
        let meta = fs::symlink_metadata(&current)
            .with_context(|| format!("Plugin skill path not found: {rel}"))?;
        if meta.file_type().is_symlink() {
            return Err(anyhow!(
                "Refusing to follow symlink inside plugin skill path: {rel}"
            ));
        }
    }
    let canonical_root = plugin_root
        .canonicalize()
        .with_context(|| format!("Failed to resolve plugin root: {}", plugin_root.display()))?;
    let canonical_target = current
        .canonicalize()
        .with_context(|| format!("Failed to resolve plugin skill dir: {rel}"))?;
    if !canonical_target.starts_with(&canonical_root) || !canonical_target.is_dir() {
        return Err(anyhow!(
            "Plugin skill path escapes plugin directory or is not a directory: {rel}"
        ));
    }
    if !is_regular_non_symlink_file(&current.join("SKILL.md")) {
        return Err(anyhow!("Plugin skill source is missing SKILL.md: {rel}"));
    }
    Ok(current)
}

impl SkillService {
    // ========== Installed compatible apps detection ==========

    /// Detect installed compatible skill apps by checking each app's own config
    /// or skills directory (fast, no external CLI calls, skips SSOT aliases).
    pub fn detect_installed_compatible_apps() -> Vec<AppType> {
        let Ok(ssot_dir) = Self::get_ssot_dir() else {
            return Vec::new();
        };
        let mut apps = Vec::new();
        for app in Feature::Skills.apps() {
            if !Self::is_sync_managed_app(&app) {
                continue;
            }
            let Ok(app_dir) = Self::get_distinct_app_skills_dir(&ssot_dir, &app) else {
                continue;
            };
            if app_dir.is_dir() || app_dir.parent().is_some_and(|parent| parent.is_dir()) {
                apps.push(app);
            }
        }
        apps
    }

    /// Return the set of currently enabled origin plugin app ids for `skill_id`.
    pub(super) fn enabled_plugin_apps_for(db: &Arc<Database>, skill_id: &str) -> HashSet<String> {
        db.get_enabled_plugin_apps_for_skill(skill_id)
            .unwrap_or_default()
    }

    /// Check whether `skill_id` is currently tracked as plugin-owned (via
    /// `skill_local_state.plugin_source` or `skill_plugin_origins`).
    pub(super) fn has_plugin_origin(db: &Arc<Database>, skill_id: &str) -> Result<bool> {
        if Self::is_plugin_skill(db, skill_id)? {
            return Ok(true);
        }
        Ok(!db.get_skill_plugin_origins(skill_id)?.is_empty())
    }

    // ========== Status & Sync Entrypoints ==========

    /// Read current sync status without invoking external plugin CLIs.
    pub fn get_skill_sync_status(db: &Arc<Database>) -> Result<SkillSyncStatus> {
        let _state_guard = skill_state_read_guard();
        Self::build_sync_status_unlocked(db, None)
    }

    fn build_sync_status_unlocked(
        db: &Arc<Database>,
        warnings: Option<Vec<String>>,
    ) -> Result<SkillSyncStatus> {
        let auto_sync = db.get_skill_auto_sync_enabled()?;
        let installed_apps: Vec<String> = Self::detect_installed_compatible_apps()
            .into_iter()
            .map(|app| app.as_str().to_string())
            .collect();

        let skills = db.get_all_installed_skills()?;
        let states = db.get_all_skill_local_states()?;
        let origins = db.get_all_skill_plugin_origins()?;
        let exceptions = db.get_all_skill_sync_exceptions()?;

        let mut origins_by_skill: HashMap<String, Vec<SkillPluginOriginRow>> = HashMap::new();
        for origin in origins {
            origins_by_skill
                .entry(origin.skill_id.clone())
                .or_default()
                .push(origin);
        }

        let mut entries = Vec::with_capacity(skills.len());
        for skill in skills.values() {
            let state = states.get(&skill.id);
            let mut plugin_apps_set = BTreeSet::new();
            let mut plugin_names_set = BTreeSet::new();
            if let Some(rows) = origins_by_skill.get(&skill.id) {
                for row in rows {
                    if row.enabled {
                        plugin_apps_set.insert(row.app.clone());
                        let display = if row.plugin_name.trim().is_empty() {
                            row.plugin_id.clone()
                        } else {
                            row.plugin_name.clone()
                        };
                        plugin_names_set.insert(display);
                    }
                }
            }
            let mut excluded_apps_set = BTreeSet::new();
            if let Some(ex) = exceptions.get(&skill.id) {
                for app in ex {
                    excluded_apps_set.insert(app.clone());
                }
            }

            let baseline = state
                .and_then(|s| s.baseline_hash.as_deref())
                .or(skill.content_hash.as_deref());
            let upstream = state.and_then(|s| s.upstream_hash.as_deref());
            let update_available = match (upstream, baseline) {
                (Some(u), Some(b)) => !u.is_empty() && u != b,
                _ => false,
            };

            entries.push(SkillSyncEntry {
                id: skill.id.clone(),
                plugin_apps: plugin_apps_set.into_iter().collect(),
                plugin_names: plugin_names_set.into_iter().collect(),
                hidden: state.is_some_and(|s| s.hidden),
                modified: state.is_some_and(|s| s.modified),
                local_override: state.is_some_and(|s| s.local_override),
                update_available,
                excluded_apps: excluded_apps_set.into_iter().collect(),
            });
        }

        entries.sort_by(|a, b| a.id.cmp(&b.id));

        Ok(SkillSyncStatus {
            auto_sync,
            installed_apps,
            entries,
            warnings,
        })
    }

    /// Perform an explicit full plugin inventory discovery + cross-agent sync.
    ///
    /// Runs external plugin CLI discovery completely outside `skill_state_lock`
    /// and DB locks, then applies extraction/merge/dedup/sync atomically under
    /// the write guard.
    pub fn sync_skills_now(db: &Arc<Database>) -> Result<SkillSyncStatus> {
        let snapshot = plugin_inventory::collect_installed_plugins();
        Self::sync_plugin_skills_from_inventory(db, &snapshot, true)
    }

    /// Run initial/background plugin discovery without forcing sync-all when
    /// `auto_sync` is OFF.
    pub fn discover_plugin_skills(db: &Arc<Database>) -> Result<SkillSyncStatus> {
        let snapshot = plugin_inventory::collect_installed_plugins();
        Self::sync_plugin_skills_from_inventory(db, &snapshot, false)
    }

    /// Persist global auto-sync preference; when turning ON, immediately runs a
    /// plugin discovery & sync pass across installed compatible apps.
    pub fn set_skill_auto_sync(db: &Arc<Database>, enabled: bool) -> Result<SkillSyncStatus> {
        db.set_skill_auto_sync_enabled(enabled)?;
        if enabled {
            Self::sync_skills_now(db)
        } else {
            Self::get_skill_sync_status(db)
        }
    }

    /// Hide or unhide a plugin-owned skill without modifying plugin caches.
    ///
    /// Hiding disables all non-origin agents, removes only verified CC-owned
    /// deployments, and persists `hidden = true`. Unhiding clears `hidden` and
    /// syncs eligible non-origin, non-excluded installed apps if `auto_sync` is ON.
    pub fn set_skill_hidden(db: &Arc<Database>, id: &str, hidden: bool) -> Result<()> {
        let _state_guard = skill_state_write_guard();
        let skill = db
            .get_installed_skill(id)?
            .ok_or_else(|| anyhow!("Skill not found: {id}"))?;
        if !Self::has_plugin_origin(db, id)? {
            return Err(anyhow!(
                "Only plugin-owned skills can be hidden or unhidden: {id}"
            ));
        }

        if hidden {
            let _ = Self::hide_plugin_skill_unlocked(db, &skill)?;
            return Ok(());
        }

        db.set_skill_hidden(id, false)?;
        if db.get_skill_auto_sync_enabled()? {
            let installed_apps = Self::detect_installed_compatible_apps();
            let mut warnings = Vec::new();
            Self::sync_eligible_apps_for_skill_unlocked(db, id, &installed_apps, &mut warnings)?;
            for warning in warnings {
                log::warn!("{warning}");
            }
        }
        Ok(())
    }

    /// Schedule a bounded, coalesced background plugin skill rescan.
    ///
    /// Concurrent triggers collapse into at most one running pass plus one
    /// trailing pass so rapid plugin toggles/installs never spawn overlapping
    /// CLI storms or endless loops.
    pub fn schedule_plugin_skill_rescan(db: Arc<Database>) {
        Self::schedule_plugin_skill_rescan_inner(db, None);
    }

    /// Throttled background rescan used on window focus to detect newly installed
    /// target agents and external plugin upgrades without triggering CLI storms.
    pub fn schedule_plugin_skill_rescan_throttled(db: Arc<Database>) {
        Self::schedule_plugin_skill_rescan_inner(db, Some(RESCAN_FOCUS_THROTTLE));
    }

    fn schedule_plugin_skill_rescan_inner(db: Arc<Database>, min_interval: Option<Duration>) {
        {
            let mut state = rescan_state().lock().unwrap_or_else(|p| p.into_inner());
            if let Some(interval) = min_interval {
                if state
                    .last_started
                    .is_some_and(|last| last.elapsed() < interval)
                {
                    return;
                }
            }
            if state.running {
                state.dirty = true;
                return;
            }
            state.running = true;
            state.dirty = false;
            state.last_started = Some(Instant::now());
        }

        tauri::async_runtime::spawn_blocking(move || loop {
            if let Err(err) = Self::discover_plugin_skills(&db) {
                log::warn!("Background plugin skill rescan failed: {err:#}");
            }
            let rerun = {
                let mut state = rescan_state().lock().unwrap_or_else(|p| p.into_inner());
                if state.dirty {
                    state.dirty = false;
                    state.last_started = Some(Instant::now());
                    true
                } else {
                    state.running = false;
                    false
                }
            };
            if !rerun {
                break;
            }
        });
    }

    /// Apply auto-sync to additional installed compatible apps for a newly
    /// created/installed skill. Caller MUST hold `skill_state_write_guard`.
    pub(super) fn apply_auto_sync_for_new_skill_unlocked(
        db: &Arc<Database>,
        skill_id: &str,
        already_synced: Option<&AppType>,
    ) {
        let Ok(true) = db.get_skill_auto_sync_enabled() else {
            return;
        };
        let Ok(Some(mut skill)) = db.get_installed_skill(skill_id) else {
            return;
        };
        if db
            .get_skill_local_state(skill_id)
            .ok()
            .flatten()
            .is_some_and(|s| s.hidden)
        {
            return;
        }
        let plugin_apps = Self::enabled_plugin_apps_for(db, skill_id);
        let excluded_apps = db.get_skill_sync_exceptions(skill_id).unwrap_or_default();
        let installed_apps = Self::detect_installed_compatible_apps();
        let mut changed = false;

        for app in installed_apps {
            if already_synced.is_some_and(|a| a == &app) {
                continue;
            }
            let app_id = app.as_str();
            if plugin_apps.contains(app_id) || excluded_apps.contains(app_id) {
                continue;
            }
            if skill.apps.is_enabled_for(&app) {
                continue;
            }
            match Self::sync_to_app_dir(&skill.directory, &app) {
                Ok(()) => {
                    skill.apps.set_enabled_for(&app, true);
                    changed = true;
                }
                Err(err) => {
                    log::warn!(
                        "Auto-sync new skill '{}' to {} failed: {err}",
                        skill.directory,
                        app_id
                    );
                }
            }
        }
        if changed {
            if let Err(err) = db.update_skill_apps(skill_id, &skill.apps) {
                log::warn!("Auto-sync failed to persist apps for '{skill_id}': {err}");
            }
        }
    }

    /// Guard and persist per-cell exception changes invoked from `toggle_app`.
    /// Caller MUST hold `skill_state_write_guard`.
    pub(super) fn check_toggle_allowed_unlocked(
        db: &Arc<Database>,
        id: &str,
        app: &AppType,
        enabled: bool,
    ) -> Result<()> {
        if enabled && Self::is_sync_managed_app(app) {
            let plugin_apps = Self::enabled_plugin_apps_for(db, id);
            if plugin_apps.contains(app.as_str()) {
                return Err(anyhow!(
                    "Skill '{id}' is already supplied by an enabled plugin in {}",
                    app.display_name()
                ));
            }
        }
        Ok(())
    }

    /// Update `skill_sync_exceptions` after a successful `toggle_app`.
    /// Caller MUST hold `skill_state_write_guard`.
    pub(super) fn record_toggle_exception_unlocked(
        db: &Arc<Database>,
        id: &str,
        app: &AppType,
        enabled: bool,
    ) {
        if !Self::is_sync_managed_app(app) {
            return;
        }
        let app_id = app.as_str();
        if enabled {
            if let Err(err) = db.set_skill_sync_exception(id, app_id, false) {
                log::warn!("Failed to clear sync exception ({id}, {app_id}): {err}");
            }
        } else if db.get_skill_auto_sync_enabled().unwrap_or(false) {
            if let Err(err) = db.set_skill_sync_exception(id, app_id, true) {
                log::warn!("Failed to persist sync exception ({id}, {app_id}): {err}");
            }
        }
    }

    // ========== Core inventory reconciliation & sync ==========

    /// Apply a pre-fetched [`PluginInventorySnapshot`] against SSOT and SQLite.
    ///
    /// Separated from CLI invocation so isolated unit tests can drive the full
    /// extraction, dedup, versioning, override protection, hide/unhide, and
    /// auto-sync lifecycle against temporary fixtures without touching real
    /// CLIs or user caches.
    pub fn sync_plugin_skills_from_inventory(
        db: &Arc<Database>,
        snapshot: &PluginInventorySnapshot,
        force_sync_all: bool,
    ) -> Result<SkillSyncStatus> {
        let mut warnings = snapshot.warnings.clone();

        // Phase 1: read-only filesystem scan of enabled plugin roots (no locks held).
        // Track enabled plugins whose install root could not be resolved so prior
        // valid origin rows are preserved instead of destructively deleted.
        let mut discovered: Vec<DiscoveredPluginSkill> = Vec::new();
        let mut unresolved_enabled_plugins: HashSet<(String, String)> = HashSet::new();
        for record in &snapshot.plugins {
            if !record.enabled {
                continue;
            }
            match scan_plugin_record_skills(record) {
                PluginSkillsScan::Skills(skills) => discovered.extend(skills),
                PluginSkillsScan::NoSkillsDir => {}
                PluginSkillsScan::Unresolved(reason) => {
                    unresolved_enabled_plugins.insert((record.app.clone(), record.id.clone()));
                    warnings.push(format!(
                        "Could not resolve install path for enabled plugin '{}' ({}) in {}: {reason}; preserving prior origins if any",
                        record.name, record.id, record.app
                    ));
                }
            }
        }

        // Deterministic ordering for reproducible merge/collision decisions.
        discovered.sort_by(|a, b| {
            a.raw_dir_name
                .to_ascii_lowercase()
                .cmp(&b.raw_dir_name.to_ascii_lowercase())
                .then_with(|| a.plugin_identity.cmp(&b.plugin_identity))
                .then_with(|| {
                    compare_plugin_versions(
                        b.origin.version.as_deref(),
                        a.origin.version.as_deref(),
                    )
                })
                .then_with(|| a.origin.app.cmp(&b.origin.app))
                .then_with(|| a.origin.id.cmp(&b.origin.id))
                .then_with(|| a.skill_rel_path.cmp(&b.skill_rel_path))
        });

        // Phase 2: reconcile DB + SSOT under skill_state_write_guard.
        let _state_guard = skill_state_write_guard();
        let ssot_dir = Self::get_ssot_dir()?;
        let existing_skills = db.get_all_installed_skills()?;
        let existing_states = db.get_all_skill_local_states()?;
        let existing_origins = db.get_all_skill_plugin_origins()?;

        let mut used_dirs_lower: HashSet<String> = existing_skills
            .values()
            .map(|s| s.directory.to_ascii_lowercase())
            .collect();
        let mut used_ids: HashSet<String> = existing_skills.keys().cloned().collect();

        // Lookup by exact previous origin key -> skill_id.
        let mut origin_to_skill: HashMap<(String, String, String), String> = HashMap::new();
        for row in &existing_origins {
            origin_to_skill.insert(
                (
                    row.app.clone(),
                    row.plugin_id.clone(),
                    row.skill_rel_path.clone(),
                ),
                row.skill_id.clone(),
            );
        }

        // Group discovered skills using identity/version/content rules.
        let mut groups: Vec<MergedPluginGroup> = Vec::new();
        let mut skill_id_to_group: HashMap<String, usize> = HashMap::new();

        for (idx, cand) in discovered.iter().enumerate() {
            let exact_key = (
                cand.origin.app.clone(),
                cand.origin.id.clone(),
                cand.skill_rel_path.clone(),
            );
            let raw_lower = cand.raw_dir_name.to_ascii_lowercase();

            // 1. Existing exact origin row -> keep mapped to same skill_id.
            let mut matched_group_idx: Option<usize> = None;
            if let Some(existing_skill_id) = origin_to_skill.get(&exact_key) {
                if let Some(&g_idx) = skill_id_to_group.get(existing_skill_id) {
                    matched_group_idx = Some(g_idx);
                } else if let Some(existing_skill) = existing_skills.get(existing_skill_id) {
                    let g_idx = groups.len();
                    groups.push(MergedPluginGroup {
                        target: GroupTarget::ExistingSkill {
                            skill_id: existing_skill.id.clone(),
                            directory: existing_skill.directory.clone(),
                        },
                        plugin_identity: cand.plugin_identity.clone(),
                        raw_dir_name_lower: raw_lower.clone(),
                        winner_idx: idx,
                        member_indices: vec![idx],
                    });
                    skill_id_to_group.insert(existing_skill.id.clone(), g_idx);
                    continue;
                }
            }

            // 2. Merge with already-formed group: same plugin identity + directory,
            //    OR same directory + identical content hash.
            if matched_group_idx.is_none() {
                for (g_idx, group) in groups.iter().enumerate() {
                    let winner = &discovered[group.winner_idx];
                    let same_plugin_and_dir = group.plugin_identity == cand.plugin_identity
                        && group.raw_dir_name_lower == raw_lower;
                    let same_dir_and_content = group.raw_dir_name_lower == raw_lower
                        && winner.source_hash == cand.source_hash;
                    if same_plugin_and_dir || same_dir_and_content {
                        matched_group_idx = Some(g_idx);
                        break;
                    }
                }
            }

            if let Some(g_idx) = matched_group_idx {
                let group = &mut groups[g_idx];
                if candidate_is_better(cand, &discovered[group.winner_idx]) {
                    group.winner_idx = idx;
                }
                group.member_indices.push(idx);
                continue;
            }

            // 3. Match an existing DB skill by same plugin identity + base dir,
            //    OR same dir + identical content hash.
            let mut matched_existing: Option<&InstalledSkill> = None;
            for existing in existing_skills.values() {
                if skill_id_to_group.contains_key(&existing.id) {
                    continue;
                }
                let state = existing_states.get(&existing.id);
                let same_plugin_identity = state
                    .and_then(|s| s.plugin_source.as_deref())
                    .and_then(origin_identity_from_source)
                    .is_some_and(|id| id == cand.plugin_identity)
                    && raw_dir_base_match(&existing.directory, &raw_lower);
                if same_plugin_identity {
                    matched_existing = Some(existing);
                    break;
                }
            }
            if matched_existing.is_none() {
                for existing in existing_skills.values() {
                    if skill_id_to_group.contains_key(&existing.id) {
                        continue;
                    }
                    if !existing.directory.eq_ignore_ascii_case(&raw_lower) {
                        continue;
                    }
                    let existing_hash =
                        state_or_disk_hash(&ssot_dir, existing, existing_states.get(&existing.id));
                    if existing_hash.as_deref() == Some(cand.source_hash.as_str()) {
                        matched_existing = Some(existing);
                        break;
                    }
                }
            }

            if let Some(existing) = matched_existing {
                let g_idx = groups.len();
                groups.push(MergedPluginGroup {
                    target: GroupTarget::ExistingSkill {
                        skill_id: existing.id.clone(),
                        directory: existing.directory.clone(),
                    },
                    plugin_identity: cand.plugin_identity.clone(),
                    raw_dir_name_lower: raw_lower,
                    winner_idx: idx,
                    member_indices: vec![idx],
                });
                skill_id_to_group.insert(existing.id.clone(), g_idx);
                continue;
            }

            // 4. Divergent unrelated content or brand new skill: allocate safe directory.
            let directory = allocate_collision_dir(&cand.raw_dir_name, cand, &mut used_dirs_lower);
            groups.push(MergedPluginGroup {
                target: GroupTarget::NewSkill { directory },
                plugin_identity: cand.plugin_identity.clone(),
                raw_dir_name_lower: raw_lower,
                winner_idx: idx,
                member_indices: vec![idx],
            });
        }

        // Persist SSOT updates and compute authoritative new origin rows per ok_app.
        let now = Utc::now().timestamp();
        let mut new_origins_by_app: BTreeMap<String, Vec<SkillPluginOriginRow>> = BTreeMap::new();
        for app in &snapshot.ok_apps {
            new_origins_by_app.insert(app.clone(), Vec::new());
        }

        let mut resolved_group_ids: Vec<String> = Vec::with_capacity(groups.len());

        for group in &groups {
            let winner = &discovered[group.winner_idx];
            let skill_id = match &group.target {
                GroupTarget::NewSkill { directory } => {
                    let id = allocate_plugin_skill_id(directory, &mut used_ids);
                    let dest = ssot_dir.join(directory);
                    if let Err(err) = stage_swap_ssot_dir(&ssot_dir, &winner.source_dir, &dest) {
                        warnings.push(format!(
                            "Failed to extract plugin skill '{directory}' from {}: {err}",
                            winner.origin.id
                        ));
                        resolved_group_ids.push(String::new());
                        continue;
                    }
                    let installed = InstalledSkill {
                        id: id.clone(),
                        name: winner.name.clone(),
                        description: winner.description.clone(),
                        directory: directory.clone(),
                        repo_host: None,
                        repo_owner: None,
                        repo_name: None,
                        repo_branch: None,
                        readme_url: None,
                        apps: SkillApps::default(),
                        installed_at: now,
                        content_hash: Some(winner.source_hash.clone()),
                        updated_at: now,
                    };
                    if let Err(err) = db.save_skill(&installed) {
                        let _ = fs::remove_dir_all(&dest);
                        warnings.push(format!("Failed to save plugin skill '{id}': {err}"));
                        resolved_group_ids.push(String::new());
                        continue;
                    }
                    if let Err(err) = db.record_skill_plugin_origin(
                        &id,
                        &plugin_source_tag(&winner.origin),
                        winner.origin.version.as_deref(),
                        Some(&winner.source_hash),
                    ) {
                        warnings.push(format!(
                            "Failed to record plugin origin metadata for '{id}': {err}"
                        ));
                    }
                    id
                }
                GroupTarget::ExistingSkill {
                    skill_id,
                    directory,
                } => {
                    let Some(existing) = existing_skills.get(skill_id) else {
                        resolved_group_ids.push(String::new());
                        continue;
                    };
                    let state = existing_states.get(skill_id);
                    let is_repo_skill = existing.repo_owner.is_some();
                    let dest = ssot_dir.join(directory);
                    let is_protected = state.is_some_and(|s| s.modified || s.local_override)
                        || is_skill_locally_modified(existing, state, &dest);

                    if !is_repo_skill {
                        if is_protected {
                            // Preserve original baseline_hash and SSOT contents;
                            // only record latest observed upstream hash & plugin version.
                            let fallback_baseline = state
                                .and_then(|s| s.baseline_hash.as_deref())
                                .or(existing.content_hash.as_deref());
                            if state.is_none_or(|s| !s.modified && !s.local_override) {
                                let _ = db.mark_skill_modified(skill_id, fallback_baseline);
                            }
                            let _ =
                                db.record_skill_upstream_hash(skill_id, Some(&winner.source_hash));
                            let _ = db.update_skill_plugin_version(
                                skill_id,
                                winner.origin.version.as_deref(),
                            );
                            // Ensure plugin_source stays recorded if missing.
                            if state.is_none_or(|s| !s.is_plugin()) {
                                let _ = db.record_skill_plugin_origin(
                                    skill_id,
                                    &plugin_source_tag(&winner.origin),
                                    winner.origin.version.as_deref(),
                                    None,
                                );
                            }
                        } else {
                            let current_hash =
                                existing.content_hash.as_deref().filter(|_| dest.is_dir());
                            let needs_refresh =
                                current_hash != Some(winner.source_hash.as_str()) || !dest.is_dir();
                            if needs_refresh {
                                // Snapshot verified non-origin target deployments against the
                                // pre-refresh SSOT baseline BEFORE swapping SSOT so legitimate
                                // prior copies update while foreign/hand-edited copies survive.
                                let current_origin_apps: HashSet<String> = group
                                    .member_indices
                                    .iter()
                                    .map(|&m| discovered[m].origin.app.clone())
                                    .collect();
                                let old_ssot_exists = dest.is_dir() && !Self::is_symlink(&dest);
                                let old_pi_hash = if old_ssot_exists {
                                    Self::compute_pi_deployment_hash(&dest).ok()
                                } else {
                                    None
                                };
                                let mut refresh_targets: Vec<(
                                    AppType,
                                    PathBuf,
                                    tempfile::TempDir,
                                )> = Vec::new();
                                for app in Self::detect_installed_compatible_apps() {
                                    if current_origin_apps.contains(app.as_str())
                                        || !existing.apps.is_enabled_for(&app)
                                    {
                                        continue;
                                    }
                                    let Ok(app_dir) =
                                        Self::get_distinct_app_skills_dir(&ssot_dir, &app)
                                    else {
                                        continue;
                                    };
                                    let target_dest = app_dir.join(directory);
                                    let target_is_symlink = Self::is_symlink(&target_dest);
                                    let target_exists = target_dest.exists() || target_is_symlink;

                                    if target_is_symlink {
                                        if !Self::is_symlink_to_ssot(&target_dest, &ssot_dir) {
                                            warnings.push(format!(
                                                "Preserved foreign symlink for '{}' in {}",
                                                directory,
                                                app.as_str()
                                            ));
                                            continue;
                                        }
                                        let points_to_this = fs::read_link(&target_dest)
                                            .ok()
                                            .map(|link| {
                                                if link.is_absolute() {
                                                    link
                                                } else {
                                                    target_dest
                                                        .parent()
                                                        .map(|p| p.join(&link))
                                                        .unwrap_or(link)
                                                }
                                            })
                                            .is_some_and(|resolved| {
                                                Self::link_points_to_managed_copy(&resolved, &dest)
                                            });
                                        if !points_to_this {
                                            warnings.push(format!(
                                                "Preserved foreign symlink for '{}' in {}",
                                                directory,
                                                app.as_str()
                                            ));
                                            continue;
                                        }
                                        // Managed symlinks already reflect SSOT live unless this
                                        // target requires Copy mode.
                                        if Self::effective_sync_method(&app, &target_dest)
                                            != SyncMethod::Copy
                                        {
                                            continue;
                                        }
                                    } else if target_exists {
                                        if !target_dest.is_dir() {
                                            warnings.push(format!(
                                                "Preserved non-directory file for '{}' in {}",
                                                directory,
                                                app.as_str()
                                            ));
                                            continue;
                                        }
                                        let Some(expected) = old_pi_hash.as_deref() else {
                                            warnings.push(format!(
                                                "Skipped refreshing '{}' in {} because prior baseline hash could not be verified",
                                                directory,
                                                app.as_str()
                                            ));
                                            continue;
                                        };
                                        let matches =
                                            Self::compute_pi_deployment_hash(&target_dest)
                                                .is_ok_and(|cur| cur == expected);
                                        if !matches {
                                            warnings.push(format!(
                                                "Preserved modified or unrelated copy for '{}' in {}",
                                                directory,
                                                app.as_str()
                                            ));
                                            continue;
                                        }
                                    }

                                    let Some(parent) = target_dest.parent() else {
                                        continue;
                                    };
                                    if fs::create_dir_all(parent).is_err() {
                                        continue;
                                    }
                                    match tempfile::Builder::new()
                                        .prefix(".plugin-refresh-copy-")
                                        .tempdir_in(parent)
                                        .map_err(anyhow::Error::from)
                                        .and_then(|stage| {
                                            copy_dir_no_follow(
                                                &winner.source_dir,
                                                &stage.path().join("new"),
                                            )?;
                                            Ok(stage)
                                        }) {
                                        Ok(stage) => {
                                            refresh_targets.push((app, target_dest, stage))
                                        }
                                        Err(err) => warnings.push(format!(
                                            "Failed to stage refresh '{}' in {}: {err}",
                                            directory,
                                            app.as_str()
                                        )),
                                    }
                                }

                                if let Err(err) =
                                    stage_swap_ssot_dir(&ssot_dir, &winner.source_dir, &dest)
                                {
                                    warnings.push(format!(
                                        "Failed to refresh plugin skill '{directory}': {err}"
                                    ));
                                } else {
                                    let updated = InstalledSkill {
                                        name: winner.name.clone(),
                                        description: winner.description.clone(),
                                        content_hash: Some(winner.source_hash.clone()),
                                        updated_at: now,
                                        ..existing.clone()
                                    };
                                    let _ = db.update_skill_metadata(&updated);
                                    let _ = db.record_skill_plugin_origin(
                                        skill_id,
                                        &plugin_source_tag(&winner.origin),
                                        winner.origin.version.as_deref(),
                                        Some(&winner.source_hash),
                                    );
                                    for (app, target_dest, stage) in refresh_targets {
                                        if let Err(err) = swap_staged_target_preserving_link(
                                            &target_dest,
                                            stage.path(),
                                        ) {
                                            warnings.push(format!(
                                                "Failed to refresh '{}' in {}: {err}",
                                                updated.directory,
                                                app.as_str()
                                            ));
                                        }
                                    }
                                }
                            } else {
                                let _ = db.record_skill_plugin_origin(
                                    skill_id,
                                    &plugin_source_tag(&winner.origin),
                                    winner.origin.version.as_deref(),
                                    Some(&winner.source_hash),
                                );
                            }
                        }
                    }
                    skill_id.clone()
                }
            };

            for &m_idx in &group.member_indices {
                let member = &discovered[m_idx];
                let row = SkillPluginOriginRow {
                    skill_id: skill_id.clone(),
                    app: member.origin.app.clone(),
                    plugin_id: member.origin.id.clone(),
                    plugin_name: member.origin.name.clone(),
                    plugin_version: member.origin.version.clone(),
                    install_path: member.origin.install_path.clone(),
                    skill_rel_path: member.skill_rel_path.clone(),
                    enabled: true,
                    updated_at: now,
                };
                new_origins_by_app
                    .entry(row.app.clone())
                    .or_default()
                    .push(row);
            }
            resolved_group_ids.push(skill_id);
        }

        // Preserve disabled status for previously tracked origins whose plugin is
        // still installed in an authoritative `ok_app` with `enabled == false`,
        // AND preserve prior valid origins for enabled plugins whose install path
        // is transiently unresolved.
        let disabled_keys: HashSet<(String, String)> = snapshot
            .plugins
            .iter()
            .filter(|p| !p.enabled && snapshot.ok_apps.contains(&p.app))
            .map(|p| (p.app.clone(), p.id.clone()))
            .collect();
        for old_row in &existing_origins {
            if !snapshot.ok_apps.contains(&old_row.app) {
                continue;
            }
            let key = (old_row.app.clone(), old_row.plugin_id.clone());
            if disabled_keys.contains(&key) {
                let bucket = new_origins_by_app.entry(old_row.app.clone()).or_default();
                let already = bucket.iter().any(|r| {
                    r.skill_id == old_row.skill_id
                        && r.plugin_id == old_row.plugin_id
                        && r.skill_rel_path == old_row.skill_rel_path
                });
                if !already {
                    bucket.push(SkillPluginOriginRow {
                        enabled: false,
                        updated_at: now,
                        ..old_row.clone()
                    });
                }
            } else if unresolved_enabled_plugins.contains(&key) {
                let bucket = new_origins_by_app.entry(old_row.app.clone()).or_default();
                let already = bucket.iter().any(|r| {
                    r.skill_id == old_row.skill_id
                        && r.plugin_id == old_row.plugin_id
                        && r.skill_rel_path == old_row.skill_rel_path
                });
                if !already {
                    bucket.push(old_row.clone());
                }
            }
        }

        // Commit origin tables only for authoritative `ok_apps`.
        for app in &snapshot.ok_apps {
            let rows = new_origins_by_app
                .get(app)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if let Err(err) = db.replace_skill_plugin_origins_for_app(app, rows) {
                warnings.push(format!("Failed to persist plugin origins for {app}: {err}"));
            }
        }

        // Phase 3: remove verified duplicate CC-owned deployments on enabled origin apps.
        let enabled_origin_apps = db.get_all_enabled_plugin_apps()?;
        let all_skills = db.get_all_installed_skills()?;
        for (skill_id, origin_app_ids) in &enabled_origin_apps {
            let Some(mut skill) = all_skills.get(skill_id).cloned() else {
                continue;
            };
            let mut apps_changed = false;
            for app_id in origin_app_ids {
                let Ok(app_type) = AppType::from_str(app_id) else {
                    continue;
                };
                if !Self::is_sync_managed_app(&app_type) {
                    continue;
                }
                if skill.apps.is_enabled_for(&app_type) {
                    skill.apps.set_enabled_for(&app_type, false);
                    apps_changed = true;
                }
                let _ =
                    remove_verified_origin_deployment(&ssot_dir, &skill, &app_type, &mut warnings);
            }
            if apps_changed {
                if let Err(err) = db.update_skill_apps(skill_id, &skill.apps) {
                    warnings.push(format!(
                        "Failed to clear duplicate origin app flags for '{skill_id}': {err}"
                    ));
                }
            }
        }

        // Phase 4: auto-sync / explicit sync-all-now for non-hidden skills.
        let auto_sync = db.get_skill_auto_sync_enabled()?;
        if auto_sync || force_sync_all {
            let installed_apps = Self::detect_installed_compatible_apps();
            let current_skills = db.get_all_installed_skills()?;
            let all_states = db.get_all_skill_local_states()?;
            let all_plugin_apps = db.get_all_enabled_plugin_apps()?;
            let all_exceptions = db.get_all_skill_sync_exceptions()?;

            let app_dirs: Vec<(AppType, PathBuf)> = installed_apps
                .into_iter()
                .filter_map(|app| {
                    let dir = Self::get_distinct_app_skills_dir(&ssot_dir, &app).ok()?;
                    Some((app, dir))
                })
                .collect();

            let mut work_items: Vec<(String, String, AppType)> = Vec::new();
            for (skill_id, skill) in &current_skills {
                if all_states.get(skill_id).is_some_and(|s| s.hidden) {
                    continue;
                }
                let Ok(directory) = Self::require_valid_directory(&skill.directory) else {
                    continue;
                };
                let plugin_apps = all_plugin_apps.get(skill_id);
                let excluded_apps = all_exceptions.get(skill_id);
                for (app, app_dir) in &app_dirs {
                    let app_id = app.as_str();
                    if plugin_apps.is_some_and(|set| set.contains(app_id))
                        || excluded_apps.is_some_and(|set| set.contains(app_id))
                    {
                        continue;
                    }
                    let dest = app_dir.join(&directory);
                    let exists = dest.exists() || Self::is_symlink(&dest);
                    if skill.apps.is_enabled_for(app) && exists {
                        continue;
                    }
                    work_items.push((skill_id.clone(), directory.clone(), app.clone()));
                }
            }

            let sync_outcomes: Vec<(String, AppType, Option<String>)> = if work_items.len() <= 1 {
                work_items
                    .into_iter()
                    .map(|(skill_id, directory, app)| {
                        let warning = Self::sync_one_eligible_target(&ssot_dir, &directory, &app);
                        (skill_id, app, warning)
                    })
                    .collect()
            } else {
                let worker_count = 4.min(work_items.len());
                let chunk_size = work_items.len().div_ceil(worker_count);
                std::thread::scope(|scope| {
                    let handles: Vec<_> = work_items
                        .chunks(chunk_size)
                        .map(|chunk| {
                            let ssot_ref = &ssot_dir;
                            scope.spawn(move || {
                                chunk
                                    .iter()
                                    .map(|(skill_id, directory, app)| {
                                        let warning = Self::sync_one_eligible_target(
                                            ssot_ref, directory, app,
                                        );
                                        (skill_id.clone(), app.clone(), warning)
                                    })
                                    .collect::<Vec<_>>()
                            })
                        })
                        .collect();
                    let mut out = Vec::new();
                    for handle in handles {
                        if let Ok(part) = handle.join() {
                            out.extend(part);
                        }
                    }
                    out
                })
            };

            let mut updated_skills: HashMap<String, InstalledSkill> = HashMap::new();
            for (skill_id, app, warning) in sync_outcomes {
                if let Some(msg) = warning {
                    warnings.push(msg);
                    continue;
                }
                let entry = updated_skills
                    .entry(skill_id.clone())
                    .or_insert_with(|| current_skills[&skill_id].clone());
                if !entry.apps.is_enabled_for(&app) {
                    entry.apps.set_enabled_for(&app, true);
                }
            }
            for (skill_id, skill) in updated_skills {
                if skill.apps != current_skills[&skill_id].apps {
                    db.update_skill_apps(&skill_id, &skill.apps)?;
                }
            }
        }

        let _ = resolved_group_ids;
        let warnings_opt = if force_sync_all || !warnings.is_empty() {
            Some(warnings)
        } else {
            None
        };
        Self::build_sync_status_unlocked(db, warnings_opt)
    }

    fn sync_one_eligible_target(ssot_dir: &Path, directory: &str, app: &AppType) -> Option<String> {
        let app_id = app.as_str();
        let Ok(app_dir) = Self::get_distinct_app_skills_dir(ssot_dir, app) else {
            return None;
        };
        let dest = app_dir.join(directory);
        let exists = dest.exists() || Self::is_symlink(&dest);
        if exists && !Self::is_own_deployment(ssot_dir, &dest, directory, app) {
            return Some(format!(
                "Skipped syncing '{directory}' to {app_id} because an unrelated directory already exists"
            ));
        }
        if let Err(err) = Self::sync_to_app_dir(directory, app) {
            return Some(format!("Failed to sync '{directory}' to {app_id}: {err}"));
        }
        None
    }

    fn sync_eligible_apps_for_skill_unlocked(
        db: &Arc<Database>,
        skill_id: &str,
        installed_apps: &[AppType],
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        let Some(mut skill) = db.get_installed_skill(skill_id)? else {
            return Ok(());
        };
        if db
            .get_skill_local_state(skill_id)?
            .is_some_and(|s| s.hidden)
        {
            return Ok(());
        }
        let Ok(directory) = Self::require_valid_directory(&skill.directory) else {
            return Ok(());
        };
        let ssot_dir = Self::get_ssot_dir()?;
        let plugin_apps = Self::enabled_plugin_apps_for(db, skill_id);
        let excluded_apps = db.get_skill_sync_exceptions(skill_id)?;
        let mut changed = false;

        for app in installed_apps {
            let app_id = app.as_str();
            if plugin_apps.contains(app_id) || excluded_apps.contains(app_id) {
                continue;
            }
            let Ok(app_dir) = Self::get_distinct_app_skills_dir(&ssot_dir, app) else {
                continue;
            };
            let dest = app_dir.join(&directory);
            let exists = dest.exists() || Self::is_symlink(&dest);
            if skill.apps.is_enabled_for(app) && exists {
                continue;
            }
            if exists && !Self::is_own_deployment(&ssot_dir, &dest, &directory, app) {
                warnings.push(format!(
                    "Skipped syncing '{}' to {} because an unrelated directory already exists",
                    directory, app_id
                ));
                continue;
            }
            match Self::sync_to_app_dir(&directory, app) {
                Ok(()) => {
                    if !skill.apps.is_enabled_for(app) {
                        skill.apps.set_enabled_for(app, true);
                        changed = true;
                    }
                }
                Err(err) => {
                    warnings.push(format!(
                        "Failed to sync '{}' to {}: {err}",
                        directory, app_id
                    ));
                }
            }
        }
        if changed {
            db.update_skill_apps(skill_id, &skill.apps)?;
        }
        Ok(())
    }

    // ========== C01 Integration: Plugin Update Preview & Confirm ==========

    fn resolve_best_plugin_origin(
        db: &Arc<Database>,
        skill_id: &str,
    ) -> Result<(SkillPluginOriginRow, PathBuf)> {
        let mut rows: Vec<SkillPluginOriginRow> = db
            .get_skill_plugin_origins(skill_id)?
            .into_iter()
            .filter(|r| r.enabled)
            .collect();
        rows.sort_by(|a, b| {
            compare_plugin_versions(b.plugin_version.as_deref(), a.plugin_version.as_deref())
                .then_with(|| a.app.cmp(&b.app))
                .then_with(|| a.plugin_id.cmp(&b.plugin_id))
                .then_with(|| a.skill_rel_path.cmp(&b.skill_rel_path))
        });

        for row in rows {
            let Some(_app) = plugin_app_from_id(&row.app) else {
                continue;
            };
            let record = PluginOriginRecord {
                id: row.plugin_id.clone(),
                name: row.plugin_name.clone(),
                version: row.plugin_version.clone(),
                app: row.app.clone(),
                enabled: row.enabled,
                install_path: row.install_path.clone(),
            };
            let Some(root) = resolve_plugin_root(&record) else {
                continue;
            };
            if let Ok(skill_dir) = resolve_verified_source_dir_in_plugin(&root, &row.skill_rel_path)
            {
                return Ok((row, skill_dir));
            }
        }

        Err(anyhow!(
            "No readable enabled plugin source found for skill '{skill_id}'"
        ))
    }

    /// Preview upstream plugin diff against the local SSOT copy (read-only).
    pub(super) fn preview_plugin_update(
        db: &Arc<Database>,
        id: &str,
    ) -> Result<SkillUpdatePreview> {
        let (_origin, source_dir) = {
            let _state_guard = skill_state_read_guard();
            Self::resolve_best_plugin_origin(db, id)?
        };
        Self::preview_plugin_update_from_dir(db, id, &source_dir)
    }

    /// Preview a plugin update from an explicit read-only source directory.
    pub fn preview_plugin_update_from_dir(
        db: &Arc<Database>,
        id: &str,
        source_dir: &Path,
    ) -> Result<SkillUpdatePreview> {
        let _state_guard = skill_state_read_guard();
        let skill = db
            .get_installed_skill(id)?
            .ok_or_else(|| anyhow!("Skill not found: {id}"))?;
        let ssot_dir = Self::get_ssot_dir()?;
        let local_dir = resolve_verified_skill_dir(&ssot_dir, &skill.directory)?;
        if !is_regular_non_symlink_file(&source_dir.join("SKILL.md")) {
            return Err(anyhow!(
                "Plugin skill source is missing SKILL.md: {}",
                source_dir.display()
            ));
        }

        let before = read_skill_md_lossy(&local_dir);
        let after = read_skill_md_lossy(source_dir);
        let files = diff_skill_dirs(&local_dir, source_dir)?;
        let revision = compute_workspace_revision(&local_dir)?;
        let source_revision = compute_workspace_revision(source_dir)?;

        Ok(SkillUpdatePreview {
            before,
            after,
            files,
            revision,
            source_revision,
        })
    }

    /// Confirm and apply a previously previewed plugin skill update if both local
    /// and plugin source revisions still match.
    pub(super) fn confirm_plugin_update(
        db: &Arc<Database>,
        id: &str,
        revision: &str,
        source_revision: &str,
    ) -> Result<()> {
        let (origin, source_dir) = {
            let _state_guard = skill_state_read_guard();
            Self::resolve_best_plugin_origin(db, id)?
        };
        Self::confirm_plugin_update_from_dir(
            db,
            id,
            &source_dir,
            origin.plugin_version.as_deref(),
            revision,
            source_revision,
        )
    }

    /// Apply a guarded plugin skill update from an explicit read-only source directory.
    pub fn confirm_plugin_update_from_dir(
        db: &Arc<Database>,
        id: &str,
        source_dir: &Path,
        applied_version: Option<&str>,
        revision: &str,
        source_revision: &str,
    ) -> Result<()> {
        let _state_guard = skill_state_write_guard();
        let skill = db
            .get_installed_skill(id)?
            .ok_or_else(|| anyhow!("Skill not found: {id}"))?;
        let directory = validate_editor_directory(&skill.directory)?;
        let ssot_dir = Self::get_ssot_dir()?;
        let local_dir = resolve_verified_skill_dir(&ssot_dir, &directory)?;

        let actual_local_rev = compute_workspace_revision(&local_dir)?;
        if actual_local_rev != revision {
            return Err(anyhow!(
                "Revision conflict: local skill '{id}' changed after preview; reload diff before updating"
            ));
        }
        if !is_regular_non_symlink_file(&source_dir.join("SKILL.md")) {
            return Err(anyhow!(
                "Plugin skill source is missing SKILL.md: {}",
                source_dir.display()
            ));
        }
        let actual_source_rev = compute_workspace_revision(source_dir)?;
        if actual_source_rev != source_revision {
            return Err(anyhow!(
                "Revision conflict: plugin source for '{id}' changed after preview; reload diff before updating"
            ));
        }

        let origin_apps = Self::enabled_plugin_apps_for(db, id);
        let copy_targets =
            plan_copy_resync_targets_excluding(&skill, &ssot_dir, &local_dir, &origin_apps)?;

        let ssot_staging = tempfile::Builder::new()
            .prefix(".plugin-update-ssot-")
            .tempdir_in(&ssot_dir)?;
        let staged_new = ssot_staging.path().join("new");
        copy_dir_no_follow(source_dir, &staged_new)?;
        let skill_md = staged_new.join("SKILL.md");
        if !is_regular_non_symlink_file(&skill_md) {
            return Err(anyhow!(
                "Plugin skill source is missing SKILL.md: {}",
                source_dir.display()
            ));
        }

        let (new_name, new_description) = Self::read_skill_name_desc(&skill_md, &directory);
        let new_hash = Self::compute_dir_hash(&staged_new)?;
        let now = Utc::now().timestamp();

        let mut staged_copies = Vec::with_capacity(copy_targets.len());
        for target in copy_targets {
            let parent = target
                .dest
                .parent()
                .ok_or_else(|| anyhow!("Invalid skill destination: {}", target.dest.display()))?;
            fs::create_dir_all(parent)?;
            let copy_stage = tempfile::Builder::new()
                .prefix(".plugin-update-copy-")
                .tempdir_in(parent)?;
            copy_dir_no_follow(&staged_new, &copy_stage.path().join("new"))?;
            staged_copies.push((target.app, target.dest, copy_stage));
        }

        let prev_state = db.get_skill_local_state(id)?;
        let ssot_old = ssot_staging.path().join("old");
        fs::rename(&local_dir, &ssot_old)?;
        if let Err(err) = fs::rename(&staged_new, &local_dir) {
            let _ = fs::rename(&ssot_old, &local_dir);
            return Err(err.into());
        }

        let updated_skill = InstalledSkill {
            name: new_name,
            description: new_description,
            content_hash: Some(new_hash.clone()),
            updated_at: now,
            ..skill.clone()
        };

        let mut swapped_copies = 0usize;
        let commit_res = (|| -> Result<()> {
            if !db.update_skill_metadata(&updated_skill)? {
                return Err(anyhow!("Skill no longer installed: {id}"));
            }
            db.clear_skill_modified_after_update(id, Some(&new_hash))?;
            if let Some(version) = applied_version {
                db.update_skill_plugin_version(id, Some(version))?;
            }
            for (_, dest, copy_stage) in &staged_copies {
                if swap_staged_target_preserving_link(dest, copy_stage.path())? {
                    swapped_copies += 1;
                }
            }
            Ok(())
        })();

        if let Err(err) = commit_res {
            for (_, dest, copy_stage) in staged_copies[..swapped_copies].iter().rev() {
                rollback_swapped_target(dest, copy_stage.path());
            }
            let _ = db.update_skill_metadata(&skill);
            match prev_state {
                Some(prev) => {
                    let _ = db.upsert_skill_local_state(&prev);
                }
                None => {
                    let _ = db.delete_skill_local_state(id);
                }
            }
            let _ = Self::remove_path(&local_dir);
            let _ = fs::rename(&ssot_old, &local_dir);
            return Err(err);
        }

        // Keep origin apps free of duplicate CC-owned deployments.
        let origin_apps = Self::enabled_plugin_apps_for(db, id);
        let mut warnings = Vec::new();
        for app_id in origin_apps {
            if let Ok(app_type) = AppType::from_str(&app_id) {
                let _ = remove_verified_origin_deployment(
                    &ssot_dir,
                    &updated_skill,
                    &app_type,
                    &mut warnings,
                );
            }
        }
        for warning in warnings {
            log::warn!("{warning}");
        }
        Ok(())
    }
}

fn state_or_disk_hash(
    ssot_dir: &Path,
    skill: &InstalledSkill,
    state: Option<&SkillLocalState>,
) -> Option<String> {
    if let Some(h) = state.and_then(|s| s.baseline_hash.as_deref()) {
        return Some(h.to_string());
    }
    if let Some(h) = skill.content_hash.as_deref() {
        return Some(h.to_string());
    }
    let dir = ssot_dir.join(&skill.directory);
    if dir.is_dir() {
        SkillService::compute_dir_hash(&dir).ok()
    } else {
        None
    }
}
