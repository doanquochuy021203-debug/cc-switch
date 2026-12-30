//! Tauri IPC commands for B01 plugin skill discovery, cross-agent auto-sync,
//! and plugin-owned skill hide/unhide.

use crate::services::skill::{SkillService, SkillSyncStatus};
use crate::store::AppState;
use tauri::State;

/// Read current sync state, installed compatible apps, plugin origins,
/// hidden/override/update flags, and per-cell exceptions without running CLIs.
#[tauri::command]
pub async fn skill_sync_status(app_state: State<'_, AppState>) -> Result<SkillSyncStatus, String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || {
        SkillService::get_skill_sync_status(&db).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Skill sync status task failed: {e}"))?
}

/// Run an explicit plugin skill inventory scan and sync eligible non-hidden
/// skills to all installed compatible apps (respecting origin apps & opt-outs).
#[tauri::command]
pub async fn skill_sync_now(app_state: State<'_, AppState>) -> Result<SkillSyncStatus, String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || {
        SkillService::sync_skills_now(&db).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Skill sync task failed: {e}"))?
}

/// Persist the global auto-sync flag; turning it on runs an immediate sync pass.
#[tauri::command]
pub async fn skill_set_auto_sync(
    enabled: bool,
    app_state: State<'_, AppState>,
) -> Result<SkillSyncStatus, String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || {
        SkillService::set_skill_auto_sync(&db, enabled).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Skill auto-sync update failed: {e}"))?
}

/// Hide or unhide a plugin-owned skill without modifying host plugin caches.
#[tauri::command]
pub async fn skill_set_hidden(
    id: String,
    hidden: bool,
    app_state: State<'_, AppState>,
) -> Result<(), String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || {
        SkillService::set_skill_hidden(&db, &id, hidden).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Skill visibility update failed: {e}"))?
}
