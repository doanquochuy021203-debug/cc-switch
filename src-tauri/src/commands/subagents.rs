//! Tauri IPC commands for D11 sub-agent management and cross-app sync.

use crate::services::subagents::{
    AgentListResponse, AgentRow, SubagentSaveRequest, SubagentService,
};
use crate::store::AppState;
use tauri::State;

/// List managed sub-agents, host target capabilities, and non-fatal warnings.
/// When `refresh` is `true`, rescans loose `agents/*.md` and B01 plugin origins.
#[tauri::command]
pub async fn subagent_list(
    refresh: bool,
    app_state: State<'_, AppState>,
) -> Result<AgentListResponse, String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || {
        SubagentService::list(&db, refresh).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Sub-agent list task failed: {e}"))?
}

/// Read the full original SSOT markdown for a sub-agent.
#[tauri::command]
pub async fn subagent_read(id: String, app_state: State<'_, AppState>) -> Result<String, String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || SubagentService::read(&db, &id).map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("Sub-agent read task failed: {e}"))?
}

/// Create (`request.id == None`) or update (`request.id == Some`) a sub-agent,
/// syncing edits immediately to enabled owned destinations.
#[tauri::command]
pub async fn subagent_save(
    request: SubagentSaveRequest,
    app_state: State<'_, AppState>,
) -> Result<AgentRow, String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || {
        SubagentService::save(&db, request).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Sub-agent save task failed: {e}"))?
}

/// Safely delete a sub-agent (revision checked, backs up SSOT, removes only
/// CC Switch-owned deployments, hides rediscoverable plugin/native sources).
#[tauri::command]
pub async fn subagent_delete(
    id: String,
    revision: String,
    app_state: State<'_, AppState>,
) -> Result<(), String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || {
        SubagentService::delete(&db, &id, &revision).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Sub-agent delete task failed: {e}"))?
}

/// Enable or disable a sub-agent deployment on a target app (natively or as a skill).
#[tauri::command]
pub async fn subagent_sync(
    id: String,
    app: String,
    enabled: bool,
    as_skill: bool,
    app_state: State<'_, AppState>,
) -> Result<(), String> {
    let db = app_state.db.clone();
    tokio::task::spawn_blocking(move || {
        SubagentService::sync(&db, &id, &app, enabled, as_skill).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Sub-agent sync task failed: {e}"))?
}
