//! Tauri IPC commands for Skill workspace editing, guarded upstream updates,
//! and explicit permanent deletion.

use super::run_db_task;
use super::skill::SkillServiceState;
use crate::services::skill::{
    SkillService, SkillUpdatePreview, SkillWorkspace, SkillWorkspaceSaveRequest,
};
use crate::store::AppState;
use tauri::State;

/// Load metadata, file listing, modification flags, and revision for a Skill workspace.
#[tauri::command]
pub async fn skill_workspace(
    id: String,
    app_state: State<'_, AppState>,
) -> Result<SkillWorkspace, String> {
    run_db_task(&app_state, move |state| {
        SkillService::get_workspace(&state.db, &id).map_err(|e| e.to_string())
    })
    .await
}

/// Read a UTF-8 text file scoped inside the managed SSOT directory for `id`.
#[tauri::command]
pub async fn skill_read_file(
    id: String,
    path: String,
    app_state: State<'_, AppState>,
) -> Result<String, String> {
    run_db_task(&app_state, move |state| {
        SkillService::read_file(&state.db, &id, &path).map_err(|e| e.to_string())
    })
    .await
}

/// Create (`id: null`) or atomically save (`id: string`) a Skill workspace with
/// prevalidation, rollback on failure, and immediate Copy-mode target resync.
#[tauri::command]
pub async fn skill_save_workspace(
    request: SkillWorkspaceSaveRequest,
    app_state: State<'_, AppState>,
) -> Result<SkillWorkspace, String> {
    run_db_task(&app_state, move |state| {
        SkillService::save_workspace(&state.db, request).map_err(|e| e.to_string())
    })
    .await
}

/// Fetch upstream changes and return a diff preview before updating a repo Skill.
#[tauri::command]
pub async fn skill_update_preview(
    id: String,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<SkillUpdatePreview, String> {
    service
        .0
        .preview_update(&app_state.db, &id)
        .await
        .map_err(|e| e.to_string())
}

/// Confirm and apply a previously previewed upstream update if both local and
/// upstream revisions still match.
#[tauri::command]
pub async fn skill_confirm_update(
    id: String,
    revision: String,
    source_revision: String,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<(), String> {
    service
        .0
        .confirm_update(&app_state.db, &id, &revision, &source_revision)
        .await
        .map_err(|e| e.to_string())
}

/// Permanently delete a non-plugin Skill without creating a backup.
#[tauri::command]
pub async fn skill_delete_permanently(
    id: String,
    app_state: State<'_, AppState>,
) -> Result<(), String> {
    run_db_task(&app_state, move |state| {
        SkillService::delete_permanently(&state.db, &id).map_err(|e| e.to_string())
    })
    .await
}
