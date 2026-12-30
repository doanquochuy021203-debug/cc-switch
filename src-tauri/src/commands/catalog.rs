//! Catalog translation cache, notes, and AI document IPC commands.

use super::run_db_task;
use crate::services::catalog::{
    CatalogAiAction, CatalogAiSettings, CatalogEntry, CatalogItem, CatalogService,
};
use crate::store::AppState;
use tauri::State;

/// Cached-only catalog metadata/translation lookup (never calls the network).
#[tauri::command]
pub async fn catalog_lookup(
    keys: Vec<String>,
    app_state: State<'_, AppState>,
) -> Result<Vec<CatalogEntry>, String> {
    run_db_task(&app_state, move |state| {
        CatalogService::lookup(&state.db, &keys).map_err(|e| e.to_string())
    })
    .await
}

/// Translate descriptions for visible catalog items only, with cache reuse and
/// bounded GitHub SKILL.md header fetching for missing `skills.sh` descriptions.
/// When `translateToVi` is `false`, resolves/caches originals only without calling Google.
#[tauri::command]
#[allow(non_snake_case)]
pub async fn catalog_translate(
    items: Vec<CatalogItem>,
    translateToVi: Option<bool>,
    app_state: State<'_, AppState>,
) -> Result<Vec<CatalogEntry>, String> {
    CatalogService::translate_visible_with_mode(
        app_state.db.clone(),
        items,
        translateToVi.unwrap_or(true),
    )
    .await
    .map_err(|e| e.to_string())
}

/// Set or remove a locked custom Vietnamese note on a catalog item key.
#[tauri::command]
pub async fn catalog_note(
    key: String,
    note: Option<String>,
    app_state: State<'_, AppState>,
) -> Result<CatalogEntry, String> {
    run_db_task(&app_state, move |state| {
        CatalogService::set_note(&state.db, &key, note.as_deref()).map_err(|e| e.to_string())
    })
    .await
}

/// Return pinned AI settings for catalog translation/explanation.
/// Never returns provider configurations or credentials.
#[tauri::command]
pub async fn catalog_ai_settings(
    app_state: State<'_, AppState>,
) -> Result<CatalogAiSettings, String> {
    run_db_task(&app_state, |state| {
        CatalogService::get_ai_settings(&state.db).map_err(|e| e.to_string())
    })
    .await
}

/// Persist pinned AI settings for catalog translation/explanation.
#[tauri::command]
pub async fn catalog_set_ai_settings(
    settings: CatalogAiSettings,
    app_state: State<'_, AppState>,
) -> Result<(), String> {
    run_db_task(&app_state, move |state| {
        CatalogService::set_ai_settings(&state.db, settings).map_err(|e| e.to_string())
    })
    .await
}

/// Translate or explain a Markdown document using the pinned provider+model or
/// the active provider for `app` (defaulting to a fast/light available model).
#[tauri::command]
pub async fn catalog_ai(
    markdown: String,
    action: CatalogAiAction,
    app: String,
    app_state: State<'_, AppState>,
) -> Result<String, String> {
    CatalogService::run_ai(app_state.db.clone(), markdown, action, app)
        .await
        .map_err(|e| e.to_string())
}
