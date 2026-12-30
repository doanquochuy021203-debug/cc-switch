//! Supported sub-agent host targets, true native capability flags, and
//! directory resolution using the repository's existing app config resolvers.

use crate::app_config::AppType;
use crate::config::get_app_config_dir;
use crate::services::plugin_inventory::{self, PluginInventorySnapshot};
use crate::services::skill::SkillService;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Host capability descriptor exposed to the Sub-agents UI (`AgentTarget`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTarget {
    pub app: String,
    pub label: String,
    pub native: bool,
    pub installed: bool,
}

/// Extra read-only directory scanned during `refresh` (e.g. legacy OpenCode
/// `agent/`, Gemini `config/agents/`, Cursor `~/.cursor/agents/`).
#[derive(Debug, Clone)]
pub struct DiscoveryDir {
    pub app: String,
    pub source_label: String,
    pub dir: PathBuf,
    /// When `true`, files discovered here are recorded as unowned native
    /// deployments on `app` (never deleted or overwritten during discovery).
    pub record_native_deployment: bool,
}

/// Fully resolved host target configuration.
#[derive(Debug, Clone)]
pub struct ResolvedTarget {
    pub app_type: AppType,
    pub app: String,
    pub label: String,
    /// `true` only for hosts with verified native `agents/*.md` sub-agent support.
    pub native: bool,
    pub app_root: PathBuf,
    /// Primary `agents/` directory for native deployment & discovery.
    pub agents_dir: Option<PathBuf>,
    /// Skills directory used when exporting a sub-agent with `asSkill: true`.
    pub skills_dir: Option<PathBuf>,
    /// Additional read-only discovery directories scanned on `refresh`.
    pub extra_discovery_dirs: Vec<DiscoveryDir>,
    pub installed: bool,
}

impl ResolvedTarget {
    pub fn to_dto(&self) -> AgentTarget {
        AgentTarget {
            app: self.app.clone(),
            label: self.label.clone(),
            native: self.native,
            installed: self.installed,
        }
    }
}

/// Runtime environment abstraction allowing tests to inject isolated temp roots
/// and plugin snapshots without touching real user directories or env vars.
pub struct SubagentEnv {
    pub ssot_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub targets: Vec<ResolvedTarget>,
    injected_plugins: Option<PluginInventorySnapshot>,
}

impl SubagentEnv {
    /// Build the live environment from CC Switch's real app directory resolvers.
    pub fn live() -> Self {
        let config_dir = get_app_config_dir();
        let ssot_dir = config_dir.join("agents");
        let backup_dir = config_dir.join("agent-backups");
        let targets = resolve_live_targets(&ssot_dir);
        Self {
            ssot_dir,
            backup_dir,
            targets,
            injected_plugins: None,
        }
    }

    #[cfg(test)]
    pub fn for_test(
        ssot_dir: PathBuf,
        backup_dir: PathBuf,
        targets: Vec<ResolvedTarget>,
        plugins: PluginInventorySnapshot,
    ) -> Self {
        Self {
            ssot_dir,
            backup_dir,
            targets,
            injected_plugins: Some(plugins),
        }
    }

    pub fn collect_plugins(&self) -> PluginInventorySnapshot {
        match &self.injected_plugins {
            Some(snapshot) => snapshot.clone(),
            None => plugin_inventory::collect_installed_plugins(),
        }
    }

    pub fn find_target(&self, app_id: &str) -> Option<&ResolvedTarget> {
        self.targets.iter().find(|t| t.app == app_id)
    }
}

fn app_root_dir(app: &AppType) -> Option<PathBuf> {
    match app {
        AppType::Claude => Some(crate::config::get_claude_config_dir()),
        AppType::ClaudeDesktop => None,
        AppType::Codex => Some(crate::codex_config::get_codex_config_dir()),
        AppType::Gemini => Some(crate::gemini_config::get_gemini_dir()),
        AppType::GrokBuild => Some(crate::grok_config::get_grok_config_dir()),
        AppType::OpenCode => Some(crate::opencode_config::get_opencode_dir()),
        AppType::OpenClaw => Some(crate::openclaw_config::get_openclaw_dir()),
        AppType::Hermes => Some(crate::hermes_config::get_hermes_dir()),
        AppType::Pi => crate::pi_config::get_pi_agent_dir().ok(),
        AppType::Mcode => Some(crate::mcode_config::data_dir()),
        AppType::Kimi => Some(crate::kimi_config::data_dir()),
        AppType::Dsh => Some(crate::dsh_config::data_dir()),
        AppType::Agy => Some(crate::agy_config::customizations_dir()),
        AppType::Omp => crate::omp_config::get_omp_agent_dir().ok(),
        AppType::Copilot => Some(crate::copilot_config::copilot_dir()),
        AppType::WorkBuddy => Some(crate::workbuddy_config::data_dir()),
        AppType::Codebuddy => Some(crate::codebuddy_config::data_dir()),
        AppType::ZCode => Some(crate::zcode_config::get_zcode_dir()),
        AppType::Qoder => Some(crate::qoder_config::data_dir(
            crate::qoder_config::current_edition(),
        )),
        AppType::StepCode => crate::stepcode_config::get_stepcode_agent_dir().ok(),
    }
}

/// Whether `app` supports native loose `agents/*.md` sub-agents.
/// Hosts without verified native `agents/*.md` loading report `false` and
/// offer explicit `asSkill` export instead.
pub fn is_native_subagent_host(app: &AppType) -> bool {
    matches!(
        app,
        AppType::Claude
            | AppType::OpenCode
            | AppType::Gemini
            | AppType::Agy
            | AppType::Copilot
            | AppType::GrokBuild
    )
}

fn paths_alias(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    matches!(
        (left.canonicalize(), right.canonicalize()),
        (Ok(l), Ok(r)) if l == r
    )
}

fn detect_installed(
    app_root: &Path,
    agents_dir: Option<&Path>,
    skills_dir: Option<&Path>,
    extra: &[DiscoveryDir],
) -> bool {
    app_root.is_dir()
        || agents_dir.is_some_and(Path::is_dir)
        || skills_dir.is_some_and(Path::is_dir)
        || extra.iter().any(|d| d.dir.is_dir())
}

/// Resolve all enabled host targets (excluding `ClaudeDesktop`).
pub fn resolve_live_targets(ssot_dir: &Path) -> Vec<ResolvedTarget> {
    let mut targets = Vec::new();
    let agy_agents = crate::agy_config::customizations_dir().join("agents");
    let cursor_agents = crate::grok_desktop::cursor_dot_dir().join("agents");

    for app in crate::scope::enabled_apps() {
        if matches!(app, AppType::ClaudeDesktop) {
            continue;
        }
        let Some(app_root) = app_root_dir(&app) else {
            continue;
        };
        let app_id = app.as_str().to_string();
        let native = is_native_subagent_host(&app);
        let skills_dir = SkillService::get_app_skills_dir(&app).ok();

        let primary_agents_dir = if native {
            let candidate = app_root.join("agents");
            if paths_alias(ssot_dir, &candidate) {
                None
            } else {
                Some(candidate)
            }
        } else {
            None
        };

        let mut extra_discovery_dirs = Vec::new();
        match app {
            AppType::OpenCode => {
                let legacy = app_root.join("agent");
                if !paths_alias(ssot_dir, &legacy) {
                    extra_discovery_dirs.push(DiscoveryDir {
                        app: app_id.clone(),
                        source_label: "opencode".to_string(),
                        dir: legacy,
                        record_native_deployment: true,
                    });
                }
            }
            AppType::Gemini => {
                let config_agents = app_root.join("config").join("agents");
                if !paths_alias(ssot_dir, &config_agents)
                    && !paths_alias(&config_agents, &agy_agents)
                {
                    extra_discovery_dirs.push(DiscoveryDir {
                        app: app_id.clone(),
                        source_label: "gemini".to_string(),
                        dir: config_agents,
                        record_native_deployment: true,
                    });
                }
            }
            AppType::GrokBuild => {
                if !paths_alias(ssot_dir, &cursor_agents) {
                    extra_discovery_dirs.push(DiscoveryDir {
                        app: app_id.clone(),
                        source_label: "cursor".to_string(),
                        dir: cursor_agents.clone(),
                        // Cursor directory is read-only discovery source under GrokBuild.
                        record_native_deployment: false,
                    });
                }
            }
            _ if !native => {
                // Scan loose agents/*.md on non-native hosts read-only so no user
                // sub-agent is missed, without claiming native write support.
                let loose = app_root.join("agents");
                if !paths_alias(ssot_dir, &loose) {
                    extra_discovery_dirs.push(DiscoveryDir {
                        app: app_id.clone(),
                        source_label: app_id.clone(),
                        dir: loose,
                        record_native_deployment: false,
                    });
                }
            }
            _ => {}
        }

        let installed = detect_installed(
            &app_root,
            primary_agents_dir.as_deref(),
            skills_dir.as_deref(),
            &extra_discovery_dirs,
        );

        targets.push(ResolvedTarget {
            label: app.display_name().to_string(),
            app: app_id,
            app_type: app,
            native,
            app_root,
            agents_dir: primary_agents_dir,
            skills_dir,
            extra_discovery_dirs,
            installed,
        });
    }

    targets
}
