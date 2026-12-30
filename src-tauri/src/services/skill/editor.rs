//! Skill workspace editor CRUD, path guards, copy resync, protected updates,
//! and permanent deletion.

use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_EDITOR_FILE_BYTES: u64 = 1024 * 1024;
const MAX_EDITOR_TOTAL_WRITE_BYTES: usize = 4 * 1024 * 1024;
const MAX_EDITOR_FILE_COUNT: usize = 500;
const MAX_EDITOR_PATH_LEN: usize = 240;
const MAX_EDITOR_SEGMENT_LEN: usize = 128;
const MAX_EDITOR_PATH_DEPTH: usize = 16;

/// Shared local skill state stored in `skill_local_state`, keyed by `skills.id`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillLocalState {
    pub skill_id: String,
    pub modified: bool,
    pub local_override: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_hash: Option<String>,
    pub hidden: bool,
    pub updated_at: i64,
}

impl SkillLocalState {
    pub fn is_plugin(&self) -> bool {
        self.plugin_source
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }
}

/// Workspace snapshot returned to the Skill editor UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillWorkspace {
    pub id: String,
    pub directory: String,
    pub name: String,
    pub description: String,
    pub files: Vec<String>,
    pub modified: bool,
    pub plugin: bool,
    pub local_override: bool,
    pub revision: String,
}

/// Single file write operation inside a workspace save transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillWorkspaceFileWrite {
    pub path: String,
    pub content: String,
}

/// Request payload for creating (`id: None`) or editing (`id: Some`) a Skill workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillWorkspaceSaveRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub directory: String,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub writes: Vec<SkillWorkspaceFileWrite>,
    #[serde(default)]
    pub deletes: Vec<String>,
}

/// Diff preview payload for confirming an upstream update on a Skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdatePreview {
    pub before: String,
    pub after: String,
    pub files: Vec<String>,
    pub revision: String,
    pub source_revision: String,
}

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn validate_safe_segment(segment: &str, label: &str) -> Result<()> {
    if segment.is_empty() || segment == "." || segment == ".." {
        return Err(anyhow!("Invalid {label}: {segment:?}"));
    }
    if segment.len() > MAX_EDITOR_SEGMENT_LEN {
        return Err(anyhow!("{label} is too long: {segment:?}"));
    }
    if segment.eq_ignore_ascii_case(".git") {
        return Err(anyhow!("Access to .git is not allowed: {segment:?}"));
    }
    if segment.starts_with(' ') || segment.ends_with([' ', '.']) {
        return Err(anyhow!(
            "Unsafe leading/trailing whitespace or dot in {label}: {segment:?}"
        ));
    }
    if segment.chars().any(|c| {
        c.is_ascii_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        return Err(anyhow!("Unsafe character in {label}: {segment:?}"));
    }
    if is_windows_reserved_name(segment) {
        return Err(anyhow!("Reserved filename in {label}: {segment:?}"));
    }
    Ok(())
}

pub(super) fn validate_editor_directory(directory: &str) -> Result<String> {
    let valid = SkillService::require_valid_directory(directory)?;
    validate_safe_segment(&valid, "skill directory")?;
    Ok(valid)
}

pub(super) fn validate_editor_relative_path(raw: &str) -> Result<String> {
    if raw.is_empty() || raw.len() > MAX_EDITOR_PATH_LEN {
        return Err(anyhow!("Invalid file path: {raw:?}"));
    }
    if raw.contains('\\') || raw.starts_with('/') || raw.ends_with('/') {
        return Err(anyhow!(
            "Invalid file path (use safe relative POSIX path): {raw:?}"
        ));
    }
    let segments: Vec<&str> = raw.split('/').collect();
    if segments.len() > MAX_EDITOR_PATH_DEPTH {
        return Err(anyhow!("File path nesting is too deep: {raw:?}"));
    }
    for segment in &segments {
        validate_safe_segment(segment, "file path segment")?;
    }
    Ok(raw.to_string())
}

fn ensure_no_symlink_in_ancestors(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut current = root.to_path_buf();
    for segment in relative.split('/') {
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(anyhow!(
                        "Refusing to follow symlink or junction inside skill workspace: {relative}"
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(anyhow!(
                    "Failed to inspect workspace path {relative}: {err}"
                ));
            }
        }
    }
    Ok(current)
}

fn ensure_strictly_within(base: &Path, target: &Path, label: &str) -> Result<()> {
    let canonical_base = base
        .canonicalize()
        .with_context(|| format!("Failed to resolve {label} root: {}", base.display()))?;
    let canonical_target = target
        .canonicalize()
        .with_context(|| format!("Failed to resolve {label}: {}", target.display()))?;
    if !canonical_target.starts_with(&canonical_base) {
        return Err(anyhow!(
            "Path escapes managed skill directory: {}",
            target.display()
        ));
    }
    Ok(())
}

pub(super) fn resolve_verified_skill_dir(ssot_dir: &Path, directory: &str) -> Result<PathBuf> {
    let directory = SkillService::require_valid_directory(directory)?;
    let skill_dir = ssot_dir.join(&directory);
    let meta = fs::symlink_metadata(&skill_dir)
        .with_context(|| format!("Skill directory not found in SSOT: {directory}"))?;
    if meta.file_type().is_symlink() {
        return Err(anyhow!(
            "Refusing to operate on symlinked skill directory in SSOT: {directory}"
        ));
    }
    if !meta.is_dir() {
        return Err(anyhow!(
            "Skill path in SSOT is not a directory: {directory}"
        ));
    }
    ensure_strictly_within(ssot_dir, &skill_dir, "SSOT")?;
    Ok(skill_dir)
}

fn is_binary_bytes(bytes: &[u8]) -> bool {
    bytes.contains(&0)
}

fn validate_write_content(path: &str, content: &str, total_bytes: &mut usize) -> Result<()> {
    let len = content.len();
    if len as u64 > MAX_EDITOR_FILE_BYTES {
        return Err(anyhow!(
            "File exceeds maximum editor size ({MAX_EDITOR_FILE_BYTES} bytes): {path}"
        ));
    }
    *total_bytes = total_bytes
        .checked_add(len)
        .ok_or_else(|| anyhow!("Workspace save payload size overflow"))?;
    if *total_bytes > MAX_EDITOR_TOTAL_WRITE_BYTES {
        return Err(anyhow!(
            "Workspace save exceeds total size limit ({MAX_EDITOR_TOTAL_WRITE_BYTES} bytes)"
        ));
    }
    if is_binary_bytes(content.as_bytes()) {
        return Err(anyhow!(
            "Binary content is not allowed in text file: {path}"
        ));
    }
    Ok(())
}

fn read_text_file_bounded(path: &Path, label: &str) -> Result<String> {
    let meta =
        fs::symlink_metadata(path).with_context(|| format!("Failed to access file: {label}"))?;
    if meta.file_type().is_symlink() {
        return Err(anyhow!("Refusing to read symlinked file: {label}"));
    }
    if !meta.is_file() {
        return Err(anyhow!("Path is not a regular file: {label}"));
    }
    if meta.len() > MAX_EDITOR_FILE_BYTES {
        return Err(anyhow!(
            "File exceeds maximum editor size ({MAX_EDITOR_FILE_BYTES} bytes): {label}"
        ));
    }
    let bytes = fs::read(path).with_context(|| format!("Failed to read file: {label}"))?;
    if is_binary_bytes(&bytes) {
        return Err(anyhow!("Binary file cannot be opened as text: {label}"));
    }
    String::from_utf8(bytes).map_err(|_| anyhow!("File is not valid UTF-8 text: {label}"))
}

fn collect_workspace_files_recursive(
    base: &Path,
    current: &Path,
    out: &mut Vec<String>,
    reject_symlinks: bool,
) -> Result<()> {
    let entries = fs::read_dir(current)
        .with_context(|| format!("Failed to read directory: {}", current.display()))?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.eq_ignore_ascii_case(".git") {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            if reject_symlinks {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                return Err(anyhow!(
                    "Refusing to traverse symlink or junction in skill directory: {rel}"
                ));
            }
            continue;
        }
        if file_type.is_dir() {
            collect_workspace_files_recursive(base, &path, out, reject_symlinks)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if out.len() >= MAX_EDITOR_FILE_COUNT {
                return Err(anyhow!(
                    "Skill workspace exceeds maximum file count ({MAX_EDITOR_FILE_COUNT})"
                ));
            }
            out.push(rel);
        }
    }
    Ok(())
}

pub(super) fn list_workspace_files(skill_dir: &Path) -> Result<Vec<String>> {
    let mut files = Vec::new();
    collect_workspace_files_recursive(skill_dir, skill_dir, &mut files, false)?;
    files.sort();
    Ok(files)
}

/// Deterministic SHA-256 revision over all files in a skill directory.
/// Rejects symlinks/junctions so revisions never follow links outside SSOT.
pub(super) fn compute_workspace_revision(skill_dir: &Path) -> Result<String> {
    let mut files = Vec::new();
    collect_workspace_files_recursive(skill_dir, skill_dir, &mut files, true)?;
    files.sort();

    let mut hasher = Sha256::new();
    for rel in &files {
        let path = skill_dir.join(rel);
        let bytes =
            fs::read(&path).with_context(|| format!("Failed to hash workspace file: {rel}"))?;
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(b"\0");
        hasher.update(&bytes);
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn copy_dir_no_follow(src: &Path, dst: &Path) -> Result<()> {
    let src_meta = fs::symlink_metadata(src)
        .with_context(|| format!("Failed to inspect directory: {}", src.display()))?;
    if src_meta.file_type().is_symlink() {
        return Err(anyhow!(
            "Refusing to follow symlink while staging skill directory: {}",
            src.display()
        ));
    }
    if !src_meta.is_dir() {
        return Err(anyhow!(
            "Expected directory while staging skill: {}",
            src.display()
        ));
    }
    fs::create_dir_all(dst)?;
    let mut file_count = 0usize;
    copy_dir_no_follow_inner(src, dst, &mut file_count)
}

fn copy_dir_no_follow_inner(src: &Path, dst: &Path, file_count: &mut usize) -> Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.eq_ignore_ascii_case(".git") {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        let meta = fs::symlink_metadata(&src_path)?;
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            return Err(anyhow!(
                "Refusing to copy symlink or junction inside skill directory: {}",
                src_path.display()
            ));
        }
        if file_type.is_dir() {
            fs::create_dir_all(&dst_path)?;
            copy_dir_no_follow_inner(&src_path, &dst_path, file_count)?;
        } else if file_type.is_file() {
            *file_count += 1;
            if *file_count > MAX_EDITOR_FILE_COUNT {
                return Err(anyhow!(
                    "Skill workspace exceeds maximum file count ({MAX_EDITOR_FILE_COUNT})"
                ));
            }
            fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

fn remove_empty_parents(root: &Path, start: &Path) {
    let mut current = start.parent();
    while let Some(dir) = current {
        if dir == root || !dir.starts_with(root) {
            break;
        }
        match fs::read_dir(dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    break;
                }
                if fs::remove_dir(dir).is_err() {
                    break;
                }
                current = dir.parent();
            }
            Err(_) => break,
        }
    }
}

fn validate_save_operations(
    writes: &[SkillWorkspaceFileWrite],
    deletes: &[String],
    require_skill_md: bool,
) -> Result<(Vec<(String, String)>, Vec<String>)> {
    let mut validated_writes = Vec::with_capacity(writes.len());
    let mut validated_deletes = Vec::with_capacity(deletes.len());
    let mut write_keys: HashSet<String> = HashSet::new();
    let mut delete_keys: HashSet<String> = HashSet::new();
    let mut total_bytes = 0usize;
    let mut has_exact_skill_md = false;

    for write in writes {
        let rel = validate_editor_relative_path(&write.path)?;
        validate_write_content(&rel, &write.content, &mut total_bytes)?;
        let key = rel.to_ascii_lowercase();
        if !write_keys.insert(key) {
            return Err(anyhow!("Duplicate write path in request: {rel}"));
        }
        if rel == "SKILL.md" {
            has_exact_skill_md = true;
        }
        validated_writes.push((rel, write.content.clone()));
    }

    for del in deletes {
        let rel = validate_editor_relative_path(del)?;
        let key = rel.to_ascii_lowercase();
        if key == "skill.md" {
            return Err(anyhow!("SKILL.md cannot be deleted"));
        }
        if !delete_keys.insert(key.clone()) {
            return Err(anyhow!("Duplicate delete path in request: {rel}"));
        }
        if write_keys.contains(&key) {
            return Err(anyhow!(
                "Path cannot be both written and deleted in the same save: {rel}"
            ));
        }
        validated_deletes.push(rel);
    }

    // Reject file-vs-directory collisions among write paths (e.g. `foo` and `foo/bar.md`).
    for key in &write_keys {
        let mut cursor = key.as_str();
        while let Some((parent, _)) = cursor.rsplit_once('/') {
            if write_keys.contains(parent) {
                return Err(anyhow!(
                    "Conflicting file and directory paths in save request: {parent} vs {key}"
                ));
            }
            cursor = parent;
        }
    }

    if require_skill_md && !has_exact_skill_md {
        return Err(anyhow!("SKILL.md is required when creating a new skill"));
    }

    Ok((validated_writes, validated_deletes))
}

fn check_existing_collisions(
    staged_root: &Path,
    writes: &[(String, String)],
    deletes: &[String],
) -> Result<()> {
    // Delete targets first so replacing a file with a directory of the same name
    // (Wait: already disallowed if same key in both writes and deletes, and different
    // casing must remain safe).
    for rel in deletes {
        let target = ensure_no_symlink_in_ancestors(staged_root, rel)?;
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() {
                return Err(anyhow!("Refusing to delete symlink target: {rel}"));
            }
            if meta.is_dir() {
                return Err(anyhow!("Delete path is a directory, not a file: {rel}"));
            }
            fs::remove_file(&target)?;
            remove_empty_parents(staged_root, &target);
        }
    }

    for (rel, content) in writes {
        // Check no ancestor component is an existing regular file.
        let mut cursor = staged_root.to_path_buf();
        let parts: Vec<&str> = rel.split('/').collect();
        for (idx, part) in parts.iter().enumerate() {
            cursor.push(part);
            let is_last = idx + 1 == parts.len();
            match fs::symlink_metadata(&cursor) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(anyhow!("Refusing to traverse or overwrite symlink: {rel}"));
                    }
                    if is_last && meta.is_dir() {
                        return Err(anyhow!("Cannot write file over existing directory: {rel}"));
                    }
                    if !is_last && !meta.is_dir() {
                        return Err(anyhow!(
                            "Cannot create subdirectory under existing file: {rel}"
                        ));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    if !is_last {
                        fs::create_dir_all(&cursor)?;
                    }
                }
                Err(err) => {
                    return Err(anyhow!("Failed to inspect staging path {rel}: {err}"));
                }
            }
        }
        fs::write(&cursor, content.as_bytes())
            .with_context(|| format!("Failed to write file: {rel}"))?;
    }

    Ok(())
}

/// Diff two skill directories and return sorted relative paths of files that
/// were added, removed, or modified.
pub(super) fn diff_skill_dirs(before_dir: &Path, after_dir: &Path) -> Result<Vec<String>> {
    let before_files: BTreeSet<String> = list_workspace_files(before_dir)?.into_iter().collect();
    let after_files: BTreeSet<String> = list_workspace_files(after_dir)?.into_iter().collect();
    let mut changed = Vec::new();

    for rel in before_files.union(&after_files) {
        match (before_files.contains(rel), after_files.contains(rel)) {
            (true, false) | (false, true) => changed.push(rel.clone()),
            (true, true) => {
                let left = fs::read(before_dir.join(rel)).ok();
                let right = fs::read(after_dir.join(rel)).ok();
                if left != right {
                    changed.push(rel.clone());
                }
            }
            (false, false) => {}
        }
    }

    Ok(changed)
}

pub(super) fn read_skill_md_lossy(dir: &Path) -> String {
    let path = dir.join("SKILL.md");
    match fs::symlink_metadata(&path) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => {
            fs::read_to_string(&path).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// Returns true if a skill has been edited through the editor or diverges on
/// disk from its stored baseline hash.
pub(super) fn is_skill_locally_modified(
    skill: &InstalledSkill,
    local_state: Option<&SkillLocalState>,
    ssot_skill_dir: &Path,
) -> bool {
    if local_state.is_some_and(|state| state.modified || state.local_override) {
        return true;
    }

    let baseline = local_state
        .and_then(|state| state.baseline_hash.as_deref())
        .or(skill.content_hash.as_deref());
    let Some(baseline_hash) = baseline else {
        return false;
    };

    if !ssot_skill_dir.exists() && !SkillService::is_symlink(ssot_skill_dir) {
        return false;
    }
    if SkillService::is_symlink(ssot_skill_dir) || !ssot_skill_dir.is_dir() {
        return true;
    }

    match SkillService::compute_dir_hash(ssot_skill_dir) {
        Ok(current_hash) => current_hash != baseline_hash,
        Err(_) => true,
    }
}

pub(super) struct CopyTargetPlan {
    pub(super) app: AppType,
    pub(super) dest: PathBuf,
}

pub(super) fn plan_copy_resync_targets(
    skill: &InstalledSkill,
    ssot_dir: &Path,
    old_ssot_skill: &Path,
) -> Result<Vec<CopyTargetPlan>> {
    plan_copy_resync_targets_excluding(skill, ssot_dir, old_ssot_skill, &HashSet::new())
}

pub(super) fn plan_copy_resync_targets_excluding(
    skill: &InstalledSkill,
    ssot_dir: &Path,
    old_ssot_skill: &Path,
    skip_apps: &HashSet<String>,
) -> Result<Vec<CopyTargetPlan>> {
    let directory = &skill.directory;
    let old_pi_hash = SkillService::compute_pi_deployment_hash(old_ssot_skill).ok();
    let mut targets = Vec::new();

    for app in Feature::Skills.apps() {
        if !SkillService::is_sync_managed_app(&app)
            || !skill.apps.is_enabled_for(&app)
            || skip_apps.contains(app.as_str())
        {
            continue;
        }
        let app_dir = SkillService::get_distinct_app_skills_dir(ssot_dir, &app)?;
        let dest = app_dir.join(directory);

        if SkillService::is_symlink(&dest) {
            if SkillService::is_symlink_to_ssot(&dest, ssot_dir) {
                // Verify the symlink specifically targets this skill directory.
                if let Ok(target) = fs::read_link(&dest) {
                    let resolved = if target.is_absolute() {
                        target
                    } else {
                        dest.parent()
                            .map(|parent| parent.join(&target))
                            .unwrap_or(target)
                    };
                    if SkillService::link_points_to_managed_copy(&resolved, old_ssot_skill) {
                        // Replace managed links when the effective mode is Copy
                        // (e.g. Agy, WSL, or explicit Copy mode); otherwise the
                        // symlink already reflects the edited SSOT live.
                        if SkillService::effective_sync_method(&app, &dest) == SyncMethod::Copy {
                            targets.push(CopyTargetPlan { app, dest });
                        }
                        continue;
                    }
                }
            }
            return Err(anyhow!(
                "{} 中已存在指向外部位置的同名链接，拒绝覆盖: {directory}",
                app.display_name()
            ));
        }

        let effective = SkillService::effective_sync_method(&app, &dest);
        let is_real_copy = dest.exists() && dest.is_dir();
        let needs_copy = effective == SyncMethod::Copy || is_real_copy;
        if !needs_copy {
            continue;
        }

        if dest.exists() {
            if !dest.is_dir() {
                return Err(anyhow!(
                    "{} 中已存在同名非目录文件，拒绝覆盖: {directory}",
                    app.display_name()
                ));
            }
            let Some(expected) = old_pi_hash.as_deref() else {
                return Err(anyhow!(
                    "无法校验 {} 中的现有副本归属，拒绝覆盖: {directory}",
                    app.display_name()
                ));
            };
            let current = SkillService::compute_pi_deployment_hash(&dest).map_err(|err| {
                anyhow!(
                    "无法读取 {} 中的现有副本 ({directory})，拒绝覆盖: {err}",
                    app.display_name()
                )
            })?;
            if current != expected {
                return Err(anyhow!(
                    "{} 中已存在同名但内容不同的 Skill，拒绝覆盖: {directory}",
                    app.display_name()
                ));
            }
        }

        targets.push(CopyTargetPlan { app, dest });
    }

    Ok(targets)
}

/// Atomically move an existing destination (directory OR symlink/junction) into
/// `stage_dir/old` without following symlinks, then move `stage_dir/new` into `dest`.
/// Always returns `Ok(true)` once `dest` has been modified or staged aside so the
/// caller knows to roll back this entry on any subsequent error.
pub(super) fn swap_staged_target_preserving_link(dest: &Path, stage_dir: &Path) -> Result<bool> {
    let old_path = stage_dir.join("old");
    let new_path = stage_dir.join("new");
    let had_existing = dest.exists() || SkillService::is_symlink(dest);
    if had_existing {
        fs::rename(dest, &old_path).with_context(|| {
            format!(
                "Failed to stage existing target for rollback: {} -> {}",
                dest.display(),
                old_path.display()
            )
        })?;
    }
    if let Err(err) = fs::rename(&new_path, dest) {
        if had_existing {
            let _ = fs::rename(&old_path, dest);
        }
        return Err(err.into());
    }
    Ok(true)
}

/// Restore a destination swapped by [`swap_staged_target_preserving_link`].
/// Never follows symlinks when removing the replacement or restoring `old`.
pub(super) fn rollback_swapped_target(dest: &Path, stage_dir: &Path) {
    let old_path = stage_dir.join("old");
    if dest.exists() || SkillService::is_symlink(dest) {
        let _ = SkillService::remove_path(dest);
    }
    if old_path.exists() || SkillService::is_symlink(&old_path) {
        let _ = fs::rename(&old_path, dest);
    }
}

impl SkillService {
    // ========== B01 Integration Helpers ==========

    /// Returns `true` when `skill_id` has a recorded `plugin_source`.
    pub fn is_plugin_skill(db: &Arc<Database>, skill_id: &str) -> Result<bool> {
        Ok(db
            .get_skill_local_state(skill_id)?
            .is_some_and(|state| state.is_plugin()))
    }

    /// Returns `true` when `skill_id` has been locally overridden in SSOT.
    pub fn is_local_override(db: &Arc<Database>, skill_id: &str) -> Result<bool> {
        Ok(db
            .get_skill_local_state(skill_id)?
            .is_some_and(|state| state.local_override))
    }

    /// Returns `true` when plugin refresh may update this skill's SSOT copy.
    /// Hand-edited or locally overridden skills MUST be skipped until confirmed.
    pub fn can_refresh_from_plugin(db: &Arc<Database>, skill_id: &str) -> Result<bool> {
        Ok(db
            .get_skill_local_state(skill_id)?
            .is_none_or(|state| !state.modified && !state.local_override))
    }

    /// Record or refresh plugin provenance metadata while preserving any local
    /// edit, `local_override`, `hidden` flag, and original `baseline_hash`.
    pub fn record_plugin_origin(
        db: &Arc<Database>,
        skill_id: &str,
        plugin_source: &str,
        plugin_version: Option<&str>,
        baseline_hash: Option<&str>,
    ) -> Result<SkillLocalState> {
        Ok(db.record_skill_plugin_origin(skill_id, plugin_source, plugin_version, baseline_hash)?)
    }

    // ========== Workspace CRUD ==========

    /// Load workspace metadata and file listing for an installed Skill ID.
    pub fn get_workspace(db: &Arc<Database>, id: &str) -> Result<SkillWorkspace> {
        let _state_guard = skill_state_read_guard();
        let skill = db
            .get_installed_skill(id)?
            .ok_or_else(|| anyhow!("Skill not found: {id}"))?;
        let local_state = db.get_skill_local_state(id)?;
        let ssot_dir = Self::get_ssot_dir()?;
        let skill_dir = resolve_verified_skill_dir(&ssot_dir, &skill.directory)?;
        let files = list_workspace_files(&skill_dir)?;
        let revision = compute_workspace_revision(&skill_dir)?;
        let (parsed_name, parsed_desc) =
            Self::read_skill_name_desc(&skill_dir.join("SKILL.md"), &skill.directory);
        let plugin = local_state.as_ref().is_some_and(SkillLocalState::is_plugin);
        let modified = local_state.as_ref().is_some_and(|state| state.modified)
            || ((skill.repo_owner.is_some() || plugin)
                && is_skill_locally_modified(&skill, local_state.as_ref(), &skill_dir));
        let local_override = local_state
            .as_ref()
            .is_some_and(|state| state.local_override);

        Ok(SkillWorkspace {
            id: skill.id,
            directory: skill.directory,
            name: parsed_name,
            description: parsed_desc.unwrap_or_default(),
            files,
            modified,
            plugin,
            local_override,
            revision,
        })
    }

    /// Read a UTF-8 text file inside the verified SSOT directory for `id`.
    pub fn read_file(db: &Arc<Database>, id: &str, path: &str) -> Result<String> {
        let _state_guard = skill_state_read_guard();
        let rel = validate_editor_relative_path(path)?;
        let skill = db
            .get_installed_skill(id)?
            .ok_or_else(|| anyhow!("Skill not found: {id}"))?;
        let ssot_dir = Self::get_ssot_dir()?;
        let skill_dir = resolve_verified_skill_dir(&ssot_dir, &skill.directory)?;
        let file_path = ensure_no_symlink_in_ancestors(&skill_dir, &rel)?;
        if !file_path.exists() {
            return Err(anyhow!("File not found in skill workspace: {rel}"));
        }
        ensure_strictly_within(&skill_dir, &file_path, "skill workspace")?;
        read_text_file_bounded(&file_path, &rel)
    }

    /// Create (`id: None`) or update (`id: Some`) a Skill workspace with
    /// prevalidation, staged atomic swap, rollback on error, and immediate
    /// Copy-mode resync (including Antigravity and WSL targets).
    pub fn save_workspace(
        db: &Arc<Database>,
        request: SkillWorkspaceSaveRequest,
    ) -> Result<SkillWorkspace> {
        let _state_guard = skill_state_write_guard();
        match request.id.clone() {
            None => Self::create_workspace_unlocked(db, request),
            Some(id) => Self::update_workspace_unlocked(db, &id, request),
        }
    }

    fn create_workspace_unlocked(
        db: &Arc<Database>,
        request: SkillWorkspaceSaveRequest,
    ) -> Result<SkillWorkspace> {
        let directory = validate_editor_directory(&request.directory)?;
        let (writes, deletes) = validate_save_operations(&request.writes, &request.deletes, true)?;
        if !deletes.is_empty() {
            return Err(anyhow!("Deletes are not allowed when creating a new skill"));
        }

        let skill_id = format!("local:{directory}");
        let existing_skills = db.get_all_installed_skills()?;
        if existing_skills.contains_key(&skill_id)
            || existing_skills
                .values()
                .any(|s| s.directory.eq_ignore_ascii_case(&directory))
        {
            return Err(anyhow!("Skill directory already exists: {directory}"));
        }

        let ssot_dir = Self::get_ssot_dir()?;
        let dest = ssot_dir.join(&directory);
        if dest.exists() || Self::is_symlink(&dest) {
            return Err(anyhow!(
                "Skill directory already exists in SSOT: {directory}"
            ));
        }

        let staging = tempfile::Builder::new()
            .prefix(".skill-editor-create-")
            .tempdir_in(&ssot_dir)?;
        let staged_dir = staging.path().join("new");
        fs::create_dir_all(&staged_dir)?;
        check_existing_collisions(&staged_dir, &writes, &[])?;

        let skill_md = staged_dir.join("SKILL.md");
        if !skill_md.is_file() {
            return Err(anyhow!("SKILL.md is required when creating a new skill"));
        }

        let (name, description) = Self::read_skill_name_desc(&skill_md, &directory);
        let dir_hash = Self::compute_dir_hash(&staged_dir)?;
        let revision = compute_workspace_revision(&staged_dir)?;
        let files = list_workspace_files(&staged_dir)?;
        let now = Utc::now().timestamp();

        fs::rename(&staged_dir, &dest).with_context(|| {
            format!(
                "Failed to place new skill directory in SSOT: {}",
                dest.display()
            )
        })?;

        let installed = InstalledSkill {
            id: skill_id.clone(),
            name: name.clone(),
            description: description.clone(),
            directory: directory.clone(),
            repo_host: None,
            repo_owner: None,
            repo_name: None,
            repo_branch: None,
            readme_url: None,
            apps: SkillApps::default(),
            installed_at: now,
            content_hash: Some(dir_hash),
            updated_at: now,
        };

        if let Err(err) = db.save_skill(&installed) {
            let _ = fs::remove_dir_all(&dest);
            return Err(err.into());
        }

        Self::apply_auto_sync_for_new_skill_unlocked(db, &skill_id, None);

        Ok(SkillWorkspace {
            id: skill_id,
            directory,
            name,
            description: description.unwrap_or_default(),
            files,
            modified: false,
            plugin: false,
            local_override: false,
            revision,
        })
    }

    fn update_workspace_unlocked(
        db: &Arc<Database>,
        id: &str,
        request: SkillWorkspaceSaveRequest,
    ) -> Result<SkillWorkspace> {
        let skill = db
            .get_installed_skill(id)?
            .ok_or_else(|| anyhow!("Skill not found: {id}"))?;
        let directory = validate_editor_directory(&skill.directory)?;
        if request.directory != directory {
            return Err(anyhow!(
                "Skill directory cannot be changed via save_workspace (expected {directory}, got {})",
                request.directory
            ));
        }

        let (writes, deletes) = validate_save_operations(&request.writes, &request.deletes, false)?;
        let ssot_dir = Self::get_ssot_dir()?;
        let skill_dir = resolve_verified_skill_dir(&ssot_dir, &directory)?;

        let current_revision = compute_workspace_revision(&skill_dir)?;
        match request.revision.as_deref() {
            Some(expected) if expected == current_revision => {}
            Some(_) => {
                return Err(anyhow!(
                    "Revision conflict: skill '{id}' was modified externally; reload before saving"
                ));
            }
            None => {
                return Err(anyhow!(
                    "Revision is required when saving an existing skill"
                ));
            }
        }

        let local_state_before = db.get_skill_local_state(id)?;
        let was_plugin = local_state_before
            .as_ref()
            .is_some_and(SkillLocalState::is_plugin);

        // Preflight enabled Copy targets before touching SSOT or DB so unrelated
        // or hand-edited user files are preserved on conflict. Skip enabled origin
        // plugin apps to prevent duplicate standalone deployments.
        let origin_apps = Self::enabled_plugin_apps_for(db, id);
        let copy_targets =
            plan_copy_resync_targets_excluding(&skill, &ssot_dir, &skill_dir, &origin_apps)?;

        // Stage the updated workspace inside SSOT (refusing symlinks).
        let ssot_staging = tempfile::Builder::new()
            .prefix(".skill-editor-save-")
            .tempdir_in(&ssot_dir)?;
        let staged_new = ssot_staging.path().join("new");
        copy_dir_no_follow(&skill_dir, &staged_new)?;
        check_existing_collisions(&staged_new, &writes, &deletes)?;

        let skill_md = staged_new.join("SKILL.md");
        if !skill_md.is_file() || Self::is_symlink(&skill_md) {
            return Err(anyhow!(
                "SKILL.md must remain present in the skill workspace"
            ));
        }

        let (new_name, new_description) = Self::read_skill_name_desc(&skill_md, &directory);
        let new_dir_hash = Self::compute_dir_hash(&staged_new)?;
        let new_revision = compute_workspace_revision(&staged_new)?;
        let files = list_workspace_files(&staged_new)?;
        let now = Utc::now().timestamp();

        // Stage each enabled Copy target next to its destination before swapping anything.
        let mut staged_copies = Vec::with_capacity(copy_targets.len());
        for target in copy_targets {
            let parent = target
                .dest
                .parent()
                .ok_or_else(|| anyhow!("Invalid skill destination: {}", target.dest.display()))?;
            fs::create_dir_all(parent)?;
            let copy_stage = tempfile::Builder::new()
                .prefix(".skill-editor-copy-")
                .tempdir_in(parent)?;
            let replacement = copy_stage.path().join("new");
            copy_dir_no_follow(&staged_new, &replacement)?;
            staged_copies.push((target.app, target.dest, copy_stage));
        }

        // Preserve original baseline hash for repo/plugin skills so upstream update
        // checks compare against the original version instead of local edits.
        let preserve_baseline_hash = skill.repo_owner.is_some() || was_plugin;
        let fallback_baseline_hash = local_state_before
            .as_ref()
            .and_then(|s| s.baseline_hash.clone())
            .or_else(|| skill.content_hash.clone());
        let updated_skill = InstalledSkill {
            name: new_name.clone(),
            description: new_description.clone(),
            content_hash: if preserve_baseline_hash {
                skill.content_hash.clone()
            } else {
                Some(new_dir_hash)
            },
            updated_at: now,
            ..skill.clone()
        };

        // Swap SSOT, commit DB + skill_local_state, then swap staged Copy targets.
        let ssot_old = ssot_staging.path().join("old");
        fs::rename(&skill_dir, &ssot_old)?;
        if let Err(err) = fs::rename(&staged_new, &skill_dir) {
            let _ = fs::rename(&ssot_old, &skill_dir);
            return Err(err.into());
        }

        let mut swapped_copies = 0usize;
        let has_changes = new_revision != current_revision;
        let commit_result = (|| -> Result<SkillLocalState> {
            if !db.update_skill_metadata(&updated_skill)? {
                return Err(anyhow!("Skill no longer installed: {id}"));
            }
            let new_state = if has_changes {
                db.mark_skill_modified(id, fallback_baseline_hash.as_deref())?
            } else {
                local_state_before.clone().unwrap_or(SkillLocalState {
                    skill_id: id.to_string(),
                    ..SkillLocalState::default()
                })
            };

            for (_, dest, copy_stage) in &staged_copies {
                if swap_staged_target_preserving_link(dest, copy_stage.path())? {
                    swapped_copies += 1;
                }
            }
            Ok(new_state)
        })();

        match commit_result {
            Ok(new_state) => Ok(SkillWorkspace {
                id: updated_skill.id,
                directory: updated_skill.directory,
                name: new_name,
                description: new_description.unwrap_or_default(),
                files,
                modified: new_state.modified,
                plugin: new_state.is_plugin(),
                local_override: new_state.local_override,
                revision: new_revision,
            }),
            Err(err) => {
                // Roll back swapped Copy targets first, then DB, then SSOT.
                for (_, dest, copy_stage) in staged_copies[..swapped_copies].iter().rev() {
                    rollback_swapped_target(dest, copy_stage.path());
                }
                let _ = db.update_skill_metadata(&skill);
                match local_state_before {
                    Some(prev) => {
                        let _ = db.upsert_skill_local_state(&prev);
                    }
                    None => {
                        let _ = db.delete_skill_local_state(id);
                    }
                }
                let _ = Self::remove_path(&skill_dir);
                if let Err(restore_err) = fs::rename(&ssot_old, &skill_dir) {
                    let kept = ssot_staging.keep();
                    return Err(anyhow!(
                        "{err}; restoring previous skill failed: {restore_err}; kept at {}",
                        kept.join("old").display()
                    ));
                }
                Err(err)
            }
        }
    }

    // ========== Protected Update Preview & Confirmation ==========

    /// Fetch upstream repo contents (without holding state/DB locks) and return
    /// a diff preview against the local SSOT copy.
    pub async fn preview_update(&self, db: &Arc<Database>, id: &str) -> Result<SkillUpdatePreview> {
        let (skill, is_plugin) = {
            let _state_guard = skill_state_read_guard();
            let skill = db
                .get_installed_skill(id)?
                .ok_or_else(|| anyhow!("Skill not found: {id}"))?;
            let is_plugin = db
                .get_skill_local_state(id)?
                .is_some_and(|state| state.is_plugin());
            (skill, is_plugin)
        };

        if is_plugin {
            return Self::preview_plugin_update(db, id);
        }
        Self::require_valid_directory(&skill.directory)?;
        let (owner, name, branch) = match (&skill.repo_owner, &skill.repo_name) {
            (Some(o), Some(n)) => (
                o.clone(),
                n.clone(),
                skill
                    .repo_branch
                    .clone()
                    .unwrap_or_else(|| "main".to_string()),
            ),
            _ => return Err(anyhow!("Cannot preview update for local skill: {id}")),
        };
        let host = skill.repo_host.clone().unwrap_or_else(default_repo_host);
        let repo = SkillRepo {
            host,
            owner,
            name,
            branch,
            enabled: true,
        };

        let (temp_guard, _used_branch) = self.fetch_repo_for_update(&repo).await?;
        let temp_dir = temp_guard.path();

        let mut remote_skills: Vec<DiscoverableSkill> = Vec::new();
        let _ = self.scan_dir_recursive(temp_dir, temp_dir, &repo, &mut remote_skills);

        let remote_match = Self::find_remote_skill_for_install(
            &remote_skills,
            &skill.directory,
            skill.readme_url.as_deref(),
        )
        .ok_or_else(|| {
            anyhow!(format_skill_error(
                "SKILL_DIR_NOT_FOUND",
                &[("path", &skill.directory)],
                Some("checkRepoUrl"),
            ))
        })?;
        let source =
            Self::resolve_skill_source_dir(temp_dir, &remote_match.directory).ok_or_else(|| {
                let missing = temp_dir.join(&remote_match.directory).display().to_string();
                anyhow!(format_skill_error(
                    "SKILL_DIR_NOT_FOUND",
                    &[("path", &missing)],
                    Some("checkRepoUrl"),
                ))
            })?;

        let _state_guard = skill_state_read_guard();
        let ssot_dir = Self::get_ssot_dir()?;
        let local_dir = resolve_verified_skill_dir(&ssot_dir, &skill.directory)?;
        let before = read_skill_md_lossy(&local_dir);
        let after = read_skill_md_lossy(&source);
        let files = diff_skill_dirs(&local_dir, &source)?;
        let revision = compute_workspace_revision(&local_dir)?;
        let source_revision = compute_workspace_revision(&source)?;

        Ok(SkillUpdatePreview {
            before,
            after,
            files,
            revision,
            source_revision,
        })
    }

    /// Apply a previously previewed upstream update only if both the local and
    /// upstream revisions still match the reviewed snapshot.
    pub async fn confirm_update(
        &self,
        db: &Arc<Database>,
        id: &str,
        revision: &str,
        source_revision: &str,
    ) -> Result<()> {
        let is_plugin = {
            let _state_guard = skill_state_read_guard();
            db.get_skill_local_state(id)?
                .is_some_and(|state| state.is_plugin())
        };
        if is_plugin {
            let db_clone = Arc::clone(db);
            let id_owned = id.to_string();
            let rev_owned = revision.to_string();
            let src_rev_owned = source_revision.to_string();
            return tokio::task::spawn_blocking(move || {
                Self::confirm_plugin_update(&db_clone, &id_owned, &rev_owned, &src_rev_owned)
            })
            .await
            .map_err(|e| anyhow!("Plugin update task failed: {e}"))?;
        }
        self.update_skill_inner(db, id, Some((revision, source_revision)))
            .await
            .map(|_| ())
    }

    // ========== Explicit Permanent Deletion ==========

    /// Permanently delete a non-plugin Skill without creating a backup.
    /// Plugin-owned records are rejected to keep plugin caches and visibility intact.
    pub fn delete_permanently(db: &Arc<Database>, id: &str) -> Result<()> {
        let _state_guard = skill_state_write_guard();
        let skill = db
            .get_installed_skill(id)?
            .ok_or_else(|| anyhow!("Skill not found: {id}"))?;
        if db
            .get_skill_local_state(id)?
            .is_some_and(|state| state.is_plugin())
        {
            return Err(anyhow!(
                "Plugin-owned skill cannot be permanently deleted through skill API: {id}"
            ));
        }

        if let Ok(directory) = Self::require_valid_directory(&skill.directory) {
            let ssot_dir = Self::get_ssot_dir()?;
            let source = ssot_dir.join(&directory);
            let mut managed_destinations = Vec::new();
            for app in [
                AppType::Mcode,
                AppType::Agy,
                AppType::Kimi,
                AppType::Dsh,
                AppType::Copilot,
                AppType::WorkBuddy,
                AppType::Codebuddy,
                AppType::Qoder,
                AppType::StepCode,
            ] {
                if skill.apps.is_enabled_for(&app) {
                    let destination =
                        Self::get_distinct_app_skills_dir(&ssot_dir, &app)?.join(&directory);
                    Self::inspect_pi_skill_destination(&source, &destination, &directory, &app)
                        .with_context(|| {
                            format!(
                                "{} Skill could not be verified; permanent delete cancelled",
                                app.as_str()
                            )
                        })?;
                    managed_destinations.push((app, destination));
                }
            }

            let mut preserved_paths = Vec::new();
            let mut removal_paths = Vec::new();
            for app in [AppType::Pi, AppType::Omp] {
                if let Ok(app_dir) = Self::get_app_skills_dir(&app) {
                    if Self::paths_alias(&ssot_dir, &app_dir) {
                        continue;
                    }
                    let destination = app_dir.join(&directory);
                    if (destination.exists() || Self::is_symlink(&destination))
                        && Self::inspect_pi_skill_destination(
                            &source,
                            &destination,
                            &directory,
                            &app,
                        )
                        .is_err()
                    {
                        preserved_paths.push(destination);
                    } else {
                        removal_paths.push((app, destination));
                    }
                }
            }

            for (app, destination) in managed_destinations {
                Self::remove_verified_pi_destination(&source, &destination, &directory, &app)
                    .context("Managed Skill could not be removed; permanent delete cancelled")?;
            }

            for (app, destination) in removal_paths {
                if let Err(err) =
                    Self::remove_verified_pi_destination(&source, &destination, &directory, &app)
                {
                    log::warn!("Permanent delete {id}: failed to clean {app:?}: {err}");
                    if destination.exists() || Self::is_symlink(&destination) {
                        preserved_paths.push(destination);
                    }
                }
            }

            // 不看启用：永久删除要清掉 CC Switch 自己部署的副本，否则停用的应用里会留下指向已删目录的链接
            for app in AppType::all() {
                if matches!(
                    app,
                    AppType::Pi
                        | AppType::WorkBuddy
                        | AppType::Codebuddy
                        | AppType::Mcode
                        | AppType::Agy
                        | AppType::Kimi
                        | AppType::Dsh
                        | AppType::Omp
                        | AppType::Copilot
                        | AppType::Qoder
                        | AppType::StepCode
                ) {
                    continue;
                }
                if !skill.apps.is_enabled_for(&app)
                    && !Self::get_app_skills_dir(&app).is_ok_and(|dir| {
                        Self::is_own_deployment(&ssot_dir, &dir.join(&directory), &directory, &app)
                    })
                {
                    continue;
                }
                let _ = Self::remove_from_app_preserving(&directory, &app, &preserved_paths);
            }

            if preserved_paths
                .iter()
                .any(|path| Self::paths_overlap(&source, path))
            {
                log::warn!(
                    "Permanent delete {id}: SSOT overlaps preserved native copy; skipping file removal"
                );
            } else if Self::is_symlink(&source) {
                Self::remove_path(&source)?;
            } else if source.exists() {
                fs::remove_dir_all(&source)?;
            }
        } else {
            log::warn!(
                "Permanent delete {id}: invalid directory {:?}, skipping filesystem cleanup",
                skill.directory
            );
        }

        db.delete_skill_plugin_origins(id)?;
        db.delete_skill_sync_exceptions(id)?;
        db.delete_skill_local_state(id)?;
        db.delete_skill(id)?;
        Ok(())
    }

    /// Hide a plugin-owned skill during ordinary uninstall: disable all agents,
    /// remove only verified CC Switch deployments, keep DB record & SSOT intact.
    pub(super) fn hide_plugin_skill_unlocked(
        db: &Arc<Database>,
        skill: &InstalledSkill,
    ) -> Result<SkillUninstallResult> {
        let id = &skill.id;
        let (preserved_pi_path, pi_cleanup_incomplete) =
            match Self::require_valid_directory(&skill.directory) {
                Ok(directory) => {
                    let ssot_dir = Self::get_ssot_dir()?;
                    let source = ssot_dir.join(&directory);
                    let mut managed_destinations = Vec::new();
                    for app in [
                        AppType::Mcode,
                        AppType::Agy,
                        AppType::Kimi,
                        AppType::Dsh,
                        AppType::Copilot,
                        AppType::WorkBuddy,
                        AppType::Codebuddy,
                        AppType::Qoder,
                        AppType::StepCode,
                    ] {
                        if skill.apps.is_enabled_for(&app) {
                            let destination = Self::get_distinct_app_skills_dir(&ssot_dir, &app)?
                                .join(&directory);
                            Self::inspect_pi_skill_destination(
                                &source,
                                &destination,
                                &directory,
                                &app,
                            )
                            .with_context(|| {
                                format!(
                                    "{} Skill could not be verified; hide cancelled",
                                    app.as_str()
                                )
                            })?;
                            managed_destinations.push((app, destination));
                        }
                    }

                    let mut preserved_paths = Vec::new();
                    let mut pi_cleanup_incomplete = false;
                    let mut removal_paths = Vec::new();
                    for app in [AppType::Pi, AppType::Omp] {
                        if let Ok(app_dir) = Self::get_app_skills_dir(&app) {
                            if Self::paths_alias(&ssot_dir, &app_dir) {
                                continue;
                            }
                            let destination = app_dir.join(&directory);
                            if (destination.exists() || Self::is_symlink(&destination))
                                && Self::inspect_pi_skill_destination(
                                    &source,
                                    &destination,
                                    &directory,
                                    &app,
                                )
                                .is_err()
                            {
                                preserved_paths.push(destination);
                                pi_cleanup_incomplete = true;
                            } else {
                                removal_paths.push((app, destination));
                            }
                        }
                    }

                    for (app, destination) in managed_destinations {
                        Self::remove_verified_pi_destination(
                            &source,
                            &destination,
                            &directory,
                            &app,
                        )
                        .context("Managed Skill could not be removed; hide cancelled")?;
                    }
                    for (app, destination) in removal_paths {
                        if Self::remove_verified_pi_destination(
                            &source,
                            &destination,
                            &directory,
                            &app,
                        )
                        .is_err()
                        {
                            pi_cleanup_incomplete = true;
                            if destination.exists() || Self::is_symlink(&destination) {
                                preserved_paths.push(destination);
                            }
                        }
                    }
                    // 不看启用：隐藏时要清掉 CC Switch 自己部署的副本，否则停用的应用里会留下指向 SSOT 的链接或副本
                    for app in AppType::all() {
                        if matches!(
                            app,
                            AppType::Pi
                                | AppType::WorkBuddy
                                | AppType::Codebuddy
                                | AppType::Mcode
                                | AppType::Agy
                                | AppType::Kimi
                                | AppType::Dsh
                                | AppType::Omp
                                | AppType::Copilot
                                | AppType::Qoder
                                | AppType::StepCode
                        ) {
                            continue;
                        }
                        if !skill.apps.is_enabled_for(&app)
                            && !Self::get_app_skills_dir(&app).is_ok_and(|dir| {
                                Self::is_own_deployment(
                                    &ssot_dir,
                                    &dir.join(&directory),
                                    &directory,
                                    &app,
                                )
                            })
                        {
                            continue;
                        }
                        let _ =
                            Self::remove_from_app_preserving(&directory, &app, &preserved_paths);
                    }
                    (
                        preserved_paths
                            .into_iter()
                            .next()
                            .map(|p| p.to_string_lossy().to_string()),
                        pi_cleanup_incomplete,
                    )
                }
                Err(_) => (None, true),
            };

        db.update_skill_apps(id, &SkillApps::default())?;
        db.set_skill_hidden(id, true)?;

        Ok(SkillUninstallResult {
            backup_path: None,
            preserved_pi_path,
            pi_cleanup_incomplete,
        })
    }
}
