use super::*;
use crate::services::plugin_inventory::{
    plugin_app_id, record_from_entry, resolve_plugin_root, PluginInventorySnapshot,
    PluginOriginRecord, ALL_PLUGIN_APPS,
};
use crate::services::plugin_manager::{PluginApp, PluginEntry};
use crate::services::skill::editor::SkillWorkspaceFileWrite;
use std::collections::HashSet;

fn create_plugin_skill(root: &Path, rel_dir: &str, name: &str, desc: &str, body: &str) -> PathBuf {
    let dir = root.join(rel_dir);
    fs::create_dir_all(&dir).expect("create plugin skill dir");
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {desc}\n---\n{body}\n"),
    )
    .expect("write SKILL.md");
    dir
}

fn origin(
    app: &str,
    id: &str,
    name: &str,
    version: Option<&str>,
    enabled: bool,
    install_path: &Path,
) -> PluginOriginRecord {
    PluginOriginRecord {
        id: id.to_string(),
        name: name.to_string(),
        version: version.map(str::to_string),
        app: app.to_string(),
        enabled,
        install_path: Some(install_path.to_string_lossy().to_string()),
    }
}

fn snapshot(plugins: Vec<PluginOriginRecord>, ok_apps: &[&str]) -> PluginInventorySnapshot {
    PluginInventorySnapshot {
        plugins,
        ok_apps: ok_apps.iter().map(|s| (*s).to_string()).collect(),
        warnings: Vec::new(),
    }
}

fn ensure_app_dir(home: &Path, rel: &str) -> PathBuf {
    let dir = home.join(rel);
    fs::create_dir_all(&dir).expect("create app skills dir");
    dir
}

#[test]
#[serial_test::serial]
fn plugin_skill_import_merges_identical_content_and_unions_origin_apps() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let claude_skills = ensure_app_dir(home.path(), ".claude/skills");
    let codex_skills = ensure_app_dir(home.path(), ".codex/skills");
    let agy_skills = ensure_app_dir(home.path(), ".gemini/config/skills");

    let claude_plugin = home.path().join("plugins/claude-design");
    let agy_plugin = home.path().join("plugins/agy-design");
    create_plugin_skill(
        &claude_plugin,
        "skills/shared-design",
        "Shared Design",
        "Identical design skill",
        "# Same Body",
    );
    create_plugin_skill(
        &agy_plugin,
        "skills/shared-design",
        "Shared Design",
        "Identical design skill",
        "# Same Body",
    );

    db.set_skill_auto_sync_enabled(true).expect("auto sync on");
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![
                origin(
                    "claude",
                    "alpha@official",
                    "alpha",
                    Some("1.0.0"),
                    true,
                    &claude_plugin,
                ),
                origin("agy", "beta", "beta", Some("1.0.0"), true, &agy_plugin),
            ],
            &["claude", "agy"],
        ),
        false,
    )
    .expect("sync");

    let skills = db.get_all_installed_skills().expect("skills");
    assert_eq!(
        skills.len(),
        1,
        "identical content should merge into 1 skill"
    );
    let skill = skills.values().next().unwrap();
    assert_eq!(skill.directory, "shared-design");
    assert!(!skill.apps.claude, "origin app claude must not duplicate");
    assert!(!skill.apps.agy, "origin app agy must not duplicate");
    assert!(skill.apps.codex, "non-origin app codex should auto-sync");

    assert!(!claude_skills.join("shared-design").exists());
    assert!(!agy_skills.join("shared-design").exists());
    assert!(codex_skills.join("shared-design").exists());

    let entry = status.entries.iter().find(|e| e.id == skill.id).unwrap();
    assert_eq!(entry.plugin_apps, vec!["agy", "claude"]);
    assert_eq!(entry.plugin_names, vec!["alpha", "beta"]);
    assert!(!entry.update_available);
}

#[test]
#[serial_test::serial]
fn plugin_skill_same_identity_picks_newest_version_and_refreshes_clean_copy() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let _codex = ensure_app_dir(home.path(), ".codex/skills");
    let agy_skills = ensure_app_dir(home.path(), ".gemini/config/skills");

    let claude_v1 = home.path().join("plugins/claude-v1");
    let grok_v2 = home.path().join("plugins/grok-v2");
    create_plugin_skill(
        &claude_v1,
        "skills/frontend",
        "Frontend",
        "v1",
        "version 1.0.0",
    );
    create_plugin_skill(
        &grok_v2,
        "skills/frontend",
        "Frontend",
        "v2",
        "version 2.1.0",
    );

    db.set_skill_auto_sync_enabled(true).expect("auto sync");
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![
                origin(
                    "claude",
                    "frontend@official",
                    "frontend",
                    Some("1.0.0"),
                    true,
                    &claude_v1,
                ),
                origin(
                    "grokbuild",
                    "frontend",
                    "frontend",
                    Some("2.1.0"),
                    true,
                    &grok_v2,
                ),
            ],
            &["claude", "grokbuild"],
        ),
        false,
    )
    .expect("sync v2");

    let skill = db
        .get_all_installed_skills()
        .unwrap()
        .into_values()
        .next()
        .unwrap();
    let ssot_md = fs::read_to_string(
        SkillService::get_ssot_dir()
            .unwrap()
            .join(&skill.directory)
            .join("SKILL.md"),
    )
    .unwrap();
    assert!(
        ssot_md.contains("version 2.1.0"),
        "newest version should win"
    );
    assert!(
        fs::read_to_string(agy_skills.join(&skill.directory).join("SKILL.md"))
            .unwrap()
            .contains("version 2.1.0")
    );
    assert_eq!(status.entries[0].plugin_apps, vec!["claude", "grokbuild"]);

    // Upgrade Claude plugin to 3.0.0 (clean SSOT refreshes automatically).
    let claude_v3 = home.path().join("plugins/claude-v3");
    create_plugin_skill(
        &claude_v3,
        "skills/frontend",
        "Frontend",
        "v3",
        "version 3.0.0",
    );
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![
                origin(
                    "claude",
                    "frontend@official",
                    "frontend",
                    Some("3.0.0"),
                    true,
                    &claude_v3,
                ),
                origin(
                    "grokbuild",
                    "frontend",
                    "frontend",
                    Some("2.1.0"),
                    true,
                    &grok_v2,
                ),
            ],
            &["claude", "grokbuild"],
        ),
        false,
    )
    .expect("sync v3");

    let ssot_md = fs::read_to_string(
        SkillService::get_ssot_dir()
            .unwrap()
            .join(&skill.directory)
            .join("SKILL.md"),
    )
    .unwrap();
    assert!(ssot_md.contains("version 3.0.0"));
    assert!(
        fs::read_to_string(agy_skills.join(&skill.directory).join("SKILL.md"))
            .unwrap()
            .contains("version 3.0.0")
    );
    assert!(!status.entries[0].update_available);
}

#[test]
#[serial_test::serial]
fn plugin_skill_divergent_content_uses_prefixed_dir_and_deterministic_suffix() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    // Existing local skill with name "helper".
    let ssot = SkillService::get_ssot_dir().unwrap();
    create_plugin_skill(&ssot, "helper", "Local Helper", "Local", "local body");
    let local_hash = SkillService::compute_dir_hash(&ssot.join("helper")).unwrap();
    db.save_skill(&InstalledSkill {
        id: "local:helper".to_string(),
        name: "Local Helper".to_string(),
        description: Some("Local".to_string()),
        directory: "helper".to_string(),
        repo_host: None,
        repo_owner: None,
        repo_name: None,
        repo_branch: None,
        readme_url: None,
        apps: SkillApps::default(),
        installed_at: 1,
        content_hash: Some(local_hash),
        updated_at: 1,
    })
    .unwrap();

    let p1 = home.path().join("plugins/p1");
    let p2 = home.path().join("plugins/p2");
    create_plugin_skill(&p1, "skills/helper", "Helper One", "A", "body A");
    create_plugin_skill(&p2, "skills/helper", "Helper Two", "B", "body B");

    let snap = snapshot(
        vec![
            origin("claude", "plug-a@m1", "plug-a", Some("1.0.0"), true, &p1),
            origin("codex", "plug-a@m2", "plug-a", Some("1.0.0"), true, &p2),
        ],
        &["claude", "codex"],
    );

    // Note: same plugin identity & dir merges when from same plugin identity,
    // so test a distinct nested path inside a third plugin occupying `plug-a--helper`.
    let p3 = home.path().join("plugins/p3");
    create_plugin_skill(&p3, "skills/helper", "Helper Three", "C", "body C");
    let mut colliding = snap.plugins.clone();
    colliding.push(origin(
        "agy",
        "plug-b@m1",
        "plug-b",
        Some("1.0.0"),
        true,
        &p3,
    ));

    // Pre-occupy `plug-b--helper` with unrelated content so deterministic suffix is exercised.
    create_plugin_skill(
        &ssot,
        "plug-b--helper",
        "Manual Prefixed",
        "Unrelated",
        "manual body",
    );
    let manual_hash = SkillService::compute_dir_hash(&ssot.join("plug-b--helper")).unwrap();
    db.save_skill(&InstalledSkill {
        id: "local:plug-b--helper".to_string(),
        name: "Manual Prefixed".to_string(),
        description: Some("Unrelated".to_string()),
        directory: "plug-b--helper".to_string(),
        repo_host: None,
        repo_owner: None,
        repo_name: None,
        repo_branch: None,
        readme_url: None,
        apps: SkillApps::default(),
        installed_at: 2,
        content_hash: Some(manual_hash),
        updated_at: 2,
    })
    .unwrap();

    SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(colliding, &["claude", "codex", "agy"]),
        false,
    )
    .expect("sync collisions");

    let dirs: HashSet<String> = db
        .get_all_installed_skills()
        .unwrap()
        .into_values()
        .map(|s| s.directory)
        .collect();
    assert!(dirs.contains("helper"));
    assert!(dirs.contains("plug-a--helper"));
    assert!(dirs.contains("plug-b--helper"));
    let suffixed = dirs
        .iter()
        .find(|d| d.starts_with("plug-b--helper-"))
        .expect("should allocate deterministic suffix on collision");
    assert_eq!(suffixed.len(), "plug-b--helper-".len() + 8);
}

#[test]
#[serial_test::serial]
fn plugin_disable_uninstall_release_matrix_and_cli_error_preserves_origins() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let claude_p = home.path().join("plugins/c");
    let codex_p = home.path().join("plugins/x");
    create_plugin_skill(&claude_p, "skills/lint", "Lint", "d", "same body");
    create_plugin_skill(&codex_p, "skills/lint", "Lint", "d", "same body");

    SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![
                origin("claude", "lint@c", "lint", Some("1.0.0"), true, &claude_p),
                origin("codex", "lint@x", "lint", Some("1.0.0"), true, &codex_p),
            ],
            &["claude", "codex"],
        ),
        false,
    )
    .unwrap();

    let id = db
        .get_all_installed_skills()
        .unwrap()
        .into_keys()
        .next()
        .unwrap();

    // Transient CLI failure for codex (not in ok_apps) + disable claude:
    // claude is released, codex is preserved!
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &PluginInventorySnapshot {
            plugins: vec![origin(
                "claude",
                "lint@c",
                "lint",
                Some("1.0.0"),
                false,
                &claude_p,
            )],
            ok_apps: HashSet::from(["claude".to_string()]),
            warnings: vec!["codex timeout".to_string()],
        },
        false,
    )
    .unwrap();

    let entry = status.entries.iter().find(|e| e.id == id).unwrap();
    assert_eq!(entry.plugin_apps, vec!["codex"]);
    assert_eq!(status.warnings, Some(vec!["codex timeout".to_string()]));

    // Now codex succeeds with plugin uninstalled -> matrix availability released.
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(vec![], &["claude", "codex"]),
        false,
    )
    .unwrap();
    let entry = status.entries.iter().find(|e| e.id == id).unwrap();
    assert!(entry.plugin_apps.is_empty());
}

#[test]
#[serial_test::serial]
fn no_duplicate_on_origin_app_removes_only_verified_cc_deployment() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let claude_skills = ensure_app_dir(home.path(), ".claude/skills");
    let codex_skills = ensure_app_dir(home.path(), ".codex/skills");
    let plugin_root = home.path().join("plugins/p");
    create_plugin_skill(&plugin_root, "skills/dup", "Dup", "d", "v1 body");

    // Pre-create a CC-owned skill in SSOT enabled for claude and codex.
    let ssot = SkillService::get_ssot_dir().unwrap();
    create_plugin_skill(&ssot, "dup", "Dup", "d", "v1 body");
    let hash = SkillService::compute_dir_hash(&ssot.join("dup")).unwrap();
    let skill_id = "plugin:dup".to_string();
    db.save_skill(&InstalledSkill {
        id: skill_id.clone(),
        name: "Dup".to_string(),
        description: Some("d".to_string()),
        directory: "dup".to_string(),
        repo_host: None,
        repo_owner: None,
        repo_name: None,
        repo_branch: None,
        readme_url: None,
        apps: SkillApps {
            claude: true,
            codex: true,
            ..SkillApps::default()
        },
        installed_at: 1,
        content_hash: Some(hash),
        updated_at: 1,
    })
    .unwrap();
    SkillService::sync_to_app_dir("dup", &AppType::Claude).unwrap();
    SkillService::sync_to_app_dir("dup", &AppType::Codex).unwrap();

    // Plugin now supplies `dup` in Claude -> verified CC deployment removed, Codex kept.
    SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![origin(
                "claude",
                "dup@m",
                "dup",
                Some("1.0.0"),
                true,
                &plugin_root,
            )],
            &["claude"],
        ),
        false,
    )
    .unwrap();

    assert!(!claude_skills.join("dup").exists());
    assert!(codex_skills.join("dup").exists());
    let updated = db.get_installed_skill(&skill_id).unwrap().unwrap();
    assert!(!updated.apps.claude);
    assert!(updated.apps.codex);

    // Explicit toggle back ON for origin app Claude must be rejected.
    assert!(SkillService::toggle_app(&db, &skill_id, &AppType::Claude, true).is_err());

    // Place an unrelated user file of the same name in Claude: must be preserved!
    create_plugin_skill(&claude_skills, "dup", "User Own", "mine", "user content");
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![origin(
                "claude",
                "dup@m",
                "dup",
                Some("1.0.0"),
                true,
                &plugin_root,
            )],
            &["claude"],
        ),
        false,
    )
    .unwrap();
    assert!(claude_skills.join("dup/SKILL.md").exists());
    assert!(fs::read_to_string(claude_skills.join("dup/SKILL.md"))
        .unwrap()
        .contains("user content"));
    assert!(status
        .warnings
        .unwrap_or_default()
        .iter()
        .any(|w| w.contains("Preserved unrelated")));
}

#[test]
#[serial_test::serial]
fn protected_override_preserves_ssot_and_uses_preview_and_guarded_confirm() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let agy_skills = ensure_app_dir(home.path(), ".gemini/config/skills");
    let plugin_v1 = home.path().join("plugins/p-v1");
    create_plugin_skill(&plugin_v1, "skills/guide", "Guide", "v1", "plugin v1");

    db.set_skill_auto_sync_enabled(true).unwrap();
    SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![origin(
                "claude",
                "guide@m",
                "guide",
                Some("1.0.0"),
                true,
                &plugin_v1,
            )],
            &["claude"],
        ),
        false,
    )
    .unwrap();

    let id = "plugin:guide".to_string();
    let ws = SkillService::get_workspace(&db, &id).unwrap();
    assert!(ws.plugin && !ws.local_override);

    // Edit via workspace editor -> local_override = true, plugin cache untouched.
    let saved = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(id.clone()),
            directory: "guide".to_string(),
            revision: Some(ws.revision),
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: Guide\ndescription: custom\n---\ncustom override\n"
                    .to_string(),
            }],
            deletes: vec![],
        },
    )
    .unwrap();
    assert!(saved.local_override && saved.modified);
    assert!(fs::read_to_string(plugin_v1.join("skills/guide/SKILL.md"))
        .unwrap()
        .contains("plugin v1"));
    assert!(fs::read_to_string(agy_skills.join("guide/SKILL.md"))
        .unwrap()
        .contains("custom override"));

    // Plugin updates to v2.0.0 -> local override MUST be preserved with updateAvailable = true.
    let plugin_v2 = home.path().join("plugins/p-v2");
    create_plugin_skill(&plugin_v2, "skills/guide", "Guide", "v2", "plugin v2");
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![origin(
                "claude",
                "guide@m",
                "guide",
                Some("2.0.0"),
                true,
                &plugin_v2,
            )],
            &["claude"],
        ),
        false,
    )
    .unwrap();
    let entry = status.entries.iter().find(|e| e.id == id).unwrap();
    assert!(entry.local_override && entry.update_available);
    assert!(
        fs::read_to_string(SkillService::get_ssot_dir().unwrap().join("guide/SKILL.md"))
            .unwrap()
            .contains("custom override")
    );

    let preview =
        SkillService::preview_plugin_update_from_dir(&db, &id, &plugin_v2.join("skills/guide"))
            .unwrap();
    assert!(preview.before.contains("custom override"));
    assert!(preview.after.contains("plugin v2"));
    assert_eq!(preview.files, vec!["SKILL.md"]);

    // Reject stale local or source revisions.
    assert!(SkillService::confirm_plugin_update_from_dir(
        &db,
        &id,
        &plugin_v2.join("skills/guide"),
        Some("2.0.0"),
        "stale-local",
        &preview.source_revision,
    )
    .is_err());
    assert!(SkillService::confirm_plugin_update_from_dir(
        &db,
        &id,
        &plugin_v2.join("skills/guide"),
        Some("2.0.0"),
        &preview.revision,
        "stale-source",
    )
    .is_err());

    // Confirm with matching revisions -> SSOT & Agy copy update, override clears.
    SkillService::confirm_plugin_update_from_dir(
        &db,
        &id,
        &plugin_v2.join("skills/guide"),
        Some("2.0.0"),
        &preview.revision,
        &preview.source_revision,
    )
    .unwrap();
    let post = SkillService::get_skill_sync_status(&db).unwrap();
    let entry = post.entries.iter().find(|e| e.id == id).unwrap();
    assert!(!entry.local_override && !entry.update_available);
    assert!(fs::read_to_string(agy_skills.join("guide/SKILL.md"))
        .unwrap()
        .contains("plugin v2"));
}

#[test]
#[serial_test::serial]
fn hide_and_unhide_persists_across_auto_sync_and_sync_now() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let codex_skills = ensure_app_dir(home.path(), ".codex/skills");
    let plugin_root = home.path().join("plugins/p");
    create_plugin_skill(&plugin_root, "skills/secret", "Secret", "d", "body");

    db.set_skill_auto_sync_enabled(true).unwrap();
    let snap = snapshot(
        vec![origin(
            "claude",
            "sec@m",
            "sec",
            Some("1.0.0"),
            true,
            &plugin_root,
        )],
        &["claude"],
    );
    SkillService::sync_plugin_skills_from_inventory(&db, &snap, false).unwrap();
    let id = "plugin:secret".to_string();
    assert!(codex_skills.join("secret").exists());

    // Hide disables non-origin apps and removes verified CC deployments.
    SkillService::set_skill_hidden(&db, &id, true).unwrap();
    assert!(!codex_skills.join("secret").exists());
    assert!(SkillService::get_ssot_dir()
        .unwrap()
        .join("secret")
        .exists());

    // Even explicit sync-all-now keeps it hidden!
    let status = SkillService::sync_plugin_skills_from_inventory(&db, &snap, true).unwrap();
    assert!(!codex_skills.join("secret").exists());
    assert!(status.entries.iter().find(|e| e.id == id).unwrap().hidden);

    // Unhide re-syncs eligible non-origin apps when auto-sync is enabled.
    SkillService::set_skill_hidden(&db, &id, false).unwrap();
    assert!(codex_skills.join("secret").exists());
}

#[test]
#[serial_test::serial]
fn auto_sync_default_off_sync_now_new_agent_and_per_cell_exceptions() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let codex_skills = ensure_app_dir(home.path(), ".codex/skills");
    let plugin_root = home.path().join("plugins/p");
    create_plugin_skill(&plugin_root, "skills/tool", "Tool", "d", "body");

    // Default auto-sync is off.
    let initial = SkillService::get_skill_sync_status(&db).unwrap();
    assert!(!initial.auto_sync);

    let snap = snapshot(
        vec![origin(
            "claude",
            "tool@m",
            "tool",
            Some("1.0.0"),
            true,
            &plugin_root,
        )],
        &["claude"],
    );
    // Initial discovery imports into SSOT without deploying when auto-sync is off.
    SkillService::sync_plugin_skills_from_inventory(&db, &snap, false).unwrap();
    assert!(!codex_skills.join("tool").exists());

    // Explicit sync-all-now deploys to installed compatible apps.
    SkillService::sync_plugin_skills_from_inventory(&db, &snap, true).unwrap();
    assert!(codex_skills.join("tool").exists());

    // Enable auto-sync, then opt out Codex -> exception persists across future passes.
    db.set_skill_auto_sync_enabled(true).unwrap();
    let id = "plugin:tool".to_string();
    SkillService::toggle_app(&db, &id, &AppType::Codex, false).unwrap();
    assert!(!codex_skills.join("tool").exists());

    // Newly installed compatible agent (Grok) gets synced while Codex stays excluded!
    let grok_skills = ensure_app_dir(home.path(), ".grok/skills");
    let status = SkillService::sync_plugin_skills_from_inventory(&db, &snap, false).unwrap();
    assert!(grok_skills.join("tool").exists());
    assert!(!codex_skills.join("tool").exists());
    let entry = status.entries.iter().find(|e| e.id == id).unwrap();
    assert_eq!(entry.excluded_apps, vec!["codex"]);

    // Re-enabling Codex clears the exception.
    SkillService::toggle_app(&db, &id, &AppType::Codex, true).unwrap();
    assert!(codex_skills.join("tool").exists());
    let status = SkillService::get_skill_sync_status(&db).unwrap();
    let entry = status.entries.iter().find(|e| e.id == id).unwrap();
    assert!(entry.excluded_apps.is_empty());
}

#[test]
fn plugin_inventory_covers_all_hosts_and_optional_install_path() {
    let ids: Vec<&str> = ALL_PLUGIN_APPS.iter().map(|a| plugin_app_id(*a)).collect();
    assert_eq!(
        ids,
        vec![
            "claude",
            "codex",
            "grokbuild",
            "mcode",
            "openclaw",
            "pi",
            "agy"
        ]
    );
    let rec = record_from_entry(
        PluginApp::Codex,
        PluginEntry {
            id: "demo@official".to_string(),
            name: "demo".to_string(),
            version: Some("1.2.3".to_string()),
            installed: true,
            enabled: true,
            install_path: None,
            ..Default::default()
        },
    );
    assert_eq!(rec.app, "codex");
    assert!(rec.install_path.is_none());
    assert!(resolve_plugin_root(&rec).is_none());
}

#[test]
#[serial_test::serial]
fn codex_and_mcode_fallback_resolve_cache_versions_and_agents_only_plugins() {
    use crate::services::plugin_inventory::{
        resolve_codex_plugin_root, resolve_mcode_plugin_root, resolve_plugin_agents_dir,
        resolve_plugin_skills_dir,
    };

    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let codex_root = home.path().join(".codex");
    let mcode_root = home.path().join(".minimax");

    // Codex nested versions 0.1.0 and 0.2.0
    let codex_v1 = codex_root.join("plugins/cache/ccs-test/demo/0.1.0");
    let codex_v2 = codex_root.join("plugins/cache/ccs-test/demo/0.2.0");
    create_plugin_skill(&codex_v1, "skills/codex-demo", "Demo", "v1", "codex v1");
    create_plugin_skill(&codex_v2, "skills/codex-demo", "Demo", "v2", "codex v2");

    assert_eq!(
        resolve_codex_plugin_root(
            "demo@ccs-test",
            "demo",
            "ccs-test",
            Some("0.1.0"),
            &codex_root
        ),
        Some(codex_v1.clone())
    );
    assert_eq!(
        resolve_codex_plugin_root(
            "demo@ccs-test",
            "demo",
            "ccs-test",
            Some("v0.2.0"),
            &codex_root
        ),
        Some(codex_v2.clone())
    );
    assert_eq!(
        resolve_codex_plugin_root("demo@ccs-test", "demo", "ccs-test", None, &codex_root),
        Some(codex_v2.clone())
    );

    // MCode cache with omitted install_path
    let mcode_v1 = mcode_root.join("plugins/cache/official/helper/1.2.0");
    create_plugin_skill(
        &mcode_v1,
        "skills/mcode-helper",
        "Helper",
        "m",
        "mcode body",
    );
    assert_eq!(
        resolve_mcode_plugin_root(
            "helper@official",
            "helper",
            "official",
            Some("1.2.0"),
            &mcode_root
        ),
        Some(mcode_v1.clone())
    );

    // Agents-only plugin (no skills/ directory)
    let agents_only = codex_root.join("plugins/cache/ccs-test/reviewer/1.0.0");
    fs::create_dir_all(agents_only.join("agents")).unwrap();
    fs::write(agents_only.join("agents/reviewer.md"), "# Reviewer").unwrap();
    let agents_rec = PluginOriginRecord {
        id: "reviewer@ccs-test".to_string(),
        name: "reviewer".to_string(),
        version: Some("1.0.0".to_string()),
        app: "codex".to_string(),
        enabled: true,
        install_path: None,
    };
    assert_eq!(resolve_plugin_root(&agents_rec), Some(agents_only.clone()));
    assert_eq!(
        resolve_plugin_agents_dir(&agents_rec),
        Some(agents_only.join("agents"))
    );
    assert!(resolve_plugin_skills_dir(&agents_rec).is_none());

    // End-to-end sync using omitted install_path for both Codex & MCode + agents-only plugin
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![
                PluginOriginRecord {
                    id: "demo@ccs-test".to_string(),
                    name: "demo".to_string(),
                    version: Some("0.2.0".to_string()),
                    app: "codex".to_string(),
                    enabled: true,
                    install_path: None,
                },
                PluginOriginRecord {
                    id: "helper@official".to_string(),
                    name: "helper".to_string(),
                    version: Some("1.2.0".to_string()),
                    app: "mcode".to_string(),
                    enabled: true,
                    install_path: None,
                },
                agents_rec,
            ],
            &["codex", "mcode"],
        ),
        false,
    )
    .expect("sync via fallback roots");

    assert!(status.warnings.is_none());
    let dirs: HashSet<String> = db
        .get_all_installed_skills()
        .unwrap()
        .into_values()
        .map(|s| s.directory)
        .collect();
    assert!(dirs.contains("codex-demo"));
    assert!(dirs.contains("mcode-helper"));
    let ssot_codex = fs::read_to_string(
        SkillService::get_ssot_dir()
            .unwrap()
            .join("codex-demo/SKILL.md"),
    )
    .unwrap();
    assert!(ssot_codex.contains("codex v2"));
}

#[test]
#[serial_test::serial]
fn fallback_resolution_rejects_traversal_unrelated_manifest_and_disabled_plugin() {
    use crate::services::plugin_inventory::{resolve_codex_plugin_root, resolve_mcode_plugin_root};

    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let codex_root = home.path().join(".codex");
    let mcode_root = home.path().join(".minimax");

    // Traversal and bad identity segments must be rejected.
    assert!(resolve_codex_plugin_root("../evil@m", "../evil", "m", None, &codex_root).is_none());
    assert!(resolve_codex_plugin_root("ok@../bad", "ok", "../bad", None, &codex_root).is_none());
    assert!(resolve_mcode_plugin_root(
        "ok@official",
        "ok",
        "official",
        Some("../../etc"),
        &mcode_root
    )
    .is_none());

    // Unrelated manifest name inside matching folder must be rejected.
    let spoofed = codex_root.join("plugins/cache/ccs-test/target/1.0.0");
    fs::create_dir_all(spoofed.join(".codex-plugin")).unwrap();
    fs::write(
        spoofed.join(".codex-plugin/plugin.json"),
        r#"{"name":"other-plugin","version":"1.0.0"}"#,
    )
    .unwrap();
    create_plugin_skill(&spoofed, "skills/spoof", "Spoof", "bad", "bad");
    assert!(resolve_codex_plugin_root(
        "target@ccs-test",
        "target",
        "ccs-test",
        Some("1.0.0"),
        &codex_root
    )
    .is_none());

    // Disabled plugin must NOT be extracted even when cache exists.
    let disabled_dir = mcode_root.join("plugins/cache/official/offplug/1.0.0");
    create_plugin_skill(&disabled_dir, "skills/off-skill", "Off", "d", "body");
    SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![PluginOriginRecord {
                id: "offplug@official".to_string(),
                name: "offplug".to_string(),
                version: Some("1.0.0".to_string()),
                app: "mcode".to_string(),
                enabled: false,
                install_path: None,
            }],
            &["mcode"],
        ),
        false,
    )
    .unwrap();
    assert!(db.get_all_installed_skills().unwrap().is_empty());
}

#[test]
#[serial_test::serial]
fn unresolved_enabled_plugin_preserves_prior_origins_and_warns() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let codex_root = home.path().join(".codex");
    let codex_plugin = codex_root.join("plugins/cache/ccs-test/keep/1.0.0");
    create_plugin_skill(&codex_plugin, "skills/keep-skill", "Keep", "d", "body");

    let initial = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![PluginOriginRecord {
                id: "keep@ccs-test".to_string(),
                name: "keep".to_string(),
                version: Some("1.0.0".to_string()),
                app: "codex".to_string(),
                enabled: true,
                install_path: None,
            }],
            &["codex"],
        ),
        false,
    )
    .unwrap();
    assert_eq!(initial.entries.len(), 1);
    assert_eq!(initial.entries[0].plugin_apps, vec!["codex"]);

    // Temporarily move cache dir so plugin path cannot be resolved while CLI still reports enabled.
    let moved = home.path().join("moved-keep");
    fs::rename(&codex_plugin, &moved).unwrap();

    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![PluginOriginRecord {
                id: "keep@ccs-test".to_string(),
                name: "keep".to_string(),
                version: Some("1.0.0".to_string()),
                app: "codex".to_string(),
                enabled: true,
                install_path: None,
            }],
            &["codex"],
        ),
        false,
    )
    .unwrap();

    assert_eq!(status.entries[0].plugin_apps, vec!["codex"]);
    assert!(status
        .warnings
        .unwrap_or_default()
        .iter()
        .any(|w| w.contains("keep@ccs-test") && w.contains("preserving prior origins")));
}

#[test]
#[serial_test::serial]
fn preview_and_confirm_plugin_update_uses_fallback_when_install_path_omitted() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let _agy = ensure_app_dir(home.path(), ".gemini/config/skills");
    let codex_v1 = home.path().join(".codex/plugins/cache/ccs-test/fb/1.0.0");
    create_plugin_skill(&codex_v1, "skills/fb-skill", "FB", "v1", "plugin v1");

    db.set_skill_auto_sync_enabled(true).unwrap();
    SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![PluginOriginRecord {
                id: "fb@ccs-test".to_string(),
                name: "fb".to_string(),
                version: Some("1.0.0".to_string()),
                app: "codex".to_string(),
                enabled: true,
                install_path: None,
            }],
            &["codex"],
        ),
        false,
    )
    .unwrap();

    let id = "plugin:fb-skill".to_string();
    let ws = SkillService::get_workspace(&db, &id).unwrap();
    let saved = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(id.clone()),
            directory: "fb-skill".to_string(),
            revision: Some(ws.revision),
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: FB\ndescription: edited\n---\nlocal edit\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .unwrap();
    assert!(saved.modified && saved.local_override);

    let codex_v2 = home.path().join(".codex/plugins/cache/ccs-test/fb/2.0.0");
    create_plugin_skill(&codex_v2, "skills/fb-skill", "FB", "v2", "plugin v2");
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![PluginOriginRecord {
                id: "fb@ccs-test".to_string(),
                name: "fb".to_string(),
                version: Some("2.0.0".to_string()),
                app: "codex".to_string(),
                enabled: true,
                install_path: None,
            }],
            &["codex"],
        ),
        false,
    )
    .unwrap();
    let entry = status.entries.iter().find(|e| e.id == id).unwrap();
    assert!(entry.modified && entry.local_override && entry.update_available);

    // Calls resolve_best_plugin_origin directly with install_path: None in DB.
    let preview = SkillService::preview_plugin_update(&db, &id).unwrap();
    assert!(preview.before.contains("local edit"));
    assert!(preview.after.contains("plugin v2"));
    SkillService::confirm_plugin_update(&db, &id, &preview.revision, &preview.source_revision)
        .unwrap();

    let post = SkillService::get_skill_sync_status(&db).unwrap();
    let entry = post.entries.iter().find(|e| e.id == id).unwrap();
    assert!(!entry.modified && !entry.local_override && !entry.update_available);
}

#[test]
#[serial_test::serial]
fn phase2_refresh_protects_foreign_or_hand_modified_target_copy() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let agy_skills = ensure_app_dir(home.path(), ".gemini/config/skills");
    let plugin_v1 = home.path().join("plugins/refresh-v1");
    create_plugin_skill(&plugin_v1, "skills/ref", "Ref", "v1", "body v1");

    db.set_skill_auto_sync_enabled(true).unwrap();
    SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![origin(
                "claude",
                "ref@m",
                "ref",
                Some("1.0.0"),
                true,
                &plugin_v1,
            )],
            &["claude"],
        ),
        false,
    )
    .unwrap();

    // User externally modifies Agy's copy.
    fs::write(
        agy_skills.join("ref/SKILL.md"),
        "---\nname: Ref\ndescription: user\n---\nuser custom copy\n",
    )
    .unwrap();

    // Plugin updates to v2.0.0 -> SSOT refreshes, modified Agy copy survives.
    let plugin_v2 = home.path().join("plugins/refresh-v2");
    create_plugin_skill(&plugin_v2, "skills/ref", "Ref", "v2", "body v2");
    let status = SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![origin(
                "claude",
                "ref@m",
                "ref",
                Some("2.0.0"),
                true,
                &plugin_v2,
            )],
            &["claude"],
        ),
        false,
    )
    .unwrap();

    assert!(
        fs::read_to_string(SkillService::get_ssot_dir().unwrap().join("ref/SKILL.md"))
            .unwrap()
            .contains("body v2")
    );
    assert!(fs::read_to_string(agy_skills.join("ref/SKILL.md"))
        .unwrap()
        .contains("user custom copy"));
    assert!(status
        .warnings
        .unwrap_or_default()
        .iter()
        .any(|w| w.contains("Preserved modified or unrelated copy")));
}

#[test]
fn swap_and_rollback_preserving_link_restores_original_target() {
    use super::super::editor::{rollback_swapped_target, swap_staged_target_preserving_link};

    let root = tempdir().expect("tempdir");
    let target_a = root.path().join("target-a");
    fs::create_dir_all(&target_a).unwrap();
    fs::write(target_a.join("SKILL.md"), "original target").unwrap();

    let dest = root.path().join("dest");
    let stage = tempdir().expect("stage");
    let staged_new = stage.path().join("new");
    fs::create_dir_all(&staged_new).unwrap();
    fs::write(staged_new.join("SKILL.md"), "new copy").unwrap();

    let created_link = SkillService::create_symlink(&target_a, &dest).is_ok();
    if !created_link {
        // Fallback when OS disallows symlink/junction creation in sandbox.
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("SKILL.md"), "original dir").unwrap();
    }

    assert!(swap_staged_target_preserving_link(&dest, stage.path()).unwrap());
    assert!(fs::read_to_string(dest.join("SKILL.md"))
        .unwrap()
        .contains("new copy"));
    if created_link {
        assert!(SkillService::is_symlink(&stage.path().join("old")));
    }

    rollback_swapped_target(&dest, stage.path());
    if created_link {
        assert!(SkillService::is_symlink(&dest));
        assert!(fs::read_to_string(target_a.join("SKILL.md"))
            .unwrap()
            .contains("original target"));
    } else {
        assert!(fs::read_to_string(dest.join("SKILL.md"))
            .unwrap()
            .contains("original dir"));
    }

    // Missing stage/new must fail and leave original dest untouched.
    let bad_stage = tempdir().expect("bad stage");
    assert!(swap_staged_target_preserving_link(&dest, bad_stage.path()).is_err());
    if created_link {
        assert!(SkillService::is_symlink(&dest));
    } else {
        assert!(fs::read_to_string(dest.join("SKILL.md"))
            .unwrap()
            .contains("original dir"));
    }
}

#[test]
#[serial_test::serial]
fn import_from_apps_applies_auto_sync_and_honors_exceptions() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let claude_skills = ensure_app_dir(home.path(), ".claude/skills");
    let codex_skills = ensure_app_dir(home.path(), ".codex/skills");
    let grok_skills = ensure_app_dir(home.path(), ".grok/skills");
    create_plugin_skill(&claude_skills, "imp-skill", "Imp", "d", "import body");

    db.set_skill_auto_sync_enabled(true).unwrap();
    let imported = SkillService::import_from_apps(
        &db,
        vec![ImportSkillSelection {
            directory: "imp-skill".to_string(),
            apps: SkillApps::only(&AppType::Claude),
        }],
    )
    .expect("import from apps");

    assert_eq!(imported.len(), 1);
    assert!(imported[0].apps.claude);
    assert!(imported[0].apps.codex);
    assert!(imported[0].apps.grokbuild);
    assert!(codex_skills.join("imp-skill").exists());
    assert!(grok_skills.join("imp-skill").exists());
}

#[test]
#[serial_test::serial]
fn plugin_workspace_reports_modified_on_external_disk_edit() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let plugin_root = home.path().join("plugins/ext-edit-plugin");
    create_plugin_skill(
        &plugin_root,
        "skills/ext-edit",
        "ExtEdit",
        "orig",
        "v1 body",
    );

    SkillService::sync_plugin_skills_from_inventory(
        &db,
        &snapshot(
            vec![origin(
                "claude",
                "ext-edit@m",
                "ext-edit",
                Some("1.0.0"),
                true,
                &plugin_root,
            )],
            &["claude"],
        ),
        false,
    )
    .unwrap();

    let id = "plugin:ext-edit";
    let clean = SkillService::get_workspace(&db, id).unwrap();
    assert!(clean.plugin);
    assert!(!clean.modified);
    assert!(!clean.local_override);

    // Edit SSOT directly on disk without going through save_workspace or rescan.
    let ssot_skill_md = SkillService::get_ssot_dir()
        .unwrap()
        .join("ext-edit/SKILL.md");
    fs::write(
        &ssot_skill_md,
        "---\nname: ExtEdit\ndescription: external\n---\nexternally edited body\n",
    )
    .unwrap();

    let dirty = SkillService::get_workspace(&db, id).unwrap();
    assert!(dirty.plugin);
    assert!(dirty.modified);
    assert!(
        fs::read_to_string(plugin_root.join("skills/ext-edit/SKILL.md"))
            .unwrap()
            .contains("v1 body"),
        "plugin source must remain untouched"
    );
}

#[test]
#[serial_test::serial]
fn unsafe_skills_dir_preserves_origins_and_removed_skill_clears_them() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let plugin_root = home.path().join("plugins/scan-safety");
    create_plugin_skill(&plugin_root, "skills/alpha", "Alpha", "a", "alpha body");
    let snap = snapshot(
        vec![origin(
            "claude",
            "scan-safety@m",
            "scan-safety",
            Some("1.0.0"),
            true,
            &plugin_root,
        )],
        &["claude"],
    );

    let initial = SkillService::sync_plugin_skills_from_inventory(&db, &snap, false).unwrap();
    assert_eq!(initial.entries.len(), 1);
    assert_eq!(initial.entries[0].plugin_apps, vec!["claude"]);
    assert!(initial.warnings.is_none());

    // Replace skills/ with a regular file (unsafe non-directory) -> origin preserved + warning.
    let skills_path = plugin_root.join("skills");
    let backup_skills = home.path().join("skills-backup");
    fs::rename(&skills_path, &backup_skills).unwrap();
    fs::write(&skills_path, "not a directory").unwrap();

    let non_dir = SkillService::sync_plugin_skills_from_inventory(&db, &snap, false).unwrap();
    assert_eq!(non_dir.entries[0].plugin_apps, vec!["claude"]);
    assert!(non_dir
        .warnings
        .unwrap_or_default()
        .iter()
        .any(|w| w.contains("scan-safety@m")
            && w.contains("not a directory")
            && w.contains("preserving prior origins")));

    // When OS allows symlinks/junctions, a symlinked skills/ must also preserve origin + warn.
    fs::remove_file(&skills_path).unwrap();
    if SkillService::create_symlink(&backup_skills, &skills_path).is_ok() {
        let symlinked = SkillService::sync_plugin_skills_from_inventory(&db, &snap, false).unwrap();
        assert_eq!(symlinked.entries[0].plugin_apps, vec!["claude"]);
        assert!(symlinked
            .warnings
            .unwrap_or_default()
            .iter()
            .any(|w| w.contains("scan-safety@m")
                && w.contains("symlink or junction")
                && w.contains("preserving prior origins")));
        SkillService::remove_path(&skills_path).unwrap();
    }

    // Valid empty skills/ directory (plugin genuinely removed skills/alpha) -> no ghost origin.
    fs::create_dir_all(&skills_path).unwrap();
    let removed = SkillService::sync_plugin_skills_from_inventory(&db, &snap, false).unwrap();
    assert!(removed.entries[0].plugin_apps.is_empty());
    assert!(removed.warnings.is_none());

    // Valid plugin with no skills/ directory at all -> no warning.
    fs::remove_dir_all(&skills_path).unwrap();
    let no_skills = SkillService::sync_plugin_skills_from_inventory(&db, &snap, false).unwrap();
    assert!(no_skills.entries[0].plugin_apps.is_empty());
    assert!(no_skills.warnings.is_none());
}
