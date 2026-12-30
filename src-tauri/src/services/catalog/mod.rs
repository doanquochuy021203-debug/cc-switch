//! Catalog translation cache, metadata, custom Vietnamese notes, and AI document helper.

mod ai;
mod github;
mod translate;

#[cfg(test)]
mod tests;

pub use crate::database::CatalogAiSettings;

use crate::app_config::AppType;
use crate::database::{CatalogDbEntry, Database};
use crate::error::AppError;
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;

/// Maximum visible items processed in a single `catalog_translate` call.
pub const MAX_VISIBLE_ITEMS: usize = 100;
/// Maximum concurrent GitHub raw SKILL.md header fetches.
const GITHUB_MAX_CONCURRENCY: usize = 4;

/// A catalog metadata entry returned to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub key: String,
    pub original: String,
    pub translated: Option<String>,
    pub custom_vi_note: Option<String>,
}

/// Optional GitHub location for fetching a missing `skills.sh` description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogGithubRef {
    pub owner: String,
    pub repo: String,
    #[serde(default)]
    pub branch: Option<String>,
    pub path: String,
}

/// A visible catalog item sent from the UI for lazy description lookup/translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogItem {
    pub key: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub github: Option<CatalogGithubRef>,
}

/// Action requested for `catalog_ai`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogAiAction {
    Translate,
    Explain,
}

impl From<CatalogDbEntry> for CatalogEntry {
    fn from(row: CatalogDbEntry) -> Self {
        Self {
            key: row.item_key,
            original: row.original_description,
            translated: row.translated_vi,
            custom_vi_note: row.custom_vi_note,
        }
    }
}

/// Compute lowercase SHA-256 hex digest of trimmed source text.
/// Returns an empty string for empty/whitespace-only text.
pub fn source_hash(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut hasher = Sha256::new();
    hasher.update(trimmed.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn normalize_opt(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub struct CatalogService;

impl CatalogService {
    /// Cached-only lookup; never performs network calls.
    pub fn lookup(db: &Database, keys: &[String]) -> Result<Vec<CatalogEntry>, AppError> {
        let cleaned: Vec<String> = keys
            .iter()
            .map(|k| k.trim())
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect();
        let rows = db.get_catalog_entries(&cleaned)?;
        Ok(rows.into_iter().map(CatalogEntry::from).collect())
    }

    /// Translate descriptions for visible catalog items only, with cache reuse,
    /// bounded GitHub header fetching for missing `skills.sh` descriptions,
    /// bounded batching/concurrency, and per-entry fallback.
    pub async fn translate_visible(
        db: Arc<Database>,
        items: Vec<CatalogItem>,
    ) -> Result<Vec<CatalogEntry>, AppError> {
        Self::translate_visible_with_mode(db, items, true).await
    }

    /// Resolve visible catalog items with optional Google Translate to Vietnamese.
    /// When `translate_to_vi` is `false`, performs cache lookup and GitHub header
    /// resolution only, caching originals without calling Google or writing fake translations.
    pub async fn translate_visible_with_mode(
        db: Arc<Database>,
        items: Vec<CatalogItem>,
        translate_to_vi: bool,
    ) -> Result<Vec<CatalogEntry>, AppError> {
        Self::translate_visible_with_endpoints(
            db,
            items,
            github::GITHUB_RAW_BASE_URL,
            translate::GOOGLE_TRANSLATE_BASE_URL,
            translate_to_vi,
        )
        .await
    }

    pub(crate) async fn translate_visible_with_endpoints(
        db: Arc<Database>,
        items: Vec<CatalogItem>,
        github_base_url: &str,
        translate_base_url: &str,
        translate_to_vi: bool,
    ) -> Result<Vec<CatalogEntry>, AppError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }

        // Deduplicate by opaque key while keeping request order and bounding batch size.
        let mut seen_keys = HashSet::new();
        let mut unique_items = Vec::new();
        for mut item in items {
            item.key = item.key.trim().to_string();
            item.description = item.description.trim().to_string();
            if item.key.is_empty() || !seen_keys.insert(item.key.clone()) {
                continue;
            }
            unique_items.push(item);
            if unique_items.len() >= MAX_VISIBLE_ITEMS {
                break;
            }
        }
        if unique_items.is_empty() {
            return Ok(Vec::new());
        }

        let keys: Vec<String> = unique_items.iter().map(|i| i.key.clone()).collect();
        let existing_rows = {
            let db_clone = db.clone();
            let keys_clone = keys.clone();
            db_clone
                .run_blocking(move |d| d.get_catalog_entries(&keys_clone))
                .await?
        };
        let mut existing_by_key: HashMap<String, CatalogDbEntry> = existing_rows
            .into_iter()
            .map(|r| (r.item_key.clone(), r))
            .collect();

        // 1. Identify items that need GitHub raw SKILL.md header fetch.
        let mut github_targets: Vec<(String, CatalogGithubRef)> = Vec::new();
        for item in &unique_items {
            let cached_desc = existing_by_key
                .get(&item.key)
                .map(|r| r.original_description.as_str())
                .unwrap_or("");
            if item.description.is_empty() && cached_desc.trim().is_empty() {
                if let Some(gh) = &item.github {
                    github_targets.push((item.key.clone(), gh.clone()));
                }
            }
        }

        // Perform GitHub fetches without holding any DB lock.
        let fetched_descs: HashMap<String, String> = if github_targets.is_empty() {
            HashMap::new()
        } else {
            let base = github_base_url.to_string();
            stream::iter(github_targets)
                .map(|(key, gh)| {
                    let base = base.clone();
                    async move {
                        let desc = github::fetch_github_description_with_base(&base, &gh).await;
                        (key, desc)
                    }
                })
                .buffer_unordered(GITHUB_MAX_CONCURRENCY)
                .filter_map(|(key, desc)| async move { desc.map(|d| (key, d)) })
                .collect()
                .await
        };

        // 2. Resolve effective original description and hash for every item,
        //    and persist changed metadata (never overwriting custom_vi_note).
        let mut resolved_items: Vec<(String, String, String, bool)> =
            Vec::with_capacity(unique_items.len());
        let mut metadata_updates: Vec<(String, String, String)> = Vec::new();
        let mut needed_hashes_set = HashSet::new();

        for item in &unique_items {
            let existing = existing_by_key.get(&item.key);
            let is_pinned = existing
                .and_then(|r| r.custom_vi_note.as_deref())
                .is_some_and(|n| !n.trim().is_empty());

            let effective_desc = if !item.description.is_empty() {
                item.description.clone()
            } else if let Some(fetched) = fetched_descs.get(&item.key) {
                fetched.clone()
            } else {
                existing
                    .map(|r| r.original_description.clone())
                    .unwrap_or_default()
            };

            let hash = source_hash(&effective_desc);
            let changed = match existing {
                Some(row) => row.original_description != effective_desc || row.source_hash != hash,
                None => !effective_desc.is_empty(),
            };
            if changed {
                metadata_updates.push((item.key.clone(), effective_desc.clone(), hash.clone()));
            }
            if !hash.is_empty() {
                needed_hashes_set.insert(hash.clone());
            }
            resolved_items.push((item.key.clone(), effective_desc, hash, is_pinned));
        }

        let needed_hashes: Vec<String> = needed_hashes_set.into_iter().collect();
        let mut cached_translations = {
            let db_clone = db.clone();
            let updates = metadata_updates;
            let hashes = needed_hashes;
            db_clone
                .run_blocking(move |d| {
                    for (key, orig, hash) in updates {
                        d.upsert_catalog_metadata(&key, &orig, &hash)?;
                    }
                    d.get_catalog_translations_by_hashes(&hashes)
                })
                .await?
        };

        // 3. Collect unique uncached descriptions belonging to unpinned items.
        //    Skip Google translation entirely when `translate_to_vi` is false.
        let mut to_translate: Vec<(String, String)> = Vec::new();
        if translate_to_vi {
            let mut queued_hashes = HashSet::new();
            for (_key, original, hash, is_pinned) in &resolved_items {
                if *is_pinned || hash.is_empty() || cached_translations.contains_key(hash) {
                    continue;
                }
                if queued_hashes.insert(hash.clone()) {
                    to_translate.push((hash.clone(), original.clone()));
                }
            }
        }

        // 4. Translate uncached items without holding any DB lock.
        if !to_translate.is_empty() {
            let newly_translated =
                translate::translate_batch_with_base(translate_base_url, &to_translate).await;

            if !newly_translated.is_empty() {
                let pairs_to_store: Vec<(String, String, String)> = to_translate
                    .iter()
                    .filter_map(|(hash, orig)| {
                        newly_translated
                            .get(hash)
                            .map(|vi| (hash.clone(), orig.clone(), vi.clone()))
                    })
                    .collect();

                for (hash, _, vi) in &pairs_to_store {
                    cached_translations.insert(hash.clone(), vi.clone());
                }

                db.run_blocking(move |d| {
                    for (hash, orig, vi) in pairs_to_store {
                        d.upsert_catalog_translation(&hash, &orig, &vi)?;
                    }
                    Ok(())
                })
                .await?;
            }
        }

        // 5. Build ordered response.
        let mut entries = Vec::with_capacity(resolved_items.len());
        for (key, original, hash, _) in resolved_items {
            let translated = if hash.is_empty() {
                None
            } else {
                cached_translations.get(&hash).cloned()
            };
            let custom_vi_note = existing_by_key.remove(&key).and_then(|r| r.custom_vi_note);
            entries.push(CatalogEntry {
                key,
                original,
                translated,
                custom_vi_note,
            });
        }

        Ok(entries)
    }

    /// Set or clear a locked custom Vietnamese note on a catalog item key.
    pub fn set_note(
        db: &Database,
        key: &str,
        note: Option<&str>,
    ) -> Result<CatalogEntry, AppError> {
        let trimmed_key = key.trim();
        if trimmed_key.is_empty() {
            return Err(AppError::InvalidInput("Catalog key cannot be empty".into()));
        }
        let row = db.set_catalog_note(trimmed_key, note)?;
        Ok(CatalogEntry::from(row))
    }

    /// Read pinned AI settings (never returns provider credentials or configs).
    pub fn get_ai_settings(db: &Database) -> Result<CatalogAiSettings, AppError> {
        db.get_catalog_ai_settings()
    }

    /// Save pinned AI settings after normalizing and validating `app` and `mode` if provided.
    pub fn set_ai_settings(db: &Database, settings: CatalogAiSettings) -> Result<(), AppError> {
        let normalized_mode = normalize_opt(settings.mode).map(|m| m.to_ascii_lowercase());
        if let Some(mode) = normalized_mode.as_deref() {
            if mode != "cli" && mode != "api" {
                return Err(AppError::InvalidInput(format!(
                    "Invalid Catalog AI mode '{mode}'. Expected 'cli', 'api', or empty for auto."
                )));
            }
        }
        let normalized = CatalogAiSettings {
            app: normalize_opt(settings.app),
            provider_id: normalize_opt(settings.provider_id),
            model: normalize_opt(settings.model),
            mode: normalized_mode,
        };
        if let Some(app) = normalized.app.as_deref() {
            AppType::from_str(app)?;
        }
        db.set_catalog_ai_settings(&normalized)
    }

    /// Translate or explain a Markdown document using either CLI mode
    /// (Antigravity `agy`, Claude `claude`, Codex `codex`) or the pinned/active
    /// HTTP API provider. Never writes source documents or returns credentials.
    pub async fn run_ai(
        db: Arc<Database>,
        markdown: String,
        action: CatalogAiAction,
        app: String,
    ) -> Result<String, AppError> {
        let trimmed_md = markdown.trim().to_string();
        if trimmed_md.is_empty() {
            return Err(AppError::InvalidInput(
                "Markdown content cannot be empty".into(),
            ));
        }
        if trimmed_md.len() > ai::MAX_MARKDOWN_BYTES {
            return Err(AppError::InvalidInput(format!(
                "Markdown document is too large ({} bytes; maximum {} bytes)",
                trimmed_md.len(),
                ai::MAX_MARKDOWN_BYTES
            )));
        }

        let requested_app = AppType::from_str(app.trim())?;
        let settings = db
            .run_blocking(|d| d.get_catalog_ai_settings())
            .await?;
        let target_app = match settings.app.as_deref() {
            Some(raw) => AppType::from_str(raw)?,
            None => requested_app.clone(),
        };
        let pinned_model = settings.model.clone();

        match settings.mode.as_deref() {
            Some("cli") => {
                ai::execute_cli_request(&target_app, pinned_model.as_deref(), action, &trimmed_md)
                    .await
            }
            Some("api") => {
                let request = db
                    .run_blocking(move |d| ai::resolve_provider_request(d, &requested_app))
                    .await?;
                ai::execute_ai_request(&request, action, &trimmed_md).await
            }
            _ => {
                // Auto mode: prioritize CLI for Antigravity official/keyless login,
                // and fall back to CLI for Claude/Codex when direct API isn't available.
                let db_for_resolve = db.clone();
                let req_app_for_resolve = requested_app.clone();
                let api_res = db_for_resolve
                    .run_blocking(move |d| ai::resolve_provider_request(d, &req_app_for_resolve))
                    .await;
                match api_res {
                    Ok(request) => ai::execute_ai_request(&request, action, &trimmed_md).await,
                    Err(api_err)
                        if matches!(
                            target_app,
                            AppType::Agy
                                | AppType::Claude
                                | AppType::ClaudeDesktop
                                | AppType::Codex
                        ) =>
                    {
                        log::debug!(
                            "Catalog AI falling back to CLI for {}: {api_err}",
                            target_app.as_str()
                        );
                        ai::execute_cli_request(
                            &target_app,
                            pinned_model.as_deref(),
                            action,
                            &trimmed_md,
                        )
                        .await
                    }
                    Err(api_err) => Err(api_err),
                }
            }
        }
    }
}
