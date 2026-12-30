//! Data access methods for D11 sub-agents, plugin origins, deployments, and
//! hidden source tombstones.

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use rusqlite::{params, OptionalExtension};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRecord {
    pub id: String,
    pub file_name: String,
    pub name: String,
    pub description: String,
    pub revision: String,
    pub local_override: bool,
    pub hidden: bool,
    pub plugin_source: Option<String>,
    pub plugin_version: Option<String>,
    pub baseline_hash: Option<String>,
    pub upstream_hash: Option<String>,
    pub source_kind: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentPluginOriginRow {
    pub subagent_id: String,
    pub app: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_version: Option<String>,
    pub install_path: Option<String>,
    pub agent_rel_path: String,
    pub enabled: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentDeploymentRow {
    pub subagent_id: String,
    pub app: String,
    pub as_skill: bool,
    pub target_path: String,
    pub target_hash: Option<String>,
    pub owned: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentHiddenSourceRow {
    pub source_key: String,
    pub subagent_id: Option<String>,
    pub content_hash: Option<String>,
    pub updated_at: i64,
}

const SUBAGENT_SELECT: &str = "SELECT id, file_name, name, description, revision, local_override,
        hidden, plugin_source, plugin_version, baseline_hash, upstream_hash, source_kind, updated_at
 FROM subagents";

const ORIGIN_SELECT: &str = "SELECT subagent_id, app, plugin_id, plugin_name, plugin_version,
        install_path, agent_rel_path, enabled, updated_at
 FROM subagent_plugin_origins";

const DEPLOYMENT_SELECT: &str =
    "SELECT subagent_id, app, as_skill, target_path, target_hash, owned, updated_at
 FROM subagent_deployments";

const HIDDEN_SELECT: &str = "SELECT source_key, subagent_id, content_hash, updated_at
 FROM subagent_hidden_sources";

fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

fn row_to_subagent(row: &rusqlite::Row<'_>) -> rusqlite::Result<SubagentRecord> {
    Ok(SubagentRecord {
        id: row.get(0)?,
        file_name: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        revision: row.get(4)?,
        local_override: row.get::<_, i64>(5)? != 0,
        hidden: row.get::<_, i64>(6)? != 0,
        plugin_source: row.get(7)?,
        plugin_version: row.get(8)?,
        baseline_hash: row.get(9)?,
        upstream_hash: row.get(10)?,
        source_kind: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn row_to_origin(row: &rusqlite::Row<'_>) -> rusqlite::Result<SubagentPluginOriginRow> {
    Ok(SubagentPluginOriginRow {
        subagent_id: row.get(0)?,
        app: row.get(1)?,
        plugin_id: row.get(2)?,
        plugin_name: row.get(3)?,
        plugin_version: row.get(4)?,
        install_path: row.get(5)?,
        agent_rel_path: row.get(6)?,
        enabled: row.get::<_, i64>(7)? != 0,
        updated_at: row.get(8)?,
    })
}

fn row_to_deployment(row: &rusqlite::Row<'_>) -> rusqlite::Result<SubagentDeploymentRow> {
    Ok(SubagentDeploymentRow {
        subagent_id: row.get(0)?,
        app: row.get(1)?,
        as_skill: row.get::<_, i64>(2)? != 0,
        target_path: row.get(3)?,
        target_hash: row.get(4)?,
        owned: row.get::<_, i64>(5)? != 0,
        updated_at: row.get(6)?,
    })
}

fn row_to_hidden(row: &rusqlite::Row<'_>) -> rusqlite::Result<SubagentHiddenSourceRow> {
    Ok(SubagentHiddenSourceRow {
        source_key: row.get(0)?,
        subagent_id: row.get(1)?,
        content_hash: row.get(2)?,
        updated_at: row.get(3)?,
    })
}

impl Database {
    pub fn get_subagent(&self, id: &str) -> Result<Option<SubagentRecord>, AppError> {
        let conn = lock_conn!(self.conn);
        conn.query_row(
            &format!("{SUBAGENT_SELECT} WHERE id = ?1"),
            params![id],
            row_to_subagent,
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub fn list_subagents(&self) -> Result<Vec<SubagentRecord>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!("{SUBAGENT_SELECT} ORDER BY LOWER(name), id"))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], row_to_subagent)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(rows)
    }

    pub fn upsert_subagent(&self, record: &SubagentRecord) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO subagents (
                id, file_name, name, description, revision, local_override,
                hidden, plugin_source, plugin_version, baseline_hash,
                upstream_hash, source_kind, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
            ON CONFLICT(id) DO UPDATE SET
                file_name = excluded.file_name,
                name = excluded.name,
                description = excluded.description,
                revision = excluded.revision,
                local_override = excluded.local_override,
                hidden = excluded.hidden,
                plugin_source = excluded.plugin_source,
                plugin_version = excluded.plugin_version,
                baseline_hash = excluded.baseline_hash,
                upstream_hash = excluded.upstream_hash,
                source_kind = excluded.source_kind,
                updated_at = excluded.updated_at",
            params![
                record.id,
                record.file_name,
                record.name,
                record.description,
                record.revision,
                i64::from(record.local_override),
                i64::from(record.hidden),
                record.plugin_source,
                record.plugin_version,
                record.baseline_hash,
                record.upstream_hash,
                record.source_kind,
                if record.updated_at > 0 {
                    record.updated_at
                } else {
                    now_ts()
                },
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_subagent(&self, id: &str) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        Self::in_savepoint(&conn, "delete_subagent", || {
            conn.execute(
                "DELETE FROM subagent_deployments WHERE subagent_id = ?1",
                params![id],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
            conn.execute(
                "DELETE FROM subagent_plugin_origins WHERE subagent_id = ?1",
                params![id],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
            let affected = conn
                .execute("DELETE FROM subagents WHERE id = ?1", params![id])
                .map_err(|e| AppError::Database(e.to_string()))?;
            Ok(affected > 0)
        })
    }

    pub fn set_subagent_hidden(&self, id: &str, hidden: bool) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "UPDATE subagents SET hidden = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, i64::from(hidden), now_ts()],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// Atomically commit all DB metadata updates for deleting a sub-agent inside
    /// a single SQLite savepoint so a failure at any step leaves deployments,
    /// tombstones, plugin origins, and the `subagents` row untouched.
    pub fn commit_subagent_delete(
        &self,
        id: &str,
        hide: bool,
        tombstones: &[(String, Option<String>)],
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let ts = now_ts();
        Self::in_savepoint(&conn, "commit_subagent_delete", || {
            conn.execute(
                "DELETE FROM subagent_deployments WHERE subagent_id = ?1",
                params![id],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
            if hide {
                for (source_key, content_hash) in tombstones {
                    conn.execute(
                        "INSERT INTO subagent_hidden_sources (source_key, subagent_id, content_hash, updated_at)
                         VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT(source_key) DO UPDATE SET
                            subagent_id = excluded.subagent_id,
                            content_hash = excluded.content_hash,
                            updated_at = excluded.updated_at",
                        params![source_key, id, content_hash, ts],
                    )
                    .map_err(|e| AppError::Database(e.to_string()))?;
                }
                conn.execute(
                    "UPDATE subagents SET hidden = 1, updated_at = ?2 WHERE id = ?1",
                    params![id, ts],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            } else {
                conn.execute(
                    "DELETE FROM subagent_hidden_sources WHERE subagent_id = ?1",
                    params![id],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
                conn.execute(
                    "DELETE FROM subagent_plugin_origins WHERE subagent_id = ?1",
                    params![id],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
                conn.execute("DELETE FROM subagents WHERE id = ?1", params![id])
                    .map_err(|e| AppError::Database(e.to_string()))?;
            }
            Ok(())
        })
    }

    pub fn list_all_subagent_plugin_origins(
        &self,
    ) -> Result<Vec<SubagentPluginOriginRow>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!(
                "{ORIGIN_SELECT} ORDER BY subagent_id, app, plugin_name, agent_rel_path"
            ))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], row_to_origin)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(rows)
    }

    pub fn get_subagent_plugin_origins(
        &self,
        subagent_id: &str,
    ) -> Result<Vec<SubagentPluginOriginRow>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!(
                "{ORIGIN_SELECT} WHERE subagent_id = ?1 ORDER BY app, plugin_name, agent_rel_path"
            ))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map(params![subagent_id], row_to_origin)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(rows)
    }

    /// Replace plugin origin rows only for apps present in `ok_apps`, leaving
    /// apps whose CLI failed untouched.
    pub fn replace_subagent_plugin_origins_for_apps(
        &self,
        ok_apps: &HashSet<String>,
        rows: &[SubagentPluginOriginRow],
    ) -> Result<(), AppError> {
        if ok_apps.is_empty() && rows.is_empty() {
            return Ok(());
        }
        let conn = lock_conn!(self.conn);
        let ts = now_ts();
        Self::in_savepoint(&conn, "replace_subagent_plugin_origins", || {
            for app in ok_apps {
                conn.execute(
                    "DELETE FROM subagent_plugin_origins WHERE app = ?1",
                    params![app],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            }
            for row in rows {
                if !ok_apps.contains(&row.app) {
                    continue;
                }
                conn.execute(
                    "INSERT OR REPLACE INTO subagent_plugin_origins (
                        subagent_id, app, plugin_id, plugin_name, plugin_version,
                        install_path, agent_rel_path, enabled, updated_at
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        row.subagent_id,
                        row.app,
                        row.plugin_id,
                        row.plugin_name,
                        row.plugin_version,
                        row.install_path,
                        row.agent_rel_path,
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
            Ok(())
        })
    }

    pub fn list_all_subagent_deployments(&self) -> Result<Vec<SubagentDeploymentRow>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!("{DEPLOYMENT_SELECT} ORDER BY subagent_id, app"))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], row_to_deployment)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(rows)
    }

    pub fn get_subagent_deployments(
        &self,
        subagent_id: &str,
    ) -> Result<Vec<SubagentDeploymentRow>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!(
                "{DEPLOYMENT_SELECT} WHERE subagent_id = ?1 ORDER BY app"
            ))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map(params![subagent_id], row_to_deployment)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(rows)
    }

    pub fn upsert_subagent_deployment(&self, dep: &SubagentDeploymentRow) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO subagent_deployments (
                subagent_id, app, as_skill, target_path, target_hash, owned, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(subagent_id, app) DO UPDATE SET
                as_skill = excluded.as_skill,
                target_path = excluded.target_path,
                target_hash = excluded.target_hash,
                owned = excluded.owned,
                updated_at = excluded.updated_at",
            params![
                dep.subagent_id,
                dep.app,
                i64::from(dep.as_skill),
                dep.target_path,
                dep.target_hash,
                i64::from(dep.owned),
                if dep.updated_at > 0 {
                    dep.updated_at
                } else {
                    now_ts()
                },
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_subagent_deployment(
        &self,
        subagent_id: &str,
        app: &str,
    ) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "DELETE FROM subagent_deployments WHERE subagent_id = ?1 AND app = ?2",
                params![subagent_id, app],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    pub fn list_subagent_hidden_sources(&self) -> Result<Vec<SubagentHiddenSourceRow>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(HIDDEN_SELECT)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], row_to_hidden)
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut rows = Vec::new();
        for row in iter {
            rows.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(rows)
    }

    pub fn upsert_subagent_hidden_source(
        &self,
        source_key: &str,
        subagent_id: Option<&str>,
        content_hash: Option<&str>,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO subagent_hidden_sources (source_key, subagent_id, content_hash, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(source_key) DO UPDATE SET
                subagent_id = excluded.subagent_id,
                content_hash = excluded.content_hash,
                updated_at = excluded.updated_at",
            params![source_key, subagent_id, content_hash, now_ts()],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_subagent_hidden_sources_for_subagent(
        &self,
        subagent_id: &str,
    ) -> Result<usize, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "DELETE FROM subagent_hidden_sources WHERE subagent_id = ?1",
                params![subagent_id],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected)
    }
}
