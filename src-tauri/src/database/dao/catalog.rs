//! Catalog translation cache, item metadata, custom notes, and AI pin settings DAO.

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use rusqlite::{params, params_from_iter, types::Value, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub(crate) const CATALOG_AI_SETTINGS_KEY: &str = "catalog_ai_settings";
const SQL_IN_CHUNK_SIZE: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDbEntry {
    pub item_key: String,
    pub original_description: String,
    pub source_hash: String,
    pub translated_vi: Option<String>,
    pub custom_vi_note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogAiSettings {
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
}

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Database {
    /// Load cached catalog metadata joined with reusable `source_hash` translations.
    pub fn get_catalog_entries(&self, keys: &[String]) -> Result<Vec<CatalogDbEntry>, AppError> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }

        let conn = lock_conn!(self.conn);
        let mut results = Vec::new();
        for chunk in keys.chunks(SQL_IN_CHUNK_SIZE) {
            let placeholders = std::iter::repeat("?")
                .take(chunk.len())
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT m.item_key, m.original_description, m.source_hash, t.translated_vi, m.custom_vi_note
                 FROM catalog_metadata m
                 LEFT JOIN catalog_translations t
                   ON t.source_hash = m.source_hash AND m.source_hash != ''
                 WHERE m.item_key IN ({placeholders})"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| AppError::Database(e.to_string()))?;
            let iter = stmt
                .query_map(
                    params_from_iter(chunk.iter().map(|k| Value::Text(k.clone()))),
                    |row| {
                        Ok(CatalogDbEntry {
                            item_key: row.get(0)?,
                            original_description: row.get(1)?,
                            source_hash: row.get(2)?,
                            translated_vi: row.get(3)?,
                            custom_vi_note: row.get(4)?,
                        })
                    },
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            for row in iter {
                results.push(row.map_err(|e| AppError::Database(e.to_string()))?);
            }
        }
        Ok(results)
    }

    /// Look up cached translations by SHA-256 `source_hash`.
    pub fn get_catalog_translations_by_hashes(
        &self,
        hashes: &[String],
    ) -> Result<HashMap<String, String>, AppError> {
        if hashes.is_empty() {
            return Ok(HashMap::new());
        }

        let conn = lock_conn!(self.conn);
        let mut map = HashMap::new();
        for chunk in hashes.chunks(SQL_IN_CHUNK_SIZE) {
            let placeholders = std::iter::repeat("?")
                .take(chunk.len())
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT source_hash, translated_vi
                 FROM catalog_translations
                 WHERE source_hash IN ({placeholders})"
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| AppError::Database(e.to_string()))?;
            let iter = stmt
                .query_map(
                    params_from_iter(chunk.iter().map(|h| Value::Text(h.clone()))),
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            for row in iter {
                let (hash, translated) = row.map_err(|e| AppError::Database(e.to_string()))?;
                map.insert(hash, translated);
            }
        }
        Ok(map)
    }

    /// Store or update a reusable translation keyed by `source_hash`.
    pub fn upsert_catalog_translation(
        &self,
        source_hash: &str,
        source_text: &str,
        translated_vi: &str,
    ) -> Result<(), AppError> {
        if source_hash.is_empty() {
            return Ok(());
        }
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO catalog_translations (source_hash, source_text, translated_vi, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(source_hash) DO UPDATE SET
                 source_text = excluded.source_text,
                 translated_vi = excluded.translated_vi,
                 updated_at = excluded.updated_at",
            params![source_hash, source_text, translated_vi, now_ts()],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Store or update an item's original description and `source_hash` without
    /// modifying any pinned `custom_vi_note`.
    pub fn upsert_catalog_metadata(
        &self,
        item_key: &str,
        original_description: &str,
        source_hash: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO catalog_metadata (item_key, original_description, source_hash, custom_vi_note, updated_at)
             VALUES (?1, ?2, ?3, NULL, ?4)
             ON CONFLICT(item_key) DO UPDATE SET
                 original_description = excluded.original_description,
                 source_hash = excluded.source_hash,
                 updated_at = excluded.updated_at",
            params![item_key, original_description, source_hash, now_ts()],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Set or clear a locked custom Vietnamese note while preserving cached
    /// original metadata and translations.
    pub fn set_catalog_note(
        &self,
        item_key: &str,
        note: Option<&str>,
    ) -> Result<CatalogDbEntry, AppError> {
        let cleaned = note.map(str::trim).filter(|s| !s.is_empty());
        let ts = now_ts();
        let conn = lock_conn!(self.conn);

        if let Some(value) = cleaned {
            conn.execute(
                "INSERT INTO catalog_metadata (item_key, original_description, source_hash, custom_vi_note, updated_at)
                 VALUES (?1, '', '', ?2, ?3)
                 ON CONFLICT(item_key) DO UPDATE SET
                     custom_vi_note = excluded.custom_vi_note,
                     updated_at = excluded.updated_at",
                params![item_key, value, ts],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        } else {
            conn.execute(
                "UPDATE catalog_metadata
                 SET custom_vi_note = NULL, updated_at = ?2
                 WHERE item_key = ?1",
                params![item_key, ts],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }

        let entry = conn
            .query_row(
                "SELECT m.item_key, m.original_description, m.source_hash, t.translated_vi, m.custom_vi_note
                 FROM catalog_metadata m
                 LEFT JOIN catalog_translations t
                   ON t.source_hash = m.source_hash AND m.source_hash != ''
                 WHERE m.item_key = ?1",
                params![item_key],
                |row| {
                    Ok(CatalogDbEntry {
                        item_key: row.get(0)?,
                        original_description: row.get(1)?,
                        source_hash: row.get(2)?,
                        translated_vi: row.get(3)?,
                        custom_vi_note: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(entry.unwrap_or_else(|| CatalogDbEntry {
            item_key: item_key.to_string(),
            original_description: String::new(),
            source_hash: String::new(),
            translated_vi: None,
            custom_vi_note: None,
        }))
    }

    /// Read pinned AI settings for catalog translation/explanation.
    pub fn get_catalog_ai_settings(&self) -> Result<CatalogAiSettings, AppError> {
        match self.get_setting(CATALOG_AI_SETTINGS_KEY)? {
            Some(raw) => serde_json::from_str::<CatalogAiSettings>(&raw).map_err(|e| {
                AppError::Database(format!("Failed to parse catalog AI settings: {e}"))
            }),
            None => Ok(CatalogAiSettings::default()),
        }
    }

    /// Persist pinned AI settings for catalog translation/explanation.
    pub fn set_catalog_ai_settings(&self, settings: &CatalogAiSettings) -> Result<(), AppError> {
        let json = serde_json::to_string(settings).map_err(|e| {
            AppError::Config(format!("Failed to serialize catalog AI settings: {e}"))
        })?;
        self.set_setting(CATALOG_AI_SETTINGS_KEY, &json)
    }
}
