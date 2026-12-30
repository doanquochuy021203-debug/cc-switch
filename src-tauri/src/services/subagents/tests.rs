use super::frontmatter::{
    adapt_markdown_for_target, parse_agent_frontmatter, render_skill_markdown,
    validate_agent_filename, validate_skill_slug,
};
use super::targets::{DiscoveryDir, ResolvedTarget, SubagentEnv};
use super::{SubagentSaveRequest, SubagentService};
use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::services::plugin_inventory::{PluginInventorySnapshot, PluginOriginRecord};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn make_target(root: &Path, app_type: AppType, native: bool) -> ResolvedTarget {
    let app = app_type.as_str().to_string();
    let app_root = root.join(&app);
    fs::create_dir_all(&app_root).unwrap();
    let agents_dir = native.then(|| app_root.join("agents"));
    let skills_dir = Some(app_root.join("skills"));
    ResolvedTarget {
        label: app_type.display_name().to_string(),
        app,
        app_type,
        native,
        app_root,
        agents_dir,
        skills_dir,
        extra_discovery_dirs: Vec::new(),
        installed: true,
    }
}

fn make_env(
    tmp: &TempDir,
    targets: Vec<ResolvedTarget>,
    plugins: PluginInventorySnapshot,
) -> SubagentEnv {
    SubagentEnv::for_test(
        tmp.path().join("cc-switch").join("agents"),
        tmp.path().join("cc-switch").join("agent-backups"),
        targets,
        plugins,
    )
}

fn empty_plugins() -> PluginInventorySnapshot {
    PluginInventorySnapshot::default()
}

fn memory_db() -> Arc<Database> {
    Arc::new(Database::memory().expect("in-memory database"))
}

const SAMPLE_CLAUDE_AGENT: &str = r#"---
name: Code Reviewer
description: |
  Reviews pull requests thoroughly.
  Focuses on correctness and safety.
model: sonnet
tools: Read, Grep, Bash
disallowedTools: Write
permissionMode: plan
---
You are a senior code reviewer.
Check edge cases carefully.
"#;

#[test]
fn parses_multiline_yaml_frontmatter_and_handles_body_hr() {
    let md = "\u{feff}---\r\nname: Architect\r\ndescription: >\r\n  Designs systems\r\n  cleanly.\r\n---\r\nIntro\r\n---\r\nDetails\r\n";
    let parsed = parse_agent_frontmatter(md);
    assert!(parsed.has_frontmatter);
    assert_eq!(parsed.name.as_deref(), Some("Architect"));
    assert_eq!(parsed.description, "Designs systems cleanly.");
    assert!(parsed.body.contains("Intro"));
    assert!(parsed.body.contains("---"));
    assert!(parsed.body.contains("Details"));
}

#[test]
fn adapts_native_yaml_for_cross_agent_targets_without_mutating_source() {
    let claude = adapt_markdown_for_target(SAMPLE_CLAUDE_AGENT, &AppType::Claude);
    assert_eq!(claude, SAMPLE_CLAUDE_AGENT);
    assert!(claude.contains("model: sonnet"));
    assert!(claude.contains("tools: Read, Grep, Bash"));

    for app in [
        AppType::OpenCode,
        AppType::Gemini,
        AppType::Agy,
        AppType::Copilot,
        AppType::GrokBuild,
    ] {
        let adapted = adapt_markdown_for_target(SAMPLE_CLAUDE_AGENT, &app);
        let parsed = parse_agent_frontmatter(&adapted);
        assert_eq!(parsed.name.as_deref(), Some("Code Reviewer"));
        assert!(parsed.description.contains("Reviews pull requests"));
        assert!(
            !adapted.contains("model:"),
            "model leaked for {}",
            app.as_str()
        );
        assert!(
            !adapted.contains("tools:"),
            "tools leaked for {}",
            app.as_str()
        );
        assert!(
            !adapted.contains("disallowedTools:"),
            "disallowedTools leaked for {}",
            app.as_str()
        );
        assert!(
            !adapted.contains("permissionMode:"),
            "permissionMode leaked for {}",
            app.as_str()
        );
        assert!(adapted.contains("Check edge cases carefully."));
    }

    let skill_md = render_skill_markdown(SAMPLE_CLAUDE_AGENT, "Code Reviewer", "Reviews PRs.");
    assert!(skill_md.starts_with("---\n"));
    assert!(!skill_md.contains("model:"));
    assert!(!skill_md.contains("tools:"));
    assert!(skill_md.contains("Check edge cases carefully."));
}

#[test]
fn validates_filenames_and_rejects_traversal_and_reserved_names() {
    assert!(validate_agent_filename("reviewer.md").is_ok());
    assert!(validate_agent_filename("reviewer.agent.md").is_ok());

    for bad in [
        "",
        ".hidden.md",
        "../escape.md",
        "sub/agent.md",
        "sub\\agent.md",
        "agent.txt",
        "CON.md",
        "nul.agent.md",
        "a:b.md",
        "bad..name.md",
    ] {
        assert!(
            validate_agent_filename(bad).is_err(),
            "expected invalid: {bad}"
        );
    }

    assert!(validate_skill_slug("code-reviewer").is_ok());
    assert!(validate_skill_slug("../evil").is_err());
    assert!(validate_skill_slug("PRN").is_err());
}

#[test]
fn discovers_standalone_and_plugin_agents_merges_exact_and_preserves_conflicts() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();

    let claude = make_target(tmp.path(), AppType::Claude, true);
    let mut opencode = make_target(tmp.path(), AppType::OpenCode, true);
    let opencode_legacy = opencode.app_root.join("agent");
    opencode.extra_discovery_dirs.push(DiscoveryDir {
        app: "opencode".to_string(),
        source_label: "opencode".to_string(),
        dir: opencode_legacy.clone(),
        record_native_deployment: true,
    });
    let mut gemini = make_target(tmp.path(), AppType::Gemini, true);
    let gemini_config_agents = gemini.app_root.join("config").join("agents");
    gemini.extra_discovery_dirs.push(DiscoveryDir {
        app: "gemini".to_string(),
        source_label: "gemini".to_string(),
        dir: gemini_config_agents.clone(),
        record_native_deployment: true,
    });
    let copilot = make_target(tmp.path(), AppType::Copilot, true);
    let mut grok = make_target(tmp.path(), AppType::GrokBuild, true);
    let cursor_agents = tmp.path().join("cursor").join("agents");
    grok.extra_discovery_dirs.push(DiscoveryDir {
        app: "grokbuild".to_string(),
        source_label: "cursor".to_string(),
        dir: cursor_agents.clone(),
        record_native_deployment: false,
    });

    // Exact duplicate across Claude standalone, Copilot standalone, and Claude plugin.
    write_file(
        &claude.agents_dir.as_ref().unwrap().join("reviewer.md"),
        SAMPLE_CLAUDE_AGENT,
    );
    write_file(
        &copilot
            .agents_dir
            .as_ref()
            .unwrap()
            .join("reviewer.agent.md"),
        &SAMPLE_CLAUDE_AGENT.replace('\n', "\r\n"),
    );

    // Legacy OpenCode agent & Gemini config/agents & Cursor read-only agent.
    let oc_md = "---\nname: OC Helper\ndescription: OpenCode helper\n---\nOpenCode body\n";
    write_file(&opencode_legacy.join("oc-helper.md"), oc_md);
    let gem_md = "---\nname: Gem Helper\ndescription: Gemini helper\n---\nGemini body\n";
    write_file(&gemini_config_agents.join("gem-helper.md"), gem_md);
    let cursor_md = "---\nname: Cursor Agent\ndescription: From Cursor\n---\nCursor body\n";
    write_file(&cursor_agents.join("cursor-agent.md"), cursor_md);

    // Plugin root with exact duplicate AND conflicting same-filename agent.
    let plugin_root = tmp.path().join("plugin-alpha");
    write_file(
        &plugin_root.join("agents").join("reviewer.md"),
        SAMPLE_CLAUDE_AGENT,
    );
    let plugin_conflict_root = tmp.path().join("plugin-beta");
    let conflict_md =
        "---\nname: Reviewer\ndescription: Different plugin reviewer\n---\nDifferent body\n";
    write_file(
        &plugin_conflict_root.join("agents").join("reviewer.md"),
        conflict_md,
    );

    let mut ok_apps = HashSet::new();
    ok_apps.insert("claude".to_string());
    ok_apps.insert("codex".to_string());
    let plugins = PluginInventorySnapshot {
        plugins: vec![
            PluginOriginRecord {
                id: "alpha@market".to_string(),
                name: "alpha".to_string(),
                version: Some("1.0.0".to_string()),
                app: "claude".to_string(),
                enabled: true,
                install_path: Some(plugin_root.to_string_lossy().into_owned()),
            },
            PluginOriginRecord {
                id: "beta@market".to_string(),
                name: "beta".to_string(),
                version: Some("2.0.0".to_string()),
                app: "codex".to_string(),
                enabled: true,
                install_path: Some(plugin_conflict_root.to_string_lossy().into_owned()),
            },
        ],
        ok_apps,
        warnings: vec!["nonfatal test warning".to_string()],
    };

    let env = make_env(&tmp, vec![claude, opencode, gemini, copilot, grok], plugins);
    let res = SubagentService::list_with_env(&db, &env, true).unwrap();

    assert!(res
        .warnings
        .iter()
        .any(|w| w.contains("nonfatal test warning")));
    // Expected 5 distinct agents: merged reviewer, oc-helper, gem-helper, cursor-agent, conflicting beta reviewer.
    assert_eq!(res.agents.len(), 5);

    let merged = res
        .agents
        .iter()
        .find(|a| a.name == "Code Reviewer")
        .unwrap();
    assert_eq!(merged.plugin_names, vec!["alpha"]);
    assert_eq!(merged.plugin_apps, vec!["claude"]);
    assert!(merged
        .deployments
        .iter()
        .any(|d| d.app == "claude" && !d.as_skill));
    assert!(merged
        .deployments
        .iter()
        .any(|d| d.app == "copilot" && !d.as_skill));

    let beta = res.agents.iter().find(|a| a.name == "Reviewer").unwrap();
    assert_eq!(beta.plugin_names, vec!["beta"]);
    assert_eq!(beta.plugin_apps, vec!["codex"]);
    assert_eq!(
        SubagentService::read_with_env(&db, &env, &beta.id).unwrap(),
        conflict_md
    );

    // Cursor read-only discovery did NOT create a fake grokbuild deployment.
    let cursor = res
        .agents
        .iter()
        .find(|a| a.name == "Cursor Agent")
        .unwrap();
    assert!(cursor.deployments.is_empty());

    // Cannot create duplicate native deployment on an enabled plugin host.
    let dup_err = SubagentService::sync_with_env(&db, &env, &merged.id, "claude", true, false);
    assert!(dup_err.is_err());

    // Verify camelCase IPC serialization keys match D12 contract.
    let json = serde_json::to_value(&res).unwrap();
    assert!(json.get("agents").is_some());
    assert!(json.get("targets").is_some());
    assert!(json.get("warnings").is_some());
    let first_agent = &json["agents"][0];
    for key in [
        "id",
        "name",
        "description",
        "revision",
        "pluginNames",
        "pluginApps",
        "localOverride",
        "deployments",
    ] {
        assert!(
            first_agent.get(key).is_some(),
            "missing camelCase key: {key}"
        );
    }
}

#[test]
fn crud_revision_conflicts_resync_and_external_edit_protection() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);
    let opencode = make_target(tmp.path(), AppType::OpenCode, true);
    let codex = make_target(tmp.path(), AppType::Codex, false);
    let env = make_env(
        &tmp,
        vec![claude.clone(), opencode.clone(), codex.clone()],
        empty_plugins(),
    );

    // Reject markdown missing YAML frontmatter name.
    let bad = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: None,
            revision: None,
            markdown: "no frontmatter here".to_string(),
        },
    );
    assert!(matches!(bad, Err(AppError::InvalidInput(_))));

    // Create.
    let created = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: None,
            revision: None,
            markdown: SAMPLE_CLAUDE_AGENT.to_string(),
        },
    )
    .unwrap();
    assert_eq!(created.name, "Code Reviewer");
    assert_eq!(
        SubagentService::read_with_env(&db, &env, &created.id).unwrap(),
        SAMPLE_CLAUDE_AGENT
    );

    // Sync natively to Claude & OpenCode; verify YAML adaptation for OpenCode.
    SubagentService::sync_with_env(&db, &env, &created.id, "claude", true, false).unwrap();
    SubagentService::sync_with_env(&db, &env, &created.id, "opencode", true, false).unwrap();
    let oc_file = opencode
        .agents_dir
        .as_ref()
        .unwrap()
        .join("code-reviewer.md");
    let oc_text = fs::read_to_string(&oc_file).unwrap();
    assert!(!oc_text.contains("model:"));
    assert!(!oc_text.contains("tools:"));

    // Unsupported host rejects native sync, allows explicit asSkill export.
    assert!(matches!(
        SubagentService::sync_with_env(&db, &env, &created.id, "codex", true, false),
        Err(AppError::InvalidInput(_))
    ));
    SubagentService::sync_with_env(&db, &env, &created.id, "codex", true, true).unwrap();
    let codex_skill = codex
        .skills_dir
        .as_ref()
        .unwrap()
        .join("code-reviewer")
        .join("SKILL.md");
    assert!(codex_skill.is_file());

    // Stale revision fails with Conflict.
    let stale = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: Some(created.id.clone()),
            revision: Some("stale-rev".to_string()),
            markdown: SAMPLE_CLAUDE_AGENT.to_string(),
        },
    );
    assert!(matches!(stale, Err(AppError::Conflict(_))));

    // Externally edit OpenCode file -> save must NOT overwrite it, while Claude & Codex resync.
    fs::write(&oc_file, "USER CUSTOM CONTENT").unwrap();
    let updated_md =
        SAMPLE_CLAUDE_AGENT.replace("Check edge cases carefully.", "Updated instructions.");
    let updated = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: Some(created.id.clone()),
            revision: Some(created.revision.clone()),
            markdown: updated_md.clone(),
        },
    )
    .unwrap();
    assert_ne!(updated.revision, created.revision);
    assert!(
        !updated.sync_warnings.is_empty()
            && updated.sync_warnings.iter().any(|w| w.contains("opencode")),
        "expected syncWarnings for opencode, got {:?}",
        updated.sync_warnings
    );
    let updated_json = serde_json::to_value(&updated).unwrap();
    assert!(updated_json.get("syncWarnings").is_some());
    assert!(serde_json::to_value(&created)
        .unwrap()
        .get("syncWarnings")
        .is_none());
    assert_eq!(
        fs::read_to_string(claude.agents_dir.as_ref().unwrap().join("code-reviewer.md")).unwrap(),
        updated_md
    );
    assert!(fs::read_to_string(&codex_skill)
        .unwrap()
        .contains("Updated instructions."));
    assert_eq!(fs::read_to_string(&oc_file).unwrap(), "USER CUSTOM CONTENT");
}

#[test]
fn as_skill_refuses_unrelated_skill_and_preserves_extra_files_on_unsync() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let codex = make_target(tmp.path(), AppType::Codex, false);
    let env = make_env(&tmp, vec![codex.clone()], empty_plugins());

    let unrelated = codex
        .skills_dir
        .as_ref()
        .unwrap()
        .join("helper")
        .join("SKILL.md");
    write_file(
        &unrelated,
        "---\nname: helper\ndescription: Unrelated\n---\nKeep me\n",
    );

    let created = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: None,
            revision: None,
            markdown: "---\nname: helper\ndescription: Mine\n---\nMy body\n".to_string(),
        },
    )
    .unwrap();

    // Must refuse to overwrite unrelated existing skill.
    let err = SubagentService::sync_with_env(&db, &env, &created.id, "codex", true, true);
    assert!(matches!(err, Err(AppError::Conflict(_))));
    assert!(fs::read_to_string(&unrelated).unwrap().contains("Keep me"));

    // Clean export to another agent name, add extra file, unsync preserves extra file.
    let owned = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: None,
            revision: None,
            markdown: "---\nname: owned-helper\ndescription: Owned\n---\nOwned body\n".to_string(),
        },
    )
    .unwrap();
    SubagentService::sync_with_env(&db, &env, &owned.id, "codex", true, true).unwrap();
    let owned_dir = codex.skills_dir.as_ref().unwrap().join("owned-helper");
    let extra_file = owned_dir.join("notes.txt");
    write_file(&extra_file, "user note");

    SubagentService::sync_with_env(&db, &env, &owned.id, "codex", false, true).unwrap();
    assert!(!owned_dir.join("SKILL.md").exists());
    assert!(extra_file.is_file());
}

#[test]
fn plugin_override_preserved_on_update_and_safe_delete_prevents_resurrection() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);
    let opencode = make_target(tmp.path(), AppType::OpenCode, true);

    let plugin_root = tmp.path().join("plugin-docs");
    let plugin_agent_path = plugin_root.join("agents").join("writer.md");
    let v1_md = "---\nname: Writer\ndescription: v1 writer\n---\nWrite v1\n";
    write_file(&plugin_agent_path, v1_md);

    let standalone_path = claude.agents_dir.as_ref().unwrap().join("local-only.md");
    let standalone_md =
        "---\nname: Local Only\ndescription: Pre-existing native\n---\nKeep native\n";
    write_file(&standalone_path, standalone_md);

    let mut ok_apps = HashSet::new();
    ok_apps.insert("claude".to_string());
    let plugins_v1 = PluginInventorySnapshot {
        plugins: vec![PluginOriginRecord {
            id: "docs@market".to_string(),
            name: "docs".to_string(),
            version: Some("1.0.0".to_string()),
            app: "claude".to_string(),
            enabled: true,
            install_path: Some(plugin_root.to_string_lossy().into_owned()),
        }],
        ok_apps: ok_apps.clone(),
        warnings: Vec::new(),
    };

    let env1 = make_env(&tmp, vec![claude.clone(), opencode.clone()], plugins_v1);
    let list1 = SubagentService::list_with_env(&db, &env1, true).unwrap();
    let writer = list1.agents.iter().find(|a| a.name == "Writer").unwrap();
    let local = list1
        .agents
        .iter()
        .find(|a| a.name == "Local Only")
        .unwrap();

    // Edit plugin agent -> becomes local override.
    let override_md = "---\nname: Writer\ndescription: custom override\n---\nMy custom writer\n";
    let overridden = SubagentService::save_with_env(
        &db,
        &env1,
        SubagentSaveRequest {
            id: Some(writer.id.clone()),
            revision: Some(writer.revision.clone()),
            markdown: override_md.to_string(),
        },
    )
    .unwrap();
    assert!(overridden.local_override);
    assert_eq!(fs::read_to_string(&plugin_agent_path).unwrap(), v1_md);

    // Plugin updates to v2 -> local override preserved + warning reported.
    let v2_md = "---\nname: Writer\ndescription: v2 writer\n---\nWrite v2\n";
    write_file(&plugin_agent_path, v2_md);
    let plugins_v2 = PluginInventorySnapshot {
        plugins: vec![PluginOriginRecord {
            id: "docs@market".to_string(),
            name: "docs".to_string(),
            version: Some("2.0.0".to_string()),
            app: "claude".to_string(),
            enabled: true,
            install_path: Some(plugin_root.to_string_lossy().into_owned()),
        }],
        ok_apps,
        warnings: Vec::new(),
    };
    let env2 = make_env(&tmp, vec![claude.clone(), opencode.clone()], plugins_v2);
    let list2 = SubagentService::list_with_env(&db, &env2, true).unwrap();
    assert!(list2
        .warnings
        .iter()
        .any(|w| w.contains("local override preserved")));
    assert_eq!(
        SubagentService::read_with_env(&db, &env2, &writer.id).unwrap(),
        override_md
    );

    // Deploy writer to OpenCode, then delete both writer & local-only.
    SubagentService::sync_with_env(&db, &env2, &writer.id, "opencode", true, false).unwrap();
    let oc_writer = opencode.agents_dir.as_ref().unwrap().join("writer.md");
    assert!(oc_writer.is_file());

    // Wrong revision refused.
    assert!(matches!(
        SubagentService::delete_with_env(&db, &env2, &writer.id, "bad-rev"),
        Err(AppError::Conflict(_))
    ));

    SubagentService::delete_with_env(&db, &env2, &writer.id, &overridden.revision).unwrap();
    SubagentService::delete_with_env(&db, &env2, &local.id, &local.revision).unwrap();

    // Owned deployment removed, pre-existing native source & plugin cache untouched, backup created.
    assert!(!oc_writer.exists());
    assert!(plugin_agent_path.is_file());
    assert!(standalone_path.is_file());
    assert!(env2.backup_dir.is_dir());
    assert!(fs::read_dir(&env2.backup_dir).unwrap().next().is_some());

    // Refresh must NOT resurrect either deleted agent.
    let list3 = SubagentService::list_with_env(&db, &env2, true).unwrap();
    assert!(list3.agents.is_empty());
}

#[cfg(unix)]
#[test]
fn rejects_symlink_escape_during_discovery() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);
    let outside = tmp.path().join("outside-secret.md");
    write_file(
        &outside,
        "---\nname: Secret\ndescription: outside\n---\nSecret\n",
    );
    fs::create_dir_all(claude.agents_dir.as_ref().unwrap()).unwrap();
    symlink(
        &outside,
        claude.agents_dir.as_ref().unwrap().join("secret.md"),
    )
    .unwrap();

    let env = make_env(&tmp, vec![claude], empty_plugins());
    let list = SubagentService::list_with_env(&db, &env, true).unwrap();
    assert!(list.agents.is_empty());
}

#[test]
fn deleting_one_sibling_plugin_agent_keeps_other_and_new_visible() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);
    let plugin_root = tmp.path().join("plugin-multi");
    write_file(
        &plugin_root.join("agents").join("alpha.md"),
        "---\nname: Alpha\ndescription: First sibling\n---\nAlpha body\n",
    );
    write_file(
        &plugin_root.join("agents").join("beta.md"),
        "---\nname: Beta\ndescription: Second sibling\n---\nBeta body\n",
    );

    let mut ok_apps = HashSet::new();
    ok_apps.insert("claude".to_string());
    let plugins = PluginInventorySnapshot {
        plugins: vec![PluginOriginRecord {
            id: "multi@market".to_string(),
            name: "multi".to_string(),
            version: Some("1.0.0".to_string()),
            app: "claude".to_string(),
            enabled: true,
            install_path: Some(plugin_root.to_string_lossy().into_owned()),
        }],
        ok_apps,
        warnings: Vec::new(),
    };
    let env = make_env(&tmp, vec![claude], plugins);
    let list1 = SubagentService::list_with_env(&db, &env, true).unwrap();
    assert_eq!(list1.agents.len(), 2);

    let alpha = list1.agents.iter().find(|a| a.name == "Alpha").unwrap();
    SubagentService::delete_with_env(&db, &env, &alpha.id, &alpha.revision).unwrap();

    // Add a third sibling in the same plugin after deleting Alpha.
    write_file(
        &plugin_root.join("agents").join("gamma.md"),
        "---\nname: Gamma\ndescription: New sibling\n---\nGamma body\n",
    );

    let list2 = SubagentService::list_with_env(&db, &env, true).unwrap();
    assert!(list2.agents.iter().all(|a| a.name != "Alpha"));
    assert!(list2.agents.iter().any(|a| a.name == "Beta"));
    assert!(list2.agents.iter().any(|a| a.name == "Gamma"));
}

#[test]
fn delete_backup_failure_preserves_deployments_ssot_and_db() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);
    let codex = make_target(tmp.path(), AppType::Codex, false);

    // Force backup_dir creation to fail deterministically by making it a regular file.
    let blocking_backup = tmp.path().join("cc-switch").join("backup-blocker");
    write_file(&blocking_backup, "not a directory");

    let env = SubagentEnv::for_test(
        tmp.path().join("cc-switch").join("agents"),
        blocking_backup,
        vec![claude.clone(), codex.clone()],
        empty_plugins(),
    );

    let created = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: None,
            revision: None,
            markdown: "---\nname: Guarded\ndescription: Must survive\n---\nKeep safe\n".to_string(),
        },
    )
    .unwrap();
    SubagentService::sync_with_env(&db, &env, &created.id, "claude", true, false).unwrap();
    SubagentService::sync_with_env(&db, &env, &created.id, "codex", true, true).unwrap();

    let claude_file = claude.agents_dir.as_ref().unwrap().join("guarded.md");
    let codex_skill = codex
        .skills_dir
        .as_ref()
        .unwrap()
        .join("guarded")
        .join("SKILL.md");
    assert!(claude_file.is_file());
    assert!(codex_skill.is_file());

    let err = SubagentService::delete_with_env(&db, &env, &created.id, &created.revision);
    assert!(err.is_err());

    // Nothing destroyed: deployments, SSOT, and DB rows all remain intact.
    assert!(claude_file.is_file());
    assert!(codex_skill.is_file());
    assert!(SubagentService::read_with_env(&db, &env, &created.id)
        .unwrap()
        .contains("Keep safe"));
    assert_eq!(db.get_subagent_deployments(&created.id).unwrap().len(), 2);
}

#[test]
fn failed_and_unsupported_mode_switches_preserve_previous_deployment() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);
    let codex = make_target(tmp.path(), AppType::Codex, false);
    let env = make_env(&tmp, vec![claude.clone(), codex.clone()], empty_plugins());

    // 1. Pre-existing unowned native file must refuse cross-mode switch to asSkill.
    let pre_existing = claude.agents_dir.as_ref().unwrap().join("native-only.md");
    write_file(
        &pre_existing,
        "---\nname: Native Only\ndescription: User owned\n---\nNative body\n",
    );
    let discovered = SubagentService::list_with_env(&db, &env, true).unwrap();
    let native_agent = discovered
        .agents
        .iter()
        .find(|a| a.name == "Native Only")
        .unwrap();
    assert!(matches!(
        SubagentService::sync_with_env(&db, &env, &native_agent.id, "claude", true, true),
        Err(AppError::Conflict(_))
    ));
    assert!(pre_existing.is_file());
    assert!(!db.get_subagent_deployments(&native_agent.id).unwrap()[0].as_skill);

    // 2. Owned native -> asSkill conflict preserves old owned native file & DB state.
    let owned = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: None,
            revision: None,
            markdown: "---\nname: Switcher\ndescription: Mode test\n---\nBody\n".to_string(),
        },
    )
    .unwrap();
    SubagentService::sync_with_env(&db, &env, &owned.id, "claude", true, false).unwrap();
    let claude_native = claude.agents_dir.as_ref().unwrap().join("switcher.md");
    let claude_unrelated_skill = claude
        .skills_dir
        .as_ref()
        .unwrap()
        .join("switcher")
        .join("SKILL.md");
    write_file(
        &claude_unrelated_skill,
        "---\nname: switcher\ndescription: Unrelated\n---\nDo not overwrite\n",
    );
    assert!(matches!(
        SubagentService::sync_with_env(&db, &env, &owned.id, "claude", true, true),
        Err(AppError::Conflict(_))
    ));
    assert!(claude_native.is_file());
    assert!(fs::read_to_string(&claude_unrelated_skill)
        .unwrap()
        .contains("Do not overwrite"));
    let dep = db
        .get_subagent_deployments(&owned.id)
        .unwrap()
        .into_iter()
        .find(|d| d.app == "claude")
        .unwrap();
    assert!(!dep.as_skill);

    // 3. Owned asSkill -> native on non-native host fails without removing skill.
    SubagentService::sync_with_env(&db, &env, &owned.id, "codex", true, true).unwrap();
    let codex_skill = codex
        .skills_dir
        .as_ref()
        .unwrap()
        .join("switcher")
        .join("SKILL.md");
    assert!(matches!(
        SubagentService::sync_with_env(&db, &env, &owned.id, "codex", true, false),
        Err(AppError::InvalidInput(_))
    ));
    assert!(codex_skill.is_file());
    let codex_dep = db
        .get_subagent_deployments(&owned.id)
        .unwrap()
        .into_iter()
        .find(|d| d.app == "codex")
        .unwrap();
    assert!(codex_dep.as_skill);
}

#[test]
fn disabled_plugins_not_imported_and_unresolved_origins_retained() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);

    let disabled_root = tmp.path().join("plugin-disabled");
    write_file(
        &disabled_root.join("agents").join("skip-me.md"),
        "---\nname: Skip Me\ndescription: Disabled plugin\n---\nNever import\n",
    );
    let enabled_root = tmp.path().join("plugin-live");
    write_file(
        &enabled_root.join("agents").join("live-agent.md"),
        "---\nname: Live Agent\ndescription: Enabled plugin\n---\nLive body\n",
    );

    let mut ok_apps = HashSet::new();
    ok_apps.insert("claude".to_string());

    // Initial scan: disabled plugin is NOT imported; enabled plugin IS imported.
    let snap1 = PluginInventorySnapshot {
        plugins: vec![
            PluginOriginRecord {
                id: "off@market".to_string(),
                name: "off".to_string(),
                version: Some("1.0.0".to_string()),
                app: "claude".to_string(),
                enabled: false,
                install_path: Some(disabled_root.to_string_lossy().into_owned()),
            },
            PluginOriginRecord {
                id: "live@market".to_string(),
                name: "live".to_string(),
                version: Some("1.0.0".to_string()),
                app: "claude".to_string(),
                enabled: true,
                install_path: Some(enabled_root.to_string_lossy().into_owned()),
            },
        ],
        ok_apps: ok_apps.clone(),
        warnings: Vec::new(),
    };
    let env1 = make_env(&tmp, vec![claude.clone()], snap1);
    let list1 = SubagentService::list_with_env(&db, &env1, true).unwrap();
    assert_eq!(list1.agents.len(), 1);
    assert_eq!(list1.agents[0].name, "Live Agent");
    let live_id = list1.agents[0].id.clone();

    // Enabled plugin becomes unresolved (missing install_path): retain enabled origin + warn.
    let snap2 = PluginInventorySnapshot {
        plugins: vec![PluginOriginRecord {
            id: "live@market".to_string(),
            name: "live".to_string(),
            version: Some("1.0.0".to_string()),
            app: "claude".to_string(),
            enabled: true,
            install_path: Some(
                tmp.path()
                    .join("missing-root")
                    .to_string_lossy()
                    .into_owned(),
            ),
        }],
        ok_apps: ok_apps.clone(),
        warnings: Vec::new(),
    };
    let env2 = make_env(&tmp, vec![claude.clone()], snap2);
    let list2 = SubagentService::list_with_env(&db, &env2, true).unwrap();
    assert!(list2
        .warnings
        .iter()
        .any(|w| w.contains("Could not resolve plugin root")));
    let origins2 = db.get_subagent_plugin_origins(&live_id).unwrap();
    assert_eq!(origins2.len(), 1);
    assert!(origins2[0].enabled);

    // Enabled plugin becomes disabled: preserve origin row with enabled=false, clear plugin_apps.
    let snap3 = PluginInventorySnapshot {
        plugins: vec![PluginOriginRecord {
            id: "live@market".to_string(),
            name: "live".to_string(),
            version: Some("1.0.0".to_string()),
            app: "claude".to_string(),
            enabled: false,
            install_path: Some(enabled_root.to_string_lossy().into_owned()),
        }],
        ok_apps,
        warnings: Vec::new(),
    };
    let env3 = make_env(&tmp, vec![claude], snap3);
    let list3 = SubagentService::list_with_env(&db, &env3, true).unwrap();
    assert_eq!(list3.agents.len(), 1);
    assert!(list3.agents[0].plugin_apps.is_empty());
    let origins3 = db.get_subagent_plugin_origins(&live_id).unwrap();
    assert_eq!(origins3.len(), 1);
    assert!(!origins3[0].enabled);
}

#[test]
fn delete_db_failure_rolls_back_all_metadata_and_restores_files() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);
    let opencode = make_target(tmp.path(), AppType::OpenCode, true);

    let plugin_root = tmp.path().join("plugin-atomic");
    let plugin_md = "---\nname: Atomic\ndescription: Delete rollback test\n---\nAtomic body\n";
    write_file(&plugin_root.join("agents").join("atomic.md"), plugin_md);

    let mut ok_apps = HashSet::new();
    ok_apps.insert("claude".to_string());
    let plugins = PluginInventorySnapshot {
        plugins: vec![PluginOriginRecord {
            id: "atomic@market".to_string(),
            name: "atomic".to_string(),
            version: Some("1.0.0".to_string()),
            app: "claude".to_string(),
            enabled: true,
            install_path: Some(plugin_root.to_string_lossy().into_owned()),
        }],
        ok_apps,
        warnings: Vec::new(),
    };

    let env = make_env(&tmp, vec![claude, opencode.clone()], plugins);
    let list = SubagentService::list_with_env(&db, &env, true).unwrap();
    let agent = &list.agents[0];
    SubagentService::sync_with_env(&db, &env, &agent.id, "opencode", true, false).unwrap();
    let oc_file = opencode.agents_dir.as_ref().unwrap().join("atomic.md");
    assert!(oc_file.is_file());

    // Fail the final UPDATE inside commit_subagent_delete AFTER deployment
    // deletes and hidden-source tombstone inserts have already run.
    db.conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_hide_subagent
             BEFORE UPDATE OF hidden ON subagents
             BEGIN
                 SELECT RAISE(ABORT, 'injected delete failure');
             END;",
        )
        .unwrap();

    let err = SubagentService::delete_with_env(&db, &env, &agent.id, &agent.revision);
    assert!(err.is_err());

    // Savepoint rolled back ALL DB metadata and restored removed owned file.
    assert!(oc_file.is_file());
    assert_eq!(fs::read_to_string(&oc_file).unwrap(), plugin_md);
    assert_eq!(db.get_subagent_deployments(&agent.id).unwrap().len(), 1);
    assert!(db.list_subagent_hidden_sources().unwrap().is_empty());
    let rec = db.get_subagent(&agent.id).unwrap().unwrap();
    assert!(!rec.hidden);
    assert_eq!(
        SubagentService::read_with_env(&db, &env, &agent.id).unwrap(),
        plugin_md
    );
}

#[test]
fn resync_db_failure_restores_target_emits_warning_and_recovers() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let opencode = make_target(tmp.path(), AppType::OpenCode, true);
    let env = make_env(&tmp, vec![opencode.clone()], empty_plugins());

    let v1_md = "---\nname: Recoverable\ndescription: v1\n---\nVersion one\n";
    let v2_md = "---\nname: Recoverable\ndescription: v2\n---\nVersion two\n";
    let created = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: None,
            revision: None,
            markdown: v1_md.to_string(),
        },
    )
    .unwrap();
    SubagentService::sync_with_env(&db, &env, &created.id, "opencode", true, false).unwrap();
    let oc_file = opencode.agents_dir.as_ref().unwrap().join("recoverable.md");
    assert_eq!(fs::read_to_string(&oc_file).unwrap(), v1_md);

    // Inject DB failure on deployment metadata UPDATE during resync.
    db.conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_resync_dep
             BEFORE UPDATE ON subagent_deployments
             BEGIN
                 SELECT RAISE(ABORT, 'injected resync metadata failure');
             END;",
        )
        .unwrap();

    let updated = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: Some(created.id.clone()),
            revision: Some(created.revision.clone()),
            markdown: v2_md.to_string(),
        },
    )
    .expect("SSOT save must succeed even when resync metadata DB update fails");

    assert_eq!(
        SubagentService::read_with_env(&db, &env, &created.id).unwrap(),
        v2_md
    );
    assert!(
        updated
            .sync_warnings
            .iter()
            .any(|w| w.contains("opencode") && w.contains("restored previous target")),
        "expected rollback warning, got {:?}",
        updated.sync_warnings
    );
    // On-disk target restored to v1 so it still matches the stale target_hash in DB.
    assert_eq!(fs::read_to_string(&oc_file).unwrap(), v1_md);

    // Once DB recovers, re-saving the same SSOT content retries resync cleanly.
    db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_resync_dep;")
        .unwrap();
    let recovered = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: Some(updated.id.clone()),
            revision: Some(updated.revision.clone()),
            markdown: v2_md.to_string(),
        },
    )
    .unwrap();
    assert!(recovered.sync_warnings.is_empty());
    assert_eq!(fs::read_to_string(&oc_file).unwrap(), v2_md);
}

#[test]
fn as_skill_creation_rejects_unsafe_non_dir_or_symlink_skills_root() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let codex = make_target(tmp.path(), AppType::Codex, false);
    let skills_root = codex.skills_dir.as_ref().unwrap().clone();
    write_file(&skills_root, "not a directory");

    let env = make_env(&tmp, vec![codex], empty_plugins());
    let created = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: None,
            revision: None,
            markdown: "---\nname: SafeSkill\ndescription: Parent guard\n---\nBody\n".to_string(),
        },
    )
    .unwrap();

    assert!(matches!(
        SubagentService::sync_with_env(&db, &env, &created.id, "codex", true, true),
        Err(AppError::InvalidInput(_))
    ));
    assert!(db.get_subagent_deployments(&created.id).unwrap().is_empty());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let outside = tmp.path().join("outside-skills");
        fs::create_dir_all(&outside).unwrap();
        let codex2 = make_target(tmp.path(), AppType::Codex, false);
        let skills2 = codex2.skills_dir.as_ref().unwrap().clone();
        let _ = fs::remove_file(&skills2);
        symlink(&outside, &skills2).unwrap();

        let env2 = make_env(&tmp, vec![codex2], empty_plugins());
        assert!(matches!(
            SubagentService::sync_with_env(&db, &env2, &created.id, "codex", true, true),
            Err(AppError::InvalidInput(_))
        ));
        assert!(fs::read_dir(&outside).unwrap().next().is_none());
    }
}

#[test]
fn noop_plugin_save_preserves_local_override_until_real_edit() {
    let tmp = TempDir::new().unwrap();
    let db = memory_db();
    let claude = make_target(tmp.path(), AppType::Claude, true);
    let plugin_root = tmp.path().join("plugin-noop");
    let orig_md = "---\nname: Noop Agent\ndescription: Plugin orig\nmodel: sonnet\n---\nBody\n";
    write_file(&plugin_root.join("agents").join("noop.md"), orig_md);

    let mut ok_apps = HashSet::new();
    ok_apps.insert("claude".to_string());
    let plugins = PluginInventorySnapshot {
        plugins: vec![PluginOriginRecord {
            id: "noop@market".to_string(),
            name: "noop".to_string(),
            version: Some("1.0.0".to_string()),
            app: "claude".to_string(),
            enabled: true,
            install_path: Some(plugin_root.to_string_lossy().into_owned()),
        }],
        ok_apps,
        warnings: Vec::new(),
    };
    let env = make_env(&tmp, vec![claude], plugins);
    let list = SubagentService::list_with_env(&db, &env, true).unwrap();
    let agent = &list.agents[0];
    assert!(!agent.local_override);

    // Exact identical save does NOT flip local_override.
    let same = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: Some(agent.id.clone()),
            revision: Some(agent.revision.clone()),
            markdown: orig_md.to_string(),
        },
    )
    .unwrap();
    assert!(!same.local_override);
    assert_eq!(same.revision, agent.revision);

    // CRLF-only difference with identical content/metadata also preserves local_override.
    let crlf_same = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: Some(same.id.clone()),
            revision: Some(same.revision.clone()),
            markdown: orig_md.replace('\n', "\r\n"),
        },
    )
    .unwrap();
    assert!(!crlf_same.local_override);

    // Real frontmatter edit (model changed) DOES establish local_override.
    let edited = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: Some(crlf_same.id.clone()),
            revision: Some(crlf_same.revision.clone()),
            markdown: orig_md.replace("model: sonnet", "model: opus"),
        },
    )
    .unwrap();
    assert!(edited.local_override);

    // Subsequent no-op save preserves existing local_override=true.
    let still_override = SubagentService::save_with_env(
        &db,
        &env,
        SubagentSaveRequest {
            id: Some(edited.id.clone()),
            revision: Some(edited.revision.clone()),
            markdown: orig_md.replace("model: sonnet", "model: opus"),
        },
    )
    .unwrap();
    assert!(still_override.local_override);
}
