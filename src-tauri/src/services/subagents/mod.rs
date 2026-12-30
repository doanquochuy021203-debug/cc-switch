//! Sub-agent (`agents/*.md`) management, plugin discovery, deduplication,
//! YAML frontmatter adaptation, cross-app sync, and safe deletion.
//!
//! Lock order: `subagent_lock` -> database mutex.
//! External plugin CLI discovery (`env.collect_plugins()`) always runs OUTSIDE
//! `subagent_lock` and database locks.

pub mod frontmatter;
pub mod targets;

#[cfg(test)]
mod tests;

use self::frontmatter::{
    adapt_markdown_for_target, agent_file_stem, choose_unique_filename, ensure_confined_child,
    is_confined_regular_file, normalized_content_hash, parse_agent_frontmatter,
    render_skill_markdown, safe_slug, sha256_hex, validate_agent_filename, validate_skill_slug,
    MAX_AGENT_FILE_BYTES,
};
use self::targets::{AgentTarget, ResolvedTarget, SubagentEnv};
use crate::config::atomic_write;
use crate::database::{
    Database, SubagentDeploymentRow, SubagentHiddenSourceRow, SubagentPluginOriginRow,
    SubagentRecord,
};
use crate::error::AppError;
use crate::services::plugin_inventory::{self, PluginInventorySnapshot, PluginOriginRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

const MAX_DISCOVERY_FILES_PER_DIR: usize = 500;
const MAX_PLUGIN_AGENT_DEPTH: usize = 3;

static SUBAGENT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn subagent_lock() -> &'static Mutex<()> {
    SUBAGENT_LOCK.get_or_init(|| Mutex::new(()))
}

// ========== Public IPC DTOs (camelCase) ==========

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDeployment {
    pub app: String,
    pub as_skill: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub revision: String,
    pub plugin_names: Vec<String>,
    pub plugin_apps: Vec<String>,
    pub local_override: bool,
    pub deployments: Vec<AgentDeployment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sync_warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentListResponse {
    pub agents: Vec<AgentRow>,
    pub targets: Vec<AgentTarget>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSaveRequest {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    pub markdown: String,
}

// ========== Internal discovery types ==========

#[derive(Debug, Clone)]
struct StandaloneCandidate {
    app: String,
    source_label: String,
    path: PathBuf,
    file_name: String,
    content: String,
    exact_hash: String,
    norm_hash: String,
    name: String,
    description: String,
    record_native_deployment: bool,
}

#[derive(Debug, Clone)]
struct PluginCandidate {
    origin: PluginOriginRecord,
    agent_rel_path: String,
    file_name: String,
    content: String,
    exact_hash: String,
    norm_hash: String,
    name: String,
    description: String,
}

// ========== Public service entrypoint ==========

pub struct SubagentService;

impl SubagentService {
    /// List sub-agents and host targets. When `refresh` is `true`, discovers
    /// loose `agents/*.md` across all enabled hosts and plugin `agents/` via B01.
    pub fn list(db: &Arc<Database>, refresh: bool) -> Result<AgentListResponse, AppError> {
        let env = SubagentEnv::live();
        Self::list_with_env(db, &env, refresh)
    }

    pub fn read(db: &Arc<Database>, id: &str) -> Result<String, AppError> {
        let env = SubagentEnv::live();
        Self::read_with_env(db, &env, id)
    }

    pub fn save(db: &Arc<Database>, request: SubagentSaveRequest) -> Result<AgentRow, AppError> {
        let env = SubagentEnv::live();
        Self::save_with_env(db, &env, request)
    }

    pub fn delete(db: &Arc<Database>, id: &str, revision: &str) -> Result<(), AppError> {
        let env = SubagentEnv::live();
        Self::delete_with_env(db, &env, id, revision)
    }

    pub fn sync(
        db: &Arc<Database>,
        id: &str,
        app: &str,
        enabled: bool,
        as_skill: bool,
    ) -> Result<(), AppError> {
        let env = SubagentEnv::live();
        Self::sync_with_env(db, &env, id, app, enabled, as_skill)
    }

    // ========== Testable implementations with injectable SubagentEnv ==========

    pub(crate) fn list_with_env(
        db: &Arc<Database>,
        env: &SubagentEnv,
        refresh: bool,
    ) -> Result<AgentListResponse, AppError> {
        let mut warnings = Vec::new();
        let plugin_snapshot = if refresh {
            // Always run external CLI inventory outside subagent_lock & DB lock.
            env.collect_plugins()
        } else {
            PluginInventorySnapshot::default()
        };

        let _guard = subagent_lock()
            .lock()
            .map_err(|_| AppError::Lock("subagent lock poisoned".to_string()))?;

        if refresh {
            warnings.extend(plugin_snapshot.warnings.clone());
            Self::refresh_locked(db, env, &plugin_snapshot, &mut warnings)?;
        }

        let records = db.list_subagents()?;
        let origins = db.list_all_subagent_plugin_origins()?;
        let deployments = db.list_all_subagent_deployments()?;
        let rows = build_agent_rows(&records, &origins, &deployments);
        let targets = env.targets.iter().map(ResolvedTarget::to_dto).collect();

        Ok(AgentListResponse {
            agents: rows,
            targets,
            warnings,
        })
    }

    pub(crate) fn read_with_env(
        db: &Arc<Database>,
        env: &SubagentEnv,
        id: &str,
    ) -> Result<String, AppError> {
        let _guard = subagent_lock()
            .lock()
            .map_err(|_| AppError::Lock("subagent lock poisoned".to_string()))?;

        let record = db
            .get_subagent(id)?
            .ok_or_else(|| AppError::InvalidInput(format!("Sub-agent not found: {id}")))?;
        let path = ensure_confined_child(&env.ssot_dir, &record.file_name)?;
        if !is_confined_regular_file(&env.ssot_dir, &path) {
            return Err(AppError::InvalidInput(format!(
                "Sub-agent file missing or unsafe: {}",
                record.file_name
            )));
        }
        let meta = fs::symlink_metadata(&path).map_err(|e| AppError::io(&path, e))?;
        if meta.len() > MAX_AGENT_FILE_BYTES {
            return Err(AppError::InvalidInput(format!(
                "Sub-agent file exceeds {} bytes: {}",
                MAX_AGENT_FILE_BYTES, record.file_name
            )));
        }
        fs::read_to_string(&path).map_err(|e| AppError::io(&path, e))
    }

    pub(crate) fn save_with_env(
        db: &Arc<Database>,
        env: &SubagentEnv,
        request: SubagentSaveRequest,
    ) -> Result<AgentRow, AppError> {
        let bytes = request.markdown.as_bytes();
        if request.markdown.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Sub-agent markdown cannot be empty".to_string(),
            ));
        }
        if bytes.len() as u64 > MAX_AGENT_FILE_BYTES {
            return Err(AppError::InvalidInput(format!(
                "Sub-agent markdown exceeds {} bytes",
                MAX_AGENT_FILE_BYTES
            )));
        }

        let parsed = parse_agent_frontmatter(&request.markdown);
        if !parsed.has_frontmatter {
            return Err(AppError::InvalidInput(
                "Sub-agent markdown must start with YAML frontmatter containing 'name'".to_string(),
            ));
        }
        let name = parsed.name.ok_or_else(|| {
            AppError::InvalidInput(
                "YAML frontmatter must include a non-empty 'name' field".to_string(),
            )
        })?;
        let description = parsed.description;
        let new_revision = sha256_hex(bytes);

        let _guard = subagent_lock()
            .lock()
            .map_err(|_| AppError::Lock("subagent lock poisoned".to_string()))?;

        fs::create_dir_all(&env.ssot_dir).map_err(|e| AppError::io(&env.ssot_dir, e))?;

        let (record, previous_bytes, target_path, is_create) = match request
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => {
                let existing = db.list_subagents()?;
                let taken: HashSet<String> = existing
                    .iter()
                    .map(|r| r.file_name.to_ascii_lowercase())
                    .collect();
                let id = format!("subagent-{}", Uuid::new_v4());
                let file_name = choose_unique_filename(&name, &new_revision[..8], &taken);
                let path = ensure_confined_child(&env.ssot_dir, &file_name)?;
                let rec = SubagentRecord {
                    id,
                    file_name,
                    name,
                    description,
                    revision: new_revision.clone(),
                    local_override: false,
                    hidden: false,
                    plugin_source: None,
                    plugin_version: None,
                    baseline_hash: Some(new_revision),
                    upstream_hash: None,
                    source_kind: "ssot".to_string(),
                    updated_at: now_ts(),
                };
                (rec, None, path, true)
            }
            Some(id) => {
                let mut existing = db
                    .get_subagent(id)?
                    .ok_or_else(|| AppError::InvalidInput(format!("Sub-agent not found: {id}")))?;
                let expected = request
                    .revision
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        AppError::InvalidInput(
                            "Revision is required when updating an existing sub-agent".to_string(),
                        )
                    })?;
                if existing.revision != expected {
                    return Err(AppError::Conflict(format!(
                        "Sub-agent '{id}' was modified externally (expected revision {expected}, current {})",
                        existing.revision
                    )));
                }
                let path = ensure_confined_child(&env.ssot_dir, &existing.file_name)?;
                let prev = if path.exists() {
                    if !is_confined_regular_file(&env.ssot_dir, &path) {
                        return Err(AppError::InvalidInput(format!(
                            "Refusing unsafe SSOT file: {}",
                            existing.file_name
                        )));
                    }
                    let disk_bytes = fs::read(&path).map_err(|e| AppError::io(&path, e))?;
                    let disk_rev = sha256_hex(&disk_bytes);
                    if disk_rev != existing.revision {
                        return Err(AppError::Conflict(format!(
                            "Sub-agent '{id}' file on disk changed outside CC Switch"
                        )));
                    }
                    Some(disk_bytes)
                } else {
                    None
                };

                let is_plugin = existing
                    .plugin_source
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                    || !db.get_subagent_plugin_origins(id)?.is_empty();

                let prev_norm = prev
                    .as_deref()
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .map(normalized_content_hash);
                let new_norm = normalized_content_hash(&request.markdown);
                let content_changed = match prev_norm {
                    Some(prev_n) => prev_n != new_norm,
                    None => new_revision != existing.revision,
                } || name != existing.name
                    || description != existing.description;

                let is_noop_bytes = prev.is_some()
                    && new_revision == existing.revision
                    && name == existing.name
                    && description == existing.description;

                existing.name = name;
                existing.description = description;
                existing.revision = new_revision;
                // Only establish a local override when content or frontmatter
                // metadata actually changed; preserve prior override on no-op save.
                if is_plugin && content_changed {
                    existing.local_override = true;
                }
                existing.hidden = false;
                if !is_noop_bytes {
                    existing.updated_at = now_ts();
                }
                (existing, prev, path, false)
            }
        };

        let skip_ssot_write =
            !is_create && previous_bytes.as_deref().is_some_and(|prev| prev == bytes);

        // Write SSOT atomically and roll back if DB persistence fails.
        if !skip_ssot_write {
            atomic_write(&target_path, bytes)?;
        }
        if let Err(err) = db.upsert_subagent(&record) {
            if !skip_ssot_write {
                if let Some(prev) = previous_bytes {
                    let _ = atomic_write(&target_path, &prev);
                } else if is_create {
                    let _ = fs::remove_file(&target_path);
                }
            }
            return Err(err);
        }

        // Immediately sync edits to enabled owned destinations, protecting
        // any externally modified target files.
        let mut sync_warnings = Vec::new();
        Self::resync_owned_deployments_locked(
            db,
            env,
            &record,
            &request.markdown,
            &mut sync_warnings,
        )?;
        for warning in &sync_warnings {
            log::warn!("subagent resync: {warning}");
        }

        let origins = db.get_subagent_plugin_origins(&record.id)?;
        let deployments = db.get_subagent_deployments(&record.id)?;
        let mut row = build_single_row(&record, &origins, &deployments);
        row.sync_warnings = sync_warnings;
        Ok(row)
    }

    pub(crate) fn delete_with_env(
        db: &Arc<Database>,
        env: &SubagentEnv,
        id: &str,
        revision: &str,
    ) -> Result<(), AppError> {
        let _guard = subagent_lock()
            .lock()
            .map_err(|_| AppError::Lock("subagent lock poisoned".to_string()))?;

        let record = db
            .get_subagent(id)?
            .ok_or_else(|| AppError::InvalidInput(format!("Sub-agent not found: {id}")))?;
        if record.revision != revision.trim() {
            return Err(AppError::Conflict(format!(
                "Sub-agent '{id}' revision mismatch (expected {revision}, current {})",
                record.revision
            )));
        }

        let deployments = db.get_subagent_deployments(id)?;
        let origins = db.get_subagent_plugin_origins(id)?;

        // 1. Validate SSOT confinement and hash BEFORE touching any deployment or DB row.
        let ssot_path = ensure_confined_child(&env.ssot_dir, &record.file_name)?;
        let ssot_bytes = if fs::symlink_metadata(&ssot_path).is_ok() {
            if !is_confined_regular_file(&env.ssot_dir, &ssot_path) {
                return Err(AppError::InvalidInput(format!(
                    "Refusing to remove unsafe SSOT file: {}",
                    record.file_name
                )));
            }
            Some(fs::read(&ssot_path).map_err(|e| AppError::io(&ssot_path, e))?)
        } else {
            None
        };
        let ssot_norm_hash = ssot_bytes
            .as_deref()
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(normalized_content_hash);

        // 2. Validate every owned deployment target before any destructive step.
        let mut owned_snapshots: Vec<(PathBuf, Vec<u8>, bool)> = Vec::new();
        for dep in &deployments {
            if !dep.owned {
                continue;
            }
            let target_path = PathBuf::from(&dep.target_path);
            if !dep.as_skill {
                if let Some(agents_dir) = env
                    .find_target(&dep.app)
                    .and_then(|t| t.agents_dir.as_ref())
                {
                    verify_owned_file_for_removal(
                        agents_dir,
                        &target_path,
                        dep.target_hash.as_deref(),
                    )?;
                } else {
                    verify_owned_hash_if_present(&target_path, dep.target_hash.as_deref())?;
                }
                if fs::symlink_metadata(&target_path).is_ok() {
                    let bytes =
                        fs::read(&target_path).map_err(|e| AppError::io(&target_path, e))?;
                    owned_snapshots.push((target_path, bytes, false));
                }
            } else {
                let skill_md = target_path.join("SKILL.md");
                if let Some(skills_dir) = env
                    .find_target(&dep.app)
                    .and_then(|t| t.skills_dir.as_ref())
                {
                    verify_owned_skill_dir_for_removal(
                        skills_dir,
                        &target_path,
                        dep.target_hash.as_deref(),
                    )?;
                } else {
                    verify_owned_hash_if_present(&skill_md, dep.target_hash.as_deref())?;
                }
                if fs::symlink_metadata(&skill_md).is_ok() {
                    let bytes = fs::read(&skill_md).map_err(|e| AppError::io(&skill_md, e))?;
                    owned_snapshots.push((target_path, bytes, true));
                }
            }
        }

        // 3. Write and verify SSOT backup BEFORE any destructive operation.
        if let Some(bytes) = ssot_bytes.as_deref() {
            backup_ssot_bytes(&env.backup_dir, &record.id, &record.file_name, bytes)?;
        }

        let has_unowned_deployment = deployments.iter().any(|d| !d.owned);
        let is_plugin = !origins.is_empty()
            || record
                .plugin_source
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
        let may_resurrect = is_plugin || has_unowned_deployment || record.source_kind != "ssot";

        // 4. Remove owned deployments, restoring snapshots if any step fails.
        let mut removed_snapshots: Vec<&(PathBuf, Vec<u8>, bool)> = Vec::new();
        for snap in &owned_snapshots {
            let result = if snap.2 {
                remove_owned_skill_dir(&snap.0)
            } else {
                remove_owned_file(&snap.0)
            };
            if let Err(err) = result {
                restore_owned_snapshots(&removed_snapshots);
                return Err(err);
            }
            removed_snapshots.push(snap);
        }

        // 5. Commit all DB metadata updates (deployments, tombstones, hide or delete)
        //    inside a single SQLite savepoint so any DB error rolls back all DB rows
        //    and restores removed filesystem snapshots.
        let mut tombstones: Vec<(String, Option<String>)> = Vec::new();
        if may_resurrect {
            // Use only exact scoped source identities — never a broad plugin-id
            // tombstone that would suppress sibling agents from the same plugin.
            for origin in &origins {
                let key = plugin_source_key(&origin.app, &origin.plugin_id, &origin.agent_rel_path);
                tombstones.push((
                    key,
                    record
                        .upstream_hash
                        .clone()
                        .or_else(|| Some(record.revision.clone())),
                ));
            }
            for dep in &deployments {
                if !dep.owned {
                    let key = standalone_source_key(Path::new(&dep.target_path));
                    tombstones.push((key, dep.target_hash.clone()));
                }
            }
            if !is_plugin && record.source_kind == "standalone" {
                if let Some(nh) = ssot_norm_hash.as_deref() {
                    tombstones.push((
                        format!("standalone-hash:{nh}"),
                        Some(record.revision.clone()),
                    ));
                }
            }
        }

        if let Err(err) = db.commit_subagent_delete(id, may_resurrect, &tombstones) {
            restore_owned_snapshots(&removed_snapshots);
            return Err(err);
        }

        // 6. Remove SSOT file last (backup is already verified on disk).
        if ssot_bytes.is_some() && ssot_path.exists() {
            if let Err(err) = fs::remove_file(&ssot_path).map_err(|e| AppError::io(&ssot_path, e)) {
                log::warn!(
                    "Sub-agent '{id}' deleted from DB (backup verified), failed to remove SSOT {}: {err}",
                    ssot_path.display()
                );
            }
        }

        Ok(())
    }

    pub(crate) fn sync_with_env(
        db: &Arc<Database>,
        env: &SubagentEnv,
        id: &str,
        app: &str,
        enabled: bool,
        as_skill: bool,
    ) -> Result<(), AppError> {
        let _guard = subagent_lock()
            .lock()
            .map_err(|_| AppError::Lock("subagent lock poisoned".to_string()))?;

        let record = db
            .get_subagent(id)?
            .ok_or_else(|| AppError::InvalidInput(format!("Sub-agent not found: {id}")))?;
        let target = env
            .find_target(app)
            .ok_or_else(|| AppError::InvalidInput(format!("Unknown or disabled app: {app}")))?;

        let existing_deps = db.get_subagent_deployments(id)?;
        let existing_dep = existing_deps.iter().find(|d| d.app == app);

        if !enabled {
            let Some(dep) = existing_dep else {
                return Ok(());
            };
            let mut snapshot: Option<(PathBuf, Vec<u8>, bool)> = None;
            if dep.owned {
                let target_path = PathBuf::from(&dep.target_path);
                if dep.as_skill {
                    let skills_dir = target.skills_dir.as_ref().ok_or_else(|| {
                        AppError::InvalidInput(format!("Skills directory unavailable for {app}"))
                    })?;
                    verify_owned_skill_dir_for_removal(
                        skills_dir,
                        &target_path,
                        dep.target_hash.as_deref(),
                    )?;
                    let skill_md = target_path.join("SKILL.md");
                    if fs::symlink_metadata(&skill_md).is_ok() {
                        let bytes = fs::read(&skill_md).map_err(|e| AppError::io(&skill_md, e))?;
                        snapshot = Some((target_path.clone(), bytes, true));
                    }
                    remove_owned_skill_dir(&target_path)?;
                } else {
                    let agents_dir = target.agents_dir.as_ref().ok_or_else(|| {
                        AppError::InvalidInput(format!("Agents directory unavailable for {app}"))
                    })?;
                    verify_owned_file_for_removal(
                        agents_dir,
                        &target_path,
                        dep.target_hash.as_deref(),
                    )?;
                    if fs::symlink_metadata(&target_path).is_ok() {
                        let bytes =
                            fs::read(&target_path).map_err(|e| AppError::io(&target_path, e))?;
                        snapshot = Some((target_path.clone(), bytes, false));
                    }
                    remove_owned_file(&target_path)?;
                }
            }
            // Never delete unowned pre-existing native sources; just untrack deployment.
            if let Err(err) = db.delete_subagent_deployment(id, app) {
                if let Some(snap) = snapshot.as_ref() {
                    restore_owned_snapshots(&[snap]);
                }
                return Err(err);
            }
            return Ok(());
        }

        // Disallow cross-mode switch on unowned pre-existing deployments.
        if let Some(prev) = existing_dep {
            if prev.as_skill != as_skill && !prev.owned {
                return Err(AppError::Conflict(format!(
                    "Cannot switch deployment mode on unowned pre-existing '{app}' entry"
                )));
            }
        }

        // Prevent duplicate native deployment on an app where an enabled plugin
        // already provides this sub-agent.
        if !as_skill {
            let origins = db.get_subagent_plugin_origins(id)?;
            if origins.iter().any(|o| o.enabled && o.app == app) {
                return Err(AppError::InvalidInput(format!(
                    "Sub-agent '{}' is already provided by an enabled plugin on '{app}'",
                    record.name
                )));
            }
        }

        // Read SSOT source markdown.
        let ssot_path = ensure_confined_child(&env.ssot_dir, &record.file_name)?;
        if !is_confined_regular_file(&env.ssot_dir, &ssot_path) {
            return Err(AppError::InvalidInput(format!(
                "Sub-agent SSOT file missing or unsafe: {}",
                record.file_name
            )));
        }
        let source_md = fs::read_to_string(&ssot_path).map_err(|e| AppError::io(&ssot_path, e))?;

        if as_skill {
            let skills_dir = target.skills_dir.as_ref().ok_or_else(|| {
                AppError::InvalidInput(format!("App '{app}' does not support skills export"))
            })?;
            let skill_slug =
                validate_skill_slug(&safe_slug(agent_file_stem(&record.file_name), 64))?;
            // Verify parent `skills_dir` confinement and reject symlinked parents
            // before creating directories or writing any file.
            ensure_real_skills_root(&target.app_root, skills_dir)?;
            let skill_dir = skills_dir.join(&skill_slug);
            let skill_md_path = skill_dir.join("SKILL.md");

            let rendered = render_skill_markdown(&source_md, &record.name, &record.description);
            let rendered_bytes = rendered.as_bytes();
            let rendered_hash = sha256_hex(rendered_bytes);

            let owned_same_dir = existing_dep.is_some_and(|d| {
                d.owned && d.as_skill && PathBuf::from(&d.target_path) == skill_dir
            });

            let mut prev_skill_bytes: Option<Vec<u8>> = None;
            if skill_dir.exists() || fs::symlink_metadata(&skill_dir).is_ok() {
                if !owned_same_dir {
                    return Err(AppError::Conflict(format!(
                        "Refusing to overwrite unrelated skill directory: {}",
                        skill_dir.display()
                    )));
                }
                verify_owned_skill_dir_for_update(
                    skills_dir,
                    &skill_dir,
                    existing_dep.and_then(|d| d.target_hash.as_deref()),
                )?;
                prev_skill_bytes =
                    Some(fs::read(&skill_md_path).map_err(|e| AppError::io(&skill_md_path, e))?);
            }

            // If switching native -> asSkill, validate previous owned native file
            // up front, write new skill + commit DB FIRST, and only remove the old
            // native file after the mode switch has completely succeeded.
            let old_native_to_remove = if let Some(prev) = existing_dep {
                if !prev.as_skill && prev.owned {
                    let prev_path = PathBuf::from(&prev.target_path);
                    let agents_dir = target.agents_dir.as_ref().ok_or_else(|| {
                        AppError::InvalidInput(format!(
                            "Cannot safely switch mode for '{app}': native agents directory unavailable"
                        ))
                    })?;
                    verify_owned_file_for_removal(
                        agents_dir,
                        &prev_path,
                        prev.target_hash.as_deref(),
                    )?;
                    Some(prev_path)
                } else {
                    None
                }
            } else {
                None
            };

            let created_skills_root = fs::symlink_metadata(skills_dir).is_err();
            if created_skills_root {
                fs::create_dir_all(skills_dir).map_err(|e| AppError::io(skills_dir, e))?;
            }
            verify_created_dir_confined(&target.app_root, skills_dir)?;

            let created_skill_dir = fs::symlink_metadata(&skill_dir).is_err();
            if created_skill_dir {
                fs::create_dir_all(&skill_dir).map_err(|e| AppError::io(&skill_dir, e))?;
            }
            verify_created_dir_confined(skills_dir, &skill_dir)?;

            if let Err(err) = atomic_write(&skill_md_path, rendered_bytes) {
                if created_skill_dir {
                    let _ = remove_owned_skill_dir(&skill_dir);
                }
                return Err(err);
            }
            let dep = SubagentDeploymentRow {
                subagent_id: record.id.clone(),
                app: app.to_string(),
                as_skill: true,
                target_path: skill_dir.to_string_lossy().into_owned(),
                target_hash: Some(rendered_hash),
                owned: true,
                updated_at: now_ts(),
            };
            if let Err(err) = db.upsert_subagent_deployment(&dep) {
                if let Some(prev) = prev_skill_bytes {
                    let _ = atomic_write(&skill_md_path, &prev);
                } else {
                    let _ = remove_owned_skill_dir(&skill_dir);
                }
                return Err(err);
            }
            if let Some(prev_path) = old_native_to_remove {
                if let Err(err) = remove_owned_file(&prev_path) {
                    log::warn!(
                        "Sub-agent '{id}' switched to skill on '{app}', old native file cleanup failed: {err}"
                    );
                }
            }
            return Ok(());
        }

        // Native deployment requires native host support.
        if !target.native {
            return Err(AppError::InvalidInput(format!(
                "App '{app}' does not support native sub-agents; use asSkill export instead"
            )));
        }
        let agents_dir = target.agents_dir.as_ref().ok_or_else(|| {
            AppError::InvalidInput(format!("Native agents directory unavailable for '{app}'"))
        })?;
        fs::create_dir_all(agents_dir).map_err(|e| AppError::io(agents_dir, e))?;

        let dest_path = ensure_confined_child(agents_dir, &record.file_name)?;
        let adapted = adapt_markdown_for_target(&source_md, &target.app_type);
        let adapted_bytes = adapted.as_bytes();
        let adapted_hash = sha256_hex(adapted_bytes);

        let owned_same_file = existing_dep
            .is_some_and(|d| d.owned && !d.as_skill && PathBuf::from(&d.target_path) == dest_path);

        let mut reuse_existing_unowned = None;
        let mut prev_native_bytes: Option<Vec<u8>> = None;
        if fs::symlink_metadata(&dest_path).is_ok() {
            if !owned_same_file {
                // Never destructively overwrite a pre-existing native/foreign file.
                let existing_bytes =
                    fs::read(&dest_path).map_err(|e| AppError::io(&dest_path, e))?;
                let existing_norm =
                    normalized_content_hash(&String::from_utf8_lossy(&existing_bytes));
                let adapted_norm = normalized_content_hash(&adapted);
                if existing_norm == adapted_norm {
                    reuse_existing_unowned = Some(sha256_hex(&existing_bytes));
                } else {
                    return Err(AppError::Conflict(format!(
                        "Refusing to overwrite pre-existing file: {}",
                        dest_path.display()
                    )));
                }
            } else {
                verify_owned_file_for_update(
                    agents_dir,
                    &dest_path,
                    existing_dep.and_then(|d| d.target_hash.as_deref()),
                )?;
                prev_native_bytes =
                    Some(fs::read(&dest_path).map_err(|e| AppError::io(&dest_path, e))?);
            }
        }

        // If switching asSkill -> native, validate previous owned skill dir up
        // front, write new native file + commit DB FIRST, and only remove the old
        // skill artifact after the mode switch has completely succeeded.
        let old_skill_to_remove = if let Some(prev) = existing_dep {
            if prev.as_skill && prev.owned {
                let prev_path = PathBuf::from(&prev.target_path);
                let skills_dir = target.skills_dir.as_ref().ok_or_else(|| {
                    AppError::InvalidInput(format!(
                        "Cannot safely switch mode for '{app}': skills directory unavailable"
                    ))
                })?;
                verify_owned_skill_dir_for_removal(
                    skills_dir,
                    &prev_path,
                    prev.target_hash.as_deref(),
                )?;
                Some(prev_path)
            } else {
                None
            }
        } else {
            None
        };

        if let Some(existing_hash) = reuse_existing_unowned {
            let dep = SubagentDeploymentRow {
                subagent_id: record.id.clone(),
                app: app.to_string(),
                as_skill: false,
                target_path: dest_path.to_string_lossy().into_owned(),
                target_hash: Some(existing_hash),
                owned: false,
                updated_at: now_ts(),
            };
            db.upsert_subagent_deployment(&dep)?;
            if let Some(prev_path) = old_skill_to_remove {
                if let Err(err) = remove_owned_skill_dir(&prev_path) {
                    log::warn!(
                        "Sub-agent '{id}' switched to native on '{app}', old skill cleanup failed: {err}"
                    );
                }
            }
            return Ok(());
        }

        atomic_write(&dest_path, adapted_bytes)?;
        let dep = SubagentDeploymentRow {
            subagent_id: record.id.clone(),
            app: app.to_string(),
            as_skill: false,
            target_path: dest_path.to_string_lossy().into_owned(),
            target_hash: Some(adapted_hash),
            owned: true,
            updated_at: now_ts(),
        };
        if let Err(err) = db.upsert_subagent_deployment(&dep) {
            if let Some(prev) = prev_native_bytes {
                let _ = atomic_write(&dest_path, &prev);
            } else if !owned_same_file {
                let _ = fs::remove_file(&dest_path);
            }
            return Err(err);
        }
        if let Some(prev_path) = old_skill_to_remove {
            if let Err(err) = remove_owned_skill_dir(&prev_path) {
                log::warn!(
                    "Sub-agent '{id}' switched to native on '{app}', old skill cleanup failed: {err}"
                );
            }
        }
        Ok(())
    }

    // ========== Refresh / discovery / deduplication ==========

    fn refresh_locked(
        db: &Arc<Database>,
        env: &SubagentEnv,
        plugin_snapshot: &PluginInventorySnapshot,
        warnings: &mut Vec<String>,
    ) -> Result<(), AppError> {
        fs::create_dir_all(&env.ssot_dir).map_err(|e| AppError::io(&env.ssot_dir, e))?;

        let mut records = db.list_subagents()?;
        let hidden_sources: HashMap<String, SubagentHiddenSourceRow> = db
            .list_subagent_hidden_sources()?
            .into_iter()
            .map(|h| (h.source_key.clone(), h))
            .collect();

        let mut by_id: HashMap<String, usize> = records
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.clone(), i))
            .collect();
        let mut taken_files: HashSet<String> = records
            .iter()
            .map(|r| r.file_name.to_ascii_lowercase())
            .collect();
        let mut norm_hash_to_id: HashMap<String, String> = HashMap::new();
        for rec in &records {
            if rec.hidden {
                continue;
            }
            if let Ok(path) = ensure_confined_child(&env.ssot_dir, &rec.file_name) {
                if let Some(nh) = normalized_from_path(&path) {
                    norm_hash_to_id.entry(nh).or_insert_with(|| rec.id.clone());
                }
            }
        }

        // 1. Discover loose standalone agents/*.md across enabled hosts.
        let standalone = discover_standalone_agents(env, warnings);
        for cand in standalone {
            let src_key = standalone_source_key(&cand.path);
            let hash_key = format!("standalone-hash:{}", cand.norm_hash);
            let hidden_by_path = hidden_sources.get(&src_key).is_some_and(|h| {
                h.content_hash
                    .as_deref()
                    .is_none_or(|hash| hash == cand.exact_hash)
            });
            if hidden_by_path || hidden_sources.contains_key(&hash_key) {
                continue;
            }

            let matched_id = norm_hash_to_id.get(&cand.norm_hash).cloned();
            let subagent_id = if let Some(id) = matched_id {
                id
            } else {
                // Skip if a deployment already tracks this exact path and belongs to an existing record.
                let new_id = format!("subagent-{}", Uuid::new_v4());
                let file_name = choose_unique_filename(
                    agent_file_stem(&cand.file_name),
                    &cand.source_label,
                    &taken_files,
                );
                let ssot_path = ensure_confined_child(&env.ssot_dir, &file_name)?;
                atomic_write(&ssot_path, cand.content.as_bytes())?;
                let rec = SubagentRecord {
                    id: new_id.clone(),
                    file_name: file_name.clone(),
                    name: cand.name.clone(),
                    description: cand.description.clone(),
                    revision: cand.exact_hash.clone(),
                    local_override: false,
                    hidden: false,
                    plugin_source: None,
                    plugin_version: None,
                    baseline_hash: Some(cand.exact_hash.clone()),
                    upstream_hash: None,
                    source_kind: "standalone".to_string(),
                    updated_at: now_ts(),
                };
                if let Err(err) = db.upsert_subagent(&rec) {
                    let _ = fs::remove_file(&ssot_path);
                    return Err(err);
                }
                taken_files.insert(file_name.to_ascii_lowercase());
                norm_hash_to_id.insert(cand.norm_hash.clone(), new_id.clone());
                by_id.insert(new_id.clone(), records.len());
                records.push(rec);
                new_id
            };

            if cand.record_native_deployment {
                // Record pre-existing native file as unowned so we never overwrite or delete it.
                let existing = db.get_subagent_deployments(&subagent_id)?;
                if !existing.iter().any(|d| d.app == cand.app) {
                    db.upsert_subagent_deployment(&SubagentDeploymentRow {
                        subagent_id: subagent_id.clone(),
                        app: cand.app.clone(),
                        as_skill: false,
                        target_path: cand.path.to_string_lossy().into_owned(),
                        target_hash: Some(cand.exact_hash.clone()),
                        owned: false,
                        updated_at: now_ts(),
                    })?;
                }
            }
        }

        // 2. Discover enabled plugin-supplied agents via B01 inventory.
        //    Disabled plugins are NOT imported; existing memberships for disabled
        //    plugins are preserved with `enabled = false`, and unresolved enabled
        //    plugins retain their prior origin state unchanged.
        let plugin_discovery = discover_plugin_agents(plugin_snapshot, warnings);
        let existing_origins = db.list_all_subagent_plugin_origins()?;
        let mut origin_map: HashMap<(String, String, String), String> = HashMap::new();
        for o in &existing_origins {
            origin_map.insert(
                (o.app.clone(), o.plugin_id.clone(), o.agent_rel_path.clone()),
                o.subagent_id.clone(),
            );
        }

        let mut reconciled_origins: Vec<SubagentPluginOriginRow> = Vec::new();
        let ts = now_ts();

        // Preserve disabled memberships and retain unresolved enabled origins
        // for apps present in `ok_apps`.
        for prev in &existing_origins {
            if !plugin_snapshot.ok_apps.contains(&prev.app) {
                continue;
            }
            let plugin_pair = (prev.app.clone(), prev.plugin_id.clone());
            if plugin_discovery.disabled_plugins.contains(&plugin_pair) {
                let mut disabled_row = prev.clone();
                disabled_row.enabled = false;
                disabled_row.updated_at = ts;
                reconciled_origins.push(disabled_row);
            } else if plugin_discovery.unresolved_plugins.contains(&plugin_pair) {
                reconciled_origins.push(prev.clone());
            }
        }

        for cand in plugin_discovery.candidates {
            let src_key =
                plugin_source_key(&cand.origin.app, &cand.origin.id, &cand.agent_rel_path);
            let plugin_key = (
                cand.origin.app.clone(),
                cand.origin.id.clone(),
                cand.agent_rel_path.clone(),
            );

            // Match existing sub-agent by: (1) existing plugin origin link,
            // (2) exact normalized content hash.
            let matched_id = origin_map
                .get(&plugin_key)
                .cloned()
                .or_else(|| norm_hash_to_id.get(&cand.norm_hash).cloned());

            let subagent_id = if let Some(id) = matched_id {
                if let Some(&idx) = by_id.get(&id) {
                    let rec = &mut records[idx];
                    if rec.hidden || hidden_sources.contains_key(&src_key) {
                        reconciled_origins.push(SubagentPluginOriginRow {
                            subagent_id: rec.id.clone(),
                            app: cand.origin.app.clone(),
                            plugin_id: cand.origin.id.clone(),
                            plugin_name: cand.origin.name.clone(),
                            plugin_version: cand.origin.version.clone(),
                            install_path: cand.origin.install_path.clone(),
                            agent_rel_path: cand.agent_rel_path.clone(),
                            enabled: true,
                            updated_at: ts,
                        });
                        continue;
                    }

                    // Check if upstream plugin content changed.
                    let prev_upstream = rec
                        .upstream_hash
                        .as_deref()
                        .or(rec.baseline_hash.as_deref());
                    if prev_upstream != Some(cand.exact_hash.as_str())
                        && rec.plugin_source.as_deref() == Some(cand.origin.id.as_str())
                    {
                        if rec.local_override {
                            rec.upstream_hash = Some(cand.exact_hash.clone());
                            rec.plugin_version = cand.origin.version.clone();
                            rec.updated_at = ts;
                            db.upsert_subagent(rec)?;
                            warnings.push(format!(
                                "Plugin '{}' updated sub-agent '{}', local override preserved",
                                cand.origin.name, rec.name
                            ));
                        } else {
                            let ssot_path = ensure_confined_child(&env.ssot_dir, &rec.file_name)?;
                            let prev_bytes = fs::read(&ssot_path).ok();
                            atomic_write(&ssot_path, cand.content.as_bytes())?;
                            rec.name = cand.name.clone();
                            rec.description = cand.description.clone();
                            rec.revision = cand.exact_hash.clone();
                            rec.baseline_hash = Some(cand.exact_hash.clone());
                            rec.upstream_hash = Some(cand.exact_hash.clone());
                            rec.plugin_version = cand.origin.version.clone();
                            rec.updated_at = ts;
                            if let Err(err) = db.upsert_subagent(rec) {
                                if let Some(prev) = prev_bytes {
                                    let _ = atomic_write(&ssot_path, &prev);
                                }
                                return Err(err);
                            }
                            norm_hash_to_id.insert(cand.norm_hash.clone(), rec.id.clone());
                            Self::resync_owned_deployments_locked(
                                db,
                                env,
                                rec,
                                &cand.content,
                                warnings,
                            )?;
                        }
                    } else if rec.plugin_source.is_none() {
                        // Exact match with an already tracked standalone agent:
                        // attach plugin provenance without replacing user metadata.
                        rec.plugin_source = Some(cand.origin.id.clone());
                        rec.plugin_version = cand.origin.version.clone();
                        rec.upstream_hash = Some(cand.exact_hash.clone());
                        rec.updated_at = ts;
                        db.upsert_subagent(rec)?;
                    }
                }
                id
            } else {
                // Only suppress exact scoped plugin source identity, never a broad plugin-id.
                if hidden_sources.contains_key(&src_key) {
                    continue;
                }
                let new_id = format!("subagent-{}", Uuid::new_v4());
                let plugin_slug = safe_slug(&cand.origin.name, 32);
                let file_name = choose_unique_filename(
                    agent_file_stem(&cand.file_name),
                    &plugin_slug,
                    &taken_files,
                );
                let ssot_path = ensure_confined_child(&env.ssot_dir, &file_name)?;
                atomic_write(&ssot_path, cand.content.as_bytes())?;
                let rec = SubagentRecord {
                    id: new_id.clone(),
                    file_name: file_name.clone(),
                    name: cand.name.clone(),
                    description: cand.description.clone(),
                    revision: cand.exact_hash.clone(),
                    local_override: false,
                    hidden: false,
                    plugin_source: Some(cand.origin.id.clone()),
                    plugin_version: cand.origin.version.clone(),
                    baseline_hash: Some(cand.exact_hash.clone()),
                    upstream_hash: Some(cand.exact_hash.clone()),
                    source_kind: "plugin".to_string(),
                    updated_at: ts,
                };
                if let Err(err) = db.upsert_subagent(&rec) {
                    let _ = fs::remove_file(&ssot_path);
                    return Err(err);
                }
                taken_files.insert(file_name.to_ascii_lowercase());
                norm_hash_to_id.insert(cand.norm_hash.clone(), new_id.clone());
                by_id.insert(new_id.clone(), records.len());
                records.push(rec);
                new_id
            };

            reconciled_origins.push(SubagentPluginOriginRow {
                subagent_id,
                app: cand.origin.app.clone(),
                plugin_id: cand.origin.id.clone(),
                plugin_name: cand.origin.name.clone(),
                plugin_version: cand.origin.version.clone(),
                install_path: cand.origin.install_path.clone(),
                agent_rel_path: cand.agent_rel_path.clone(),
                enabled: true,
                updated_at: ts,
            });
        }

        // Reconcile plugin origins strictly for ok_apps (never wipe apps whose CLI failed).
        db.replace_subagent_plugin_origins_for_apps(&plugin_snapshot.ok_apps, &reconciled_origins)?;
        Ok(())
    }

    fn resync_owned_deployments_locked(
        db: &Arc<Database>,
        env: &SubagentEnv,
        record: &SubagentRecord,
        source_markdown: &str,
        warnings: &mut Vec<String>,
    ) -> Result<(), AppError> {
        let deployments = db.get_subagent_deployments(&record.id)?;
        for mut dep in deployments {
            if !dep.owned {
                continue;
            }
            let Some(target) = env.find_target(&dep.app) else {
                continue;
            };
            let target_path = PathBuf::from(&dep.target_path);
            if dep.as_skill {
                let Some(skills_dir) = &target.skills_dir else {
                    continue;
                };
                if let Err(err) = verify_owned_skill_dir_for_update(
                    skills_dir,
                    &target_path,
                    dep.target_hash.as_deref(),
                ) {
                    warnings.push(format!(
                        "Skipped resync of '{}' to {} (skill): {err}",
                        record.name, dep.app
                    ));
                    continue;
                }
                let rendered =
                    render_skill_markdown(source_markdown, &record.name, &record.description);
                let new_hash = sha256_hex(rendered.as_bytes());
                let skill_md = target_path.join("SKILL.md");
                let prev_bytes = match fs::read(&skill_md) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        warnings.push(format!(
                            "Skipped resync of '{}' to {} (skill): failed to snapshot previous file: {err}",
                            record.name, dep.app
                        ));
                        continue;
                    }
                };
                if let Err(err) = atomic_write(&skill_md, rendered.as_bytes()) {
                    warnings.push(format!(
                        "Failed to resync '{}' to {} (skill): {err}",
                        record.name, dep.app
                    ));
                    continue;
                }
                dep.target_hash = Some(new_hash);
                dep.updated_at = now_ts();
                if let Err(err) = db.upsert_subagent_deployment(&dep) {
                    match atomic_write(&skill_md, &prev_bytes) {
                        Ok(()) => warnings.push(format!(
                            "Failed to update resync metadata for '{}' on {} (skill); restored previous target so future resync can retry: {err}",
                            record.name, dep.app
                        )),
                        Err(restore_err) => warnings.push(format!(
                            "Failed to update resync metadata for '{}' on {} (skill): {err}; rollback failed: {restore_err}",
                            record.name, dep.app
                        )),
                    }
                    continue;
                }
            } else {
                let Some(agents_dir) = &target.agents_dir else {
                    continue;
                };
                if let Err(err) = verify_owned_file_for_update(
                    agents_dir,
                    &target_path,
                    dep.target_hash.as_deref(),
                ) {
                    warnings.push(format!(
                        "Skipped resync of '{}' to {}: {err}",
                        record.name, dep.app
                    ));
                    continue;
                }
                let adapted = adapt_markdown_for_target(source_markdown, &target.app_type);
                let new_hash = sha256_hex(adapted.as_bytes());
                let prev_bytes = match fs::read(&target_path) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        warnings.push(format!(
                            "Skipped resync of '{}' to {}: failed to snapshot previous file: {err}",
                            record.name, dep.app
                        ));
                        continue;
                    }
                };
                if let Err(err) = atomic_write(&target_path, adapted.as_bytes()) {
                    warnings.push(format!(
                        "Failed to resync '{}' to {}: {err}",
                        record.name, dep.app
                    ));
                    continue;
                }
                dep.target_hash = Some(new_hash);
                dep.updated_at = now_ts();
                if let Err(err) = db.upsert_subagent_deployment(&dep) {
                    match atomic_write(&target_path, &prev_bytes) {
                        Ok(()) => warnings.push(format!(
                            "Failed to update resync metadata for '{}' on {}; restored previous target so future resync can retry: {err}",
                            record.name, dep.app
                        )),
                        Err(restore_err) => warnings.push(format!(
                            "Failed to update resync metadata for '{}' on {}: {err}; rollback failed: {restore_err}",
                            record.name, dep.app
                        )),
                    }
                    continue;
                }
            }
        }
        Ok(())
    }
}

// ========== Discovery helpers ==========

fn discover_standalone_agents(
    env: &SubagentEnv,
    warnings: &mut Vec<String>,
) -> Vec<StandaloneCandidate> {
    let mut out = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    for target in &env.targets {
        if let Some(dir) = &target.agents_dir {
            scan_agents_dir(
                dir,
                &target.app,
                &target.app,
                true,
                &mut seen_paths,
                &mut out,
                warnings,
            );
        }
        for extra in &target.extra_discovery_dirs {
            scan_agents_dir(
                &extra.dir,
                &extra.app,
                &extra.source_label,
                extra.record_native_deployment,
                &mut seen_paths,
                &mut out,
                warnings,
            );
        }
    }
    out
}

fn scan_agents_dir(
    dir: &Path,
    app: &str,
    source_label: &str,
    record_native_deployment: bool,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<StandaloneCandidate>,
    warnings: &mut Vec<String>,
) {
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return;
    }
    let Ok(canon_dir) = dir.canonicalize() else {
        return;
    };
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(err) => {
            warnings.push(format!(
                "Failed to read agents dir {}: {err}",
                dir.display()
            ));
            return;
        }
    };

    let mut files: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten().take(MAX_DISCOVERY_FILES_PER_DIR) {
        let p = entry.path();
        if p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().ends_with(".md"))
        {
            files.push(p);
        }
    }
    files.sort();

    for path in files {
        let Some(file_name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        if validate_agent_filename(&file_name).is_err() {
            warnings.push(format!(
                "Skipped invalid agent filename in {source_label}: {file_name}"
            ));
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        if meta.len() > MAX_AGENT_FILE_BYTES {
            warnings.push(format!(
                "Skipped oversized agent file in {source_label}: {file_name}"
            ));
            continue;
        }
        let Ok(canon_file) = path.canonicalize() else {
            continue;
        };
        if !canon_file.starts_with(&canon_dir) {
            warnings.push(format!(
                "Skipped out-of-root agent file in {source_label}: {file_name}"
            ));
            continue;
        }
        if !seen_paths.insert(canon_file) {
            continue;
        }
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(err) => {
                warnings.push(format!(
                    "Failed to read agent '{}' from {source_label}: {err}",
                    path.display()
                ));
                continue;
            }
        };
        let parsed = parse_agent_frontmatter(&content);
        let name = parsed
            .name
            .unwrap_or_else(|| agent_file_stem(&file_name).to_string());
        let exact_hash = sha256_hex(content.as_bytes());
        let norm_hash = normalized_content_hash(&content);
        out.push(StandaloneCandidate {
            app: app.to_string(),
            source_label: source_label.to_string(),
            path,
            file_name,
            content,
            exact_hash,
            norm_hash,
            name,
            description: parsed.description,
            record_native_deployment,
        });
    }
}

struct PluginDiscoveryResult {
    candidates: Vec<PluginCandidate>,
    disabled_plugins: HashSet<(String, String)>,
    unresolved_plugins: HashSet<(String, String)>,
}

fn discover_plugin_agents(
    snapshot: &PluginInventorySnapshot,
    warnings: &mut Vec<String>,
) -> PluginDiscoveryResult {
    let mut result = PluginDiscoveryResult {
        candidates: Vec::new(),
        disabled_plugins: HashSet::new(),
        unresolved_plugins: HashSet::new(),
    };
    for origin in &snapshot.plugins {
        let plugin_pair = (origin.app.clone(), origin.id.clone());
        // Do not import disabled plugins; mark them so existing memberships are
        // preserved with `enabled = false`.
        if !origin.enabled {
            result.disabled_plugins.insert(plugin_pair);
            continue;
        }
        let Some(root) = plugin_inventory::resolve_plugin_root(origin) else {
            result.unresolved_plugins.insert(plugin_pair);
            warnings.push(format!(
                "Could not resolve plugin root for '{}' ({}); retaining prior origins",
                origin.name, origin.app
            ));
            continue;
        };
        let Some(agents_dir) = plugin_inventory::resolve_plugin_agents_dir(origin) else {
            // Distinguish genuinely absent `agents/` from symlinked/unreadable `agents/`.
            if fs::symlink_metadata(root.join("agents")).is_ok() {
                result.unresolved_plugins.insert(plugin_pair);
                warnings.push(format!(
                    "Plugin '{}' ({}) agents directory is unsafe or unreadable; retaining prior origins",
                    origin.name, origin.app
                ));
            }
            continue;
        };
        let Ok(canon_root) = agents_dir.canonicalize() else {
            result.unresolved_plugins.insert(plugin_pair);
            continue;
        };
        let mut found = Vec::new();
        let had_io_error = !walk_plugin_agents_dir(
            &agents_dir,
            &canon_root,
            &agents_dir,
            0,
            &mut found,
            warnings,
        );
        if had_io_error {
            result.unresolved_plugins.insert(plugin_pair.clone());
        }
        found.sort();

        for (rel_path, path) in found {
            let Some(file_name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            if validate_agent_filename(&file_name).is_err() {
                warnings.push(format!(
                    "Skipped invalid plugin agent filename in {} ({}): {file_name}",
                    origin.name, origin.app
                ));
                continue;
            }
            let content = match fs::read_to_string(&path) {
                Ok(c) => c,
                Err(err) => {
                    result.unresolved_plugins.insert(plugin_pair.clone());
                    warnings.push(format!(
                        "Failed to read plugin agent '{}' from {}: {err}",
                        rel_path, origin.name
                    ));
                    continue;
                }
            };
            let parsed = parse_agent_frontmatter(&content);
            let name = parsed
                .name
                .unwrap_or_else(|| agent_file_stem(&file_name).to_string());
            let exact_hash = sha256_hex(content.as_bytes());
            let norm_hash = normalized_content_hash(&content);
            result.candidates.push(PluginCandidate {
                origin: origin.clone(),
                agent_rel_path: rel_path,
                file_name,
                content,
                exact_hash,
                norm_hash,
                name,
                description: parsed.description,
            });
        }
    }
    result
}

/// Returns `true` if all visited directories were read without IO errors.
fn walk_plugin_agents_dir(
    current: &Path,
    canon_root: &Path,
    base_dir: &Path,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
    warnings: &mut Vec<String>,
) -> bool {
    if depth > MAX_PLUGIN_AGENT_DEPTH || out.len() >= MAX_DISCOVERY_FILES_PER_DIR {
        return true;
    }
    let entries = match fs::read_dir(current) {
        Ok(e) => e,
        Err(err) => {
            warnings.push(format!(
                "Failed to read plugin agents dir {}: {err}",
                current.display()
            ));
            return false;
        }
    };
    let mut ok = true;
    for entry in entries.flatten().take(MAX_DISCOVERY_FILES_PER_DIR) {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let Ok(canon) = path.canonicalize() else {
            continue;
        };
        if !canon.starts_with(canon_root) {
            continue;
        }
        if meta.is_dir() {
            if !walk_plugin_agents_dir(&path, canon_root, base_dir, depth + 1, out, warnings) {
                ok = false;
            }
        } else if meta.is_file()
            && meta.len() <= MAX_AGENT_FILE_BYTES
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(".md"))
        {
            let Ok(rel) = path.strip_prefix(base_dir) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            out.push((rel_str, path));
        }
    }
    ok
}

// ========== Ownership verification & safe filesystem helpers ==========

fn verify_owned_file_for_update(
    root: &Path,
    target_path: &Path,
    expected_hash: Option<&str>,
) -> Result<(), AppError> {
    if !is_confined_regular_file(root, target_path) {
        return Err(AppError::Conflict(format!(
            "Target file is missing, symlinked, or outside root: {}",
            target_path.display()
        )));
    }
    if let Some(expected) = expected_hash {
        let actual = sha256_hex(&fs::read(target_path).map_err(|e| AppError::io(target_path, e))?);
        if actual != expected {
            return Err(AppError::Conflict(format!(
                "Target file was modified externally: {}",
                target_path.display()
            )));
        }
    }
    Ok(())
}

fn verify_owned_file_for_removal(
    root: &Path,
    target_path: &Path,
    expected_hash: Option<&str>,
) -> Result<(), AppError> {
    if fs::symlink_metadata(target_path).is_err() {
        return Ok(());
    }
    verify_owned_file_for_update(root, target_path, expected_hash)
}

fn verify_owned_skill_dir_for_update(
    skills_root: &Path,
    skill_dir: &Path,
    expected_hash: Option<&str>,
) -> Result<(), AppError> {
    let root_meta = fs::symlink_metadata(skills_root).map_err(|e| AppError::io(skills_root, e))?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(AppError::Conflict(format!(
            "Skills root is unsafe: {}",
            skills_root.display()
        )));
    }
    let dir_meta = fs::symlink_metadata(skill_dir).map_err(|e| AppError::io(skill_dir, e))?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Err(AppError::Conflict(format!(
            "Skill directory is symlinked or not a directory: {}",
            skill_dir.display()
        )));
    }
    let canon_root = skills_root
        .canonicalize()
        .map_err(|e| AppError::io(skills_root, e))?;
    let canon_dir = skill_dir
        .canonicalize()
        .map_err(|e| AppError::io(skill_dir, e))?;
    if !canon_dir.starts_with(&canon_root) || canon_dir == canon_root {
        return Err(AppError::Conflict(format!(
            "Skill directory escapes root: {}",
            skill_dir.display()
        )));
    }
    let skill_md = skill_dir.join("SKILL.md");
    if !is_confined_regular_file(skill_dir, &skill_md) {
        return Err(AppError::Conflict(format!(
            "Skill directory missing safe SKILL.md: {}",
            skill_dir.display()
        )));
    }
    if let Some(expected) = expected_hash {
        let actual = sha256_hex(&fs::read(&skill_md).map_err(|e| AppError::io(&skill_md, e))?);
        if actual != expected {
            return Err(AppError::Conflict(format!(
                "Exported SKILL.md was modified externally: {}",
                skill_md.display()
            )));
        }
    }
    Ok(())
}

fn verify_owned_skill_dir_for_removal(
    skills_root: &Path,
    skill_dir: &Path,
    expected_hash: Option<&str>,
) -> Result<(), AppError> {
    if fs::symlink_metadata(skill_dir).is_err() {
        return Ok(());
    }
    verify_owned_skill_dir_for_update(skills_root, skill_dir, expected_hash)
}

fn remove_owned_file(path: &Path) -> Result<(), AppError> {
    if fs::symlink_metadata(path).is_err() {
        return Ok(());
    }
    fs::remove_file(path).map_err(|e| AppError::io(path, e))
}

fn remove_owned_skill_dir(skill_dir: &Path) -> Result<(), AppError> {
    if fs::symlink_metadata(skill_dir).is_err() {
        return Ok(());
    }
    let skill_md = skill_dir.join("SKILL.md");
    if fs::symlink_metadata(&skill_md).is_ok() {
        fs::remove_file(&skill_md).map_err(|e| AppError::io(&skill_md, e))?;
    }
    // Only remove the directory itself if it is now empty so foreign extra
    // files placed inside it by the user are never destroyed.
    let is_empty = fs::read_dir(skill_dir)
        .map_err(|e| AppError::io(skill_dir, e))?
        .next()
        .is_none();
    if is_empty {
        fs::remove_dir(skill_dir).map_err(|e| AppError::io(skill_dir, e))?;
    }
    Ok(())
}

fn ensure_real_skills_root(app_root: &Path, skills_dir: &Path) -> Result<(), AppError> {
    if skills_dir.starts_with(app_root) {
        if let Ok(root_meta) = fs::symlink_metadata(app_root) {
            if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
                return Err(AppError::InvalidInput(format!(
                    "App root must be a real directory: {}",
                    app_root.display()
                )));
            }
        }
        let mut cursor = app_root.to_path_buf();
        if let Ok(rel) = skills_dir.strip_prefix(app_root) {
            for comp in rel.components() {
                cursor.push(comp);
                match fs::symlink_metadata(&cursor) {
                    Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                        return Err(AppError::InvalidInput(format!(
                            "Skills directory path contains a symlink or non-directory: {}",
                            cursor.display()
                        )));
                    }
                    Ok(_) | Err(_) => {}
                }
            }
        }
    }
    if let Ok(meta) = fs::symlink_metadata(skills_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(AppError::InvalidInput(format!(
                "Skills root must be a real directory: {}",
                skills_dir.display()
            )));
        }
        if skills_dir.starts_with(app_root) && fs::symlink_metadata(app_root).is_ok() {
            let canon_root = app_root
                .canonicalize()
                .map_err(|e| AppError::io(app_root, e))?;
            let canon_skills = skills_dir
                .canonicalize()
                .map_err(|e| AppError::io(skills_dir, e))?;
            if !canon_skills.starts_with(&canon_root) {
                return Err(AppError::InvalidInput(format!(
                    "Skills root escapes app root: {}",
                    skills_dir.display()
                )));
            }
        }
    }
    Ok(())
}

fn verify_created_dir_confined(parent: &Path, child: &Path) -> Result<(), AppError> {
    let parent_meta = fs::symlink_metadata(parent).map_err(|e| AppError::io(parent, e))?;
    if parent_meta.file_type().is_symlink() || !parent_meta.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "Parent directory must be a real directory: {}",
            parent.display()
        )));
    }
    let child_meta = fs::symlink_metadata(child).map_err(|e| AppError::io(child, e))?;
    if child_meta.file_type().is_symlink() || !child_meta.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "Target directory must be a real directory: {}",
            child.display()
        )));
    }
    if child.starts_with(parent) {
        let canon_parent = parent.canonicalize().map_err(|e| AppError::io(parent, e))?;
        let canon_child = child.canonicalize().map_err(|e| AppError::io(child, e))?;
        if !canon_child.starts_with(&canon_parent) {
            return Err(AppError::InvalidInput(format!(
                "Target directory escapes parent: {}",
                child.display()
            )));
        }
    }
    Ok(())
}

fn verify_owned_hash_if_present(path: &Path, expected_hash: Option<&str>) -> Result<(), AppError> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(AppError::Conflict(format!(
            "Target file is symlinked or not a regular file: {}",
            path.display()
        )));
    }
    if let Some(expected) = expected_hash {
        let actual = sha256_hex(&fs::read(path).map_err(|e| AppError::io(path, e))?);
        if actual != expected {
            return Err(AppError::Conflict(format!(
                "Target file was modified externally: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn backup_ssot_bytes(
    backup_dir: &Path,
    id: &str,
    file_name: &str,
    bytes: &[u8],
) -> Result<PathBuf, AppError> {
    fs::create_dir_all(backup_dir).map_err(|e| AppError::io(backup_dir, e))?;
    let ts = chrono::Utc::now().timestamp_millis();
    let backup_name = format!("{ts}-{}-{}", safe_slug(id, 32), file_name);
    let dest = backup_dir.join(backup_name);
    atomic_write(&dest, bytes)?;
    // Verify the persisted backup matches source bytes before any destructive step.
    let expected = sha256_hex(bytes);
    let written = fs::read(&dest).map_err(|e| AppError::io(&dest, e))?;
    if sha256_hex(&written) != expected {
        return Err(AppError::InvalidInput(format!(
            "Backup verification failed for {}",
            dest.display()
        )));
    }
    Ok(dest)
}

fn restore_owned_snapshots(snapshots: &[&(PathBuf, Vec<u8>, bool)]) {
    for (path, bytes, is_skill) in snapshots.iter().rev() {
        if *is_skill {
            if let Err(err) = fs::create_dir_all(path) {
                log::warn!("Failed to restore skill dir {}: {err}", path.display());
                continue;
            }
            let skill_md = path.join("SKILL.md");
            if let Err(err) = atomic_write(&skill_md, bytes) {
                log::warn!("Failed to restore skill file {}: {err}", skill_md.display());
            }
        } else if let Err(err) = atomic_write(path, bytes) {
            log::warn!("Failed to restore agent file {}: {err}", path.display());
        }
    }
}

// ========== Helpers ==========

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

fn plugin_source_key(app: &str, plugin_id: &str, rel_path: &str) -> String {
    format!("plugin:{app}:{plugin_id}:{rel_path}")
}

fn standalone_source_key(path: &Path) -> String {
    let key = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned();
    format!("standalone:{key}")
}

fn normalized_from_path(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    Some(normalized_content_hash(&text))
}

fn build_single_row(
    record: &SubagentRecord,
    origins: &[SubagentPluginOriginRow],
    deployments: &[SubagentDeploymentRow],
) -> AgentRow {
    let mut plugin_names = BTreeSet::new();
    let mut plugin_apps = BTreeSet::new();
    for o in origins {
        if o.enabled {
            plugin_names.insert(o.plugin_name.clone());
            plugin_apps.insert(o.app.clone());
        }
    }
    let deps: Vec<AgentDeployment> = deployments
        .iter()
        .map(|d| AgentDeployment {
            app: d.app.clone(),
            as_skill: d.as_skill,
        })
        .collect();
    AgentRow {
        id: record.id.clone(),
        name: record.name.clone(),
        description: record.description.clone(),
        revision: record.revision.clone(),
        plugin_names: plugin_names.into_iter().collect(),
        plugin_apps: plugin_apps.into_iter().collect(),
        local_override: record.local_override,
        deployments: deps,
        sync_warnings: Vec::new(),
    }
}

fn build_agent_rows(
    records: &[SubagentRecord],
    origins: &[SubagentPluginOriginRow],
    deployments: &[SubagentDeploymentRow],
) -> Vec<AgentRow> {
    let mut origins_by_id: BTreeMap<&str, Vec<SubagentPluginOriginRow>> = BTreeMap::new();
    for o in origins {
        origins_by_id
            .entry(o.subagent_id.as_str())
            .or_default()
            .push(o.clone());
    }
    let mut deps_by_id: BTreeMap<&str, Vec<SubagentDeploymentRow>> = BTreeMap::new();
    for d in deployments {
        deps_by_id
            .entry(d.subagent_id.as_str())
            .or_default()
            .push(d.clone());
    }

    records
        .iter()
        .filter(|r| !r.hidden)
        .map(|rec| {
            let o = origins_by_id
                .get(rec.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let d = deps_by_id
                .get(rec.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            build_single_row(rec, o, d)
        })
        .collect()
}
