//! Shared local skill state DAO.
//!
//! Keyed by stable `skills.id`. Tracks editor modifications, plugin local
//! overrides, plugin origin/version metadata, baseline/upstream hashes, and
//! hidden status without altering the plugin cache or repo provenance columns.

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::skill::{SkillLocalState, SkillPluginOriginRow};
use rusqlite::{params, OptionalExtension};
use std::collections::{HashMap, HashSet};

pub const SKILL_AUTO_SYNC_SETTING_KEY: &str = "skill_auto_sync_enabled";

const SKILL_PLUGIN_ORIGIN_SELECT: &str =
    "SELECT skill_id, app, plugin_id, plugin_name, plugin_version,
        install_path, skill_rel_path, enabled, updated_at
 FROM skill_plugin_origins";

fn row_to_skill_plugin_origin(row: &rusqlite::Row<'_>) -> rusqlite::Result<SkillPluginOriginRow> {
    Ok(SkillPluginOriginRow {
        skill_id: row.get(0)?,
        app: row.get(1)?,
        plugin_id: row.get(2)?,
        plugin_name: row.get(3)?,
        plugin_version: row.get(4)?,
        install_path: row.get(5)?,
        skill_rel_path: row.get(6)?,
        enabled: row.get::<_, i64>(7)? != 0,
        updated_at: row.get(8)?,
    })
}

const SKILL_LOCAL_STATE_SELECT: &str =
    "SELECT skill_id, modified, local_override, plugin_source, plugin_version,
        baseline_hash, upstream_hash, hidden, updated_at
 FROM skill_local_state";

fn row_to_skill_local_state(row: &rusqlite::Row<'_>) -> rusqlite::Result<SkillLocalState> {
    Ok(SkillLocalState {
        skill_id: row.get(0)?,
        modified: row.get::<_, i64>(1)? != 0,
        local_override: row.get::<_, i64>(2)? != 0,
        plugin_source: row.get(3)?,
        plugin_version: row.get(4)?,
        baseline_hash: row.get(5)?,
        upstream_hash: row.get(6)?,
        hidden: row.get::<_, i64>(7)? != 0,
        updated_at: row.get(8)?,
    })
}

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Database {
    /// Load local state for a single skill ID.
    pub fn get_skill_local_state(
        &self,
        skill_id: &str,
    ) -> Result<Option<SkillLocalState>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            &format!("{SKILL_LOCAL_STATE_SELECT} WHERE skill_id = ?1"),
            params![skill_id],
            row_to_skill_local_state,
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// Load local state for all skills indexed by `skill_id`.
    pub fn get_all_skill_local_states(&self) -> Result<HashMap<String, SkillLocalState>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(SKILL_LOCAL_STATE_SELECT)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], row_to_skill_local_state)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut states = HashMap::new();
        for row in iter {
            let state = row.map_err(|e| AppError::Database(e.to_string()))?;
            states.insert(state.skill_id.clone(), state);
        }
        Ok(states)
    }

    /// Insert or replace a full local state record.
    pub fn upsert_skill_local_state(&self, state: &SkillLocalState) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT OR REPLACE INTO skill_local_state
             (skill_id, modified, local_override, plugin_source, plugin_version,
              baseline_hash, upstream_hash, hidden, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                state.skill_id,
                i64::from(state.modified),
                i64::from(state.local_override),
                state.plugin_source,
                state.plugin_version,
                state.baseline_hash,
                state.upstream_hash,
                i64::from(state.hidden),
                state.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Remove local state for a deleted skill.
    pub fn delete_skill_local_state(&self, skill_id: &str) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "DELETE FROM skill_local_state WHERE skill_id = ?1",
                params![skill_id],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// Mark a skill as user-modified, preserving existing `baseline_hash`,
    /// `plugin_source`, `plugin_version`, `upstream_hash`, and `hidden` flags.
    /// If the skill is plugin-owned, `local_override` is also set to `true`.
    pub fn mark_skill_modified(
        &self,
        skill_id: &str,
        fallback_baseline_hash: Option<&str>,
    ) -> Result<SkillLocalState, AppError> {
        let ts = now_ts();
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO skill_local_state
             (skill_id, modified, local_override, plugin_source, plugin_version,
              baseline_hash, upstream_hash, hidden, updated_at)
             VALUES (?1, 1, 0, NULL, NULL, ?2, NULL, 0, ?3)
             ON CONFLICT(skill_id) DO UPDATE SET
               modified = 1,
               local_override = CASE
                 WHEN local_override = 1 THEN 1
                 WHEN plugin_source IS NOT NULL AND TRIM(plugin_source) != '' THEN 1
                 ELSE 0
               END,
               baseline_hash = COALESCE(baseline_hash, excluded.baseline_hash),
               updated_at = excluded.updated_at",
            params![skill_id, fallback_baseline_hash, ts],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        conn.query_row(
            &format!("{SKILL_LOCAL_STATE_SELECT} WHERE skill_id = ?1"),
            params![skill_id],
            row_to_skill_local_state,
        )
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// Record or refresh plugin origin metadata for B01 extraction/sync.
    ///
    /// Preserves `modified`, `local_override`, and `hidden`. When the skill has
    /// a local override or edit, `baseline_hash` is preserved and only
    /// `upstream_hash` is updated so future refresh/diff flows can detect drift.
    pub fn record_skill_plugin_origin(
        &self,
        skill_id: &str,
        plugin_source: &str,
        plugin_version: Option<&str>,
        baseline_hash: Option<&str>,
    ) -> Result<SkillLocalState, AppError> {
        let trimmed = plugin_source.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "plugin_source must not be empty".to_string(),
            ));
        }
        let ts = now_ts();
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO skill_local_state
             (skill_id, modified, local_override, plugin_source, plugin_version,
              baseline_hash, upstream_hash, hidden, updated_at)
             VALUES (?1, 0, 0, ?2, ?3, ?4, ?4, 0, ?5)
             ON CONFLICT(skill_id) DO UPDATE SET
               plugin_source = excluded.plugin_source,
               plugin_version = COALESCE(excluded.plugin_version, plugin_version),
               upstream_hash = COALESCE(excluded.upstream_hash, upstream_hash),
               baseline_hash = CASE
                 WHEN modified = 1 OR local_override = 1 THEN baseline_hash
                 ELSE COALESCE(excluded.baseline_hash, baseline_hash)
               END,
               updated_at = excluded.updated_at",
            params![skill_id, trimmed, plugin_version, baseline_hash, ts],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        conn.query_row(
            &format!("{SKILL_LOCAL_STATE_SELECT} WHERE skill_id = ?1"),
            params![skill_id],
            row_to_skill_local_state,
        )
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// Record the latest observed upstream hash without altering `modified`,
    /// `local_override`, `plugin_source`, or `baseline_hash`.
    pub fn record_skill_upstream_hash(
        &self,
        skill_id: &str,
        upstream_hash: Option<&str>,
    ) -> Result<(), AppError> {
        let ts = now_ts();
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO skill_local_state
             (skill_id, modified, local_override, plugin_source, plugin_version,
              baseline_hash, upstream_hash, hidden, updated_at)
             VALUES (?1, 0, 0, NULL, NULL, NULL, ?2, 0, ?3)
             ON CONFLICT(skill_id) DO UPDATE SET
               upstream_hash = excluded.upstream_hash,
               updated_at = excluded.updated_at",
            params![skill_id, upstream_hash, ts],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Set or clear the hidden flag (used when hiding/unhiding plugin-owned skills).
    pub fn set_skill_hidden(&self, skill_id: &str, hidden: bool) -> Result<bool, AppError> {
        let ts = now_ts();
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "INSERT INTO skill_local_state
                 (skill_id, modified, local_override, plugin_source, plugin_version,
                  baseline_hash, upstream_hash, hidden, updated_at)
                 VALUES (?1, 0, 0, NULL, NULL, NULL, NULL, ?2, ?3)
                 ON CONFLICT(skill_id) DO UPDATE SET
                   hidden = excluded.hidden,
                   updated_at = excluded.updated_at",
                params![skill_id, i64::from(hidden), ts],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// Clear `modified` / `local_override` after a confirmed upstream update and
    /// advance both `baseline_hash` and `upstream_hash` to the installed hash.
    pub fn clear_skill_modified_after_update(
        &self,
        skill_id: &str,
        new_baseline_hash: Option<&str>,
    ) -> Result<(), AppError> {
        let ts = now_ts();
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO skill_local_state
             (skill_id, modified, local_override, plugin_source, plugin_version,
              baseline_hash, upstream_hash, hidden, updated_at)
             VALUES (?1, 0, 0, NULL, NULL, ?2, ?2, 0, ?3)
             ON CONFLICT(skill_id) DO UPDATE SET
               modified = 0,
               local_override = 0,
               baseline_hash = excluded.baseline_hash,
               upstream_hash = excluded.upstream_hash,
               updated_at = excluded.updated_at",
            params![skill_id, new_baseline_hash, ts],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Update only `plugin_version` in `skill_local_state` when a row exists.
    pub fn update_skill_plugin_version(
        &self,
        skill_id: &str,
        plugin_version: Option<&str>,
    ) -> Result<(), AppError> {
        let ts = now_ts();
        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE skill_local_state
             SET plugin_version = ?1, updated_at = ?2
             WHERE skill_id = ?3",
            params![plugin_version, ts, skill_id],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    // ========== Plugin origins (`skill_plugin_origins`) ==========

    /// Load all plugin origin rows.
    pub fn get_all_skill_plugin_origins(&self) -> Result<Vec<SkillPluginOriginRow>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(SKILL_PLUGIN_ORIGIN_SELECT)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], row_to_skill_plugin_origin)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(rows)
    }

    /// Load plugin origin rows for a single skill ID.
    pub fn get_skill_plugin_origins(
        &self,
        skill_id: &str,
    ) -> Result<Vec<SkillPluginOriginRow>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!("{SKILL_PLUGIN_ORIGIN_SELECT} WHERE skill_id = ?1"))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map(params![skill_id], row_to_skill_plugin_origin)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(rows)
    }

    /// Upsert a plugin origin row.
    pub fn upsert_skill_plugin_origin(&self, row: &SkillPluginOriginRow) -> Result<(), AppError> {
        let ts = if row.updated_at > 0 {
            row.updated_at
        } else {
            now_ts()
        };
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT OR REPLACE INTO skill_plugin_origins
             (skill_id, app, plugin_id, plugin_name, plugin_version,
              install_path, skill_rel_path, enabled, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                row.skill_id,
                row.app,
                row.plugin_id,
                row.plugin_name,
                row.plugin_version,
                row.install_path,
                row.skill_rel_path,
                i64::from(row.enabled),
                ts,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Remove all origin rows for a deleted skill.
    pub fn delete_skill_plugin_origins(&self, skill_id: &str) -> Result<usize, AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM skill_plugin_origins WHERE skill_id = ?1",
            params![skill_id],
        )
        .map_err(|e| AppError::Database(e.to_string()))
    }

    /// Replace authoritative origin rows for a single host app.
    /// Deletes existing rows for `app` and inserts `rows` inside one transaction.
    pub fn replace_skill_plugin_origins_for_app(
        &self,
        app: &str,
        rows: &[SkillPluginOriginRow],
    ) -> Result<(), AppError> {
        let ts = now_ts();
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        tx.execute(
            "DELETE FROM skill_plugin_origins WHERE app = ?1",
            params![app],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        for row in rows {
            tx.execute(
                "INSERT OR REPLACE INTO skill_plugin_origins
                 (skill_id, app, plugin_id, plugin_name, plugin_version,
                  install_path, skill_rel_path, enabled, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    row.skill_id,
                    row.app,
                    row.plugin_id,
                    row.plugin_name,
                    row.plugin_version,
                    row.install_path,
                    row.skill_rel_path,
                    i64::from(row.enabled),
                    if row.updated_at > 0 {
                        row.updated_at
                    } else {
                        ts
                    },
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// Return sorted unique canonical app ids that currently have an enabled
    /// origin plugin supplying `skill_id`.
    pub fn get_enabled_plugin_apps_for_skill(
        &self,
        skill_id: &str,
    ) -> Result<HashSet<String>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT app FROM skill_plugin_origins
                 WHERE skill_id = ?1 AND enabled = 1",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map(params![skill_id], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut apps = HashSet::new();
        for row in iter {
            apps.insert(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(apps)
    }

    /// Map `skill_id` -> set of canonical app ids with enabled origin plugins.
    pub fn get_all_enabled_plugin_apps(
        &self,
    ) -> Result<HashMap<String, HashSet<String>>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT skill_id, app FROM skill_plugin_origins WHERE enabled = 1")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut out: HashMap<String, HashSet<String>> = HashMap::new();
        for row in iter {
            let (skill_id, app) = row.map_err(|e| AppError::Database(e.to_string()))?;
            out.entry(skill_id).or_default().insert(app);
        }
        Ok(out)
    }

    // ========== Per-cell auto-sync exceptions (`skill_sync_exceptions`) ==========

    /// Load all per-cell auto-sync opt-out exceptions keyed by `skill_id`.
    pub fn get_all_skill_sync_exceptions(
        &self,
    ) -> Result<HashMap<String, HashSet<String>>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT skill_id, app FROM skill_sync_exceptions")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut out: HashMap<String, HashSet<String>> = HashMap::new();
        for row in iter {
            let (skill_id, app) = row.map_err(|e| AppError::Database(e.to_string()))?;
            out.entry(skill_id).or_default().insert(app);
        }
        Ok(out)
    }

    /// Load opted-out canonical app ids for a single `skill_id`.
    pub fn get_skill_sync_exceptions(&self, skill_id: &str) -> Result<HashSet<String>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare("SELECT app FROM skill_sync_exceptions WHERE skill_id = ?1")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map(params![skill_id], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut out = HashSet::new();
        for row in iter {
            out.insert(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    /// Persist or clear a per-cell auto-sync opt-out exception.
    pub fn set_skill_sync_exception(
        &self,
        skill_id: &str,
        app: &str,
        excluded: bool,
    ) -> Result<(), AppError> {
        let ts = now_ts();
        let conn = lock_conn!(self.conn);
        if excluded {
            conn.execute(
                "INSERT OR REPLACE INTO skill_sync_exceptions (skill_id, app, updated_at)
                 VALUES (?1, ?2, ?3)",
                params![skill_id, app, ts],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        } else {
            conn.execute(
                "DELETE FROM skill_sync_exceptions WHERE skill_id = ?1 AND app = ?2",
                params![skill_id, app],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        Ok(())
    }

    /// Remove all opt-out exceptions for a deleted skill.
    pub fn delete_skill_sync_exceptions(&self, skill_id: &str) -> Result<usize, AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM skill_sync_exceptions WHERE skill_id = ?1",
            params![skill_id],
        )
        .map_err(|e| AppError::Database(e.to_string()))
    }

    // ========== Auto-sync setting ==========

    /// Read persistent global auto-sync flag (default `false`).
    pub fn get_skill_auto_sync_enabled(&self) -> Result<bool, AppError> {
        self.get_bool_flag(SKILL_AUTO_SYNC_SETTING_KEY)
    }

    /// Persist global auto-sync flag.
    pub fn set_skill_auto_sync_enabled(&self, enabled: bool) -> Result<(), AppError> {
        self.set_setting(
            SKILL_AUTO_SYNC_SETTING_KEY,
            if enabled { "true" } else { "false" },
        )
    }
}
