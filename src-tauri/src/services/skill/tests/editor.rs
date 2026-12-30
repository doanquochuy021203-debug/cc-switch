use super::*;
use crate::services::skill::editor::SkillWorkspaceFileWrite;

fn service_at(remote: &Path, commit: &str) -> SkillService {
    let service = SkillService {
        repo_fixture: Some(remote.to_path_buf()),
        ..SkillService::new()
    };
    service.update_fetch.set_fixture_commit(commit);
    service
}

fn seed_repo_skill(
    db: &Arc<Database>,
    owner: &str,
    directory: &str,
    skill_md: &str,
) -> InstalledSkill {
    let ssot = SkillService::get_ssot_dir().expect("ssot dir");
    let local = ssot.join(directory);
    fs::create_dir_all(&local).expect("create skill dir");
    fs::write(local.join("SKILL.md"), skill_md).expect("write SKILL.md");
    let hash = SkillService::compute_dir_hash(&local).expect("compute hash");
    let skill = InstalledSkill {
        id: format!("{owner}/repo:{directory}"),
        name: directory.to_string(),
        description: Some("Original repo skill".to_string()),
        directory: directory.to_string(),
        repo_host: Some(GITHUB_HOST.to_string()),
        repo_owner: Some(owner.to_string()),
        repo_name: Some("repo".to_string()),
        repo_branch: Some("main".to_string()),
        readme_url: Some(format!(
            "https://github.com/{owner}/repo/blob/main/{directory}/SKILL.md"
        )),
        apps: SkillApps::default(),
        installed_at: 100,
        content_hash: Some(hash),
        updated_at: 100,
    };
    db.save_skill(&skill).expect("save skill");
    skill
}

#[test]
#[serial_test::serial]
fn editor_create_read_update_and_delete_nested_files() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let created = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: None,
            directory: "my-editor-skill".to_string(),
            revision: None,
            writes: vec![
                SkillWorkspaceFileWrite {
                    path: "SKILL.md".to_string(),
                    content: "---\nname: my-editor-skill\ndescription: First draft\n---\n# Hello\n"
                        .to_string(),
                },
                SkillWorkspaceFileWrite {
                    path: "references/guide.md".to_string(),
                    content: "Guide contents".to_string(),
                },
            ],
            deletes: vec![],
        },
    )
    .expect("create workspace");

    assert_eq!(created.id, "local:my-editor-skill");
    assert_eq!(created.name, "my-editor-skill");
    assert_eq!(created.description, "First draft");
    assert_eq!(created.files, vec!["SKILL.md", "references/guide.md"]);
    assert!(!created.modified);
    assert!(!created.plugin);
    assert!(!created.local_override);

    assert_eq!(
        SkillService::read_file(&db, &created.id, "references/guide.md").expect("read nested"),
        "Guide contents"
    );

    let updated = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(created.id.clone()),
            directory: created.directory.clone(),
            revision: Some(created.revision.clone()),
            writes: vec![
                SkillWorkspaceFileWrite {
                    path: "SKILL.md".to_string(),
                    content:
                        "---\nname: my-editor-skill\ndescription: Second draft\n---\n# Updated\n"
                            .to_string(),
                },
                SkillWorkspaceFileWrite {
                    path: "scripts/helper.sh".to_string(),
                    content: "#!/bin/sh\necho ok\n".to_string(),
                },
            ],
            deletes: vec!["references/guide.md".to_string()],
        },
    )
    .expect("update workspace");

    assert_ne!(updated.revision, created.revision);
    assert_eq!(updated.description, "Second draft");
    assert_eq!(updated.files, vec!["SKILL.md", "scripts/helper.sh"]);
    assert!(updated.modified);
    assert!(
        !SkillService::get_installed_skill_dir("my-editor-skill")
            .unwrap()
            .join("references")
            .exists(),
        "empty parent dir should be removed when last file is deleted"
    );
    let stored = db.get_installed_skill(&created.id).unwrap().unwrap();
    assert_eq!(stored.description.as_deref(), Some("Second draft"));
}

#[test]
#[serial_test::serial]
fn editor_rejects_unsafe_paths_collisions_oversize_and_binary() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    // Create requires exact SKILL.md.
    assert!(SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: None,
            directory: "missing-skill-md".to_string(),
            revision: None,
            writes: vec![SkillWorkspaceFileWrite {
                path: "README.md".to_string(),
                content: "no manifest".to_string(),
            }],
            deletes: vec![],
        },
    )
    .is_err());

    // Reserved Windows device name rejected.
    for bad_dir in ["CON", "nul", "../escape", ".hidden", "bad/name"] {
        assert!(
            SkillService::save_workspace(
                &db,
                SkillWorkspaceSaveRequest {
                    id: None,
                    directory: bad_dir.to_string(),
                    revision: None,
                    writes: vec![SkillWorkspaceFileWrite {
                        path: "SKILL.md".to_string(),
                        content: "---\nname: bad\n---\n".to_string(),
                    }],
                    deletes: vec![],
                },
            )
            .is_err(),
            "directory should be rejected: {bad_dir}"
        );
    }

    let created = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: None,
            directory: "safe-skill".to_string(),
            revision: None,
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: safe-skill\n---\noriginal\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("create safe skill");

    // Unsafe relative paths rejected on read and save.
    for bad_path in [
        "../secret.txt",
        "a/../b.md",
        "a\\b.md",
        "/etc/passwd",
        ".git/config",
        "CON.md",
        "trailing.",
        "space ",
    ] {
        assert!(
            SkillService::read_file(&db, &created.id, bad_path).is_err(),
            "read_file should reject {bad_path}"
        );
        assert!(
            SkillService::save_workspace(
                &db,
                SkillWorkspaceSaveRequest {
                    id: Some(created.id.clone()),
                    directory: created.directory.clone(),
                    revision: Some(created.revision.clone()),
                    writes: vec![SkillWorkspaceFileWrite {
                        path: bad_path.to_string(),
                        content: "bad".to_string(),
                    }],
                    deletes: vec![],
                },
            )
            .is_err(),
            "save_workspace should reject {bad_path}"
        );
    }

    // Binary content, oversize file, duplicate case-insensitive paths, and
    // deleting SKILL.md must fail without mutating the workspace.
    assert!(SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(created.id.clone()),
            directory: created.directory.clone(),
            revision: Some(created.revision.clone()),
            writes: vec![SkillWorkspaceFileWrite {
                path: "bin.txt".to_string(),
                content: "abc\0def".to_string(),
            }],
            deletes: vec![],
        },
    )
    .is_err());

    assert!(SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(created.id.clone()),
            directory: created.directory.clone(),
            revision: Some(created.revision.clone()),
            writes: vec![SkillWorkspaceFileWrite {
                path: "huge.md".to_string(),
                content: "x".repeat(1024 * 1024 + 1),
            }],
            deletes: vec![],
        },
    )
    .is_err());

    assert!(SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(created.id.clone()),
            directory: created.directory.clone(),
            revision: Some(created.revision.clone()),
            writes: vec![
                SkillWorkspaceFileWrite {
                    path: "Notes.md".to_string(),
                    content: "one".to_string(),
                },
                SkillWorkspaceFileWrite {
                    path: "notes.md".to_string(),
                    content: "two".to_string(),
                },
            ],
            deletes: vec![],
        },
    )
    .is_err());

    assert!(SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(created.id.clone()),
            directory: created.directory.clone(),
            revision: Some(created.revision.clone()),
            writes: vec![],
            deletes: vec!["SKILL.md".to_string()],
        },
    )
    .is_err());

    // Original content untouched after rejected saves.
    assert_eq!(
        SkillService::read_file(&db, &created.id, "SKILL.md").unwrap(),
        "---\nname: safe-skill\n---\noriginal\n"
    );
    assert_eq!(
        SkillService::get_workspace(&db, &created.id)
            .unwrap()
            .revision,
        created.revision
    );
}

#[test]
#[serial_test::serial]
fn editor_enforces_revision_conflict_and_preserves_files() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let created = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: None,
            directory: "rev-skill".to_string(),
            revision: None,
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: rev-skill\n---\nv1\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("create");

    // External edit on disk invalidates the old revision.
    let skill_md = SkillService::get_installed_skill_dir("rev-skill")
        .unwrap()
        .join("SKILL.md");
    fs::write(&skill_md, "---\nname: rev-skill\n---\nexternal\n").unwrap();

    let err = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(created.id.clone()),
            directory: created.directory.clone(),
            revision: Some(created.revision),
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: rev-skill\n---\nstale\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect_err("stale revision must conflict");
    assert!(err.to_string().contains("Revision conflict"));
    assert_eq!(
        fs::read_to_string(&skill_md).unwrap(),
        "---\nname: rev-skill\n---\nexternal\n"
    );
}

#[test]
#[serial_test::serial]
fn editor_rejects_symlink_or_junction_escape() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let outside = tempdir().expect("outside");
    fs::write(outside.path().join("secret.txt"), "top-secret").unwrap();
    let db = Arc::new(Database::memory().expect("memory db"));

    let created = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: None,
            directory: "link-skill".to_string(),
            revision: None,
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: link-skill\n---\nok\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("create");

    let link_path = SkillService::get_installed_skill_dir("link-skill")
        .unwrap()
        .join("escape");
    if SkillService::create_symlink(outside.path(), &link_path).is_ok() {
        assert!(SkillService::read_file(&db, &created.id, "escape/secret.txt").is_err());
        assert!(SkillService::get_workspace(&db, &created.id).is_err());
        assert!(SkillService::save_workspace(
            &db,
            SkillWorkspaceSaveRequest {
                id: Some(created.id.clone()),
                directory: created.directory.clone(),
                revision: Some(created.revision),
                writes: vec![SkillWorkspaceFileWrite {
                    path: "escape/new.txt".to_string(),
                    content: "nope".to_string(),
                }],
                deletes: vec![],
            },
        )
        .is_err());
        assert!(!outside.path().join("new.txt").exists());
    }
}

#[test]
#[serial_test::serial]
fn editor_resyncs_copy_target_on_save_and_preserves_conflicting_copy() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let created = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: None,
            directory: "agy-copy-skill".to_string(),
            revision: None,
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: agy-copy-skill\ndescription: v1\n---\nv1\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("create");

    SkillService::toggle_app(&db, &created.id, &AppType::Agy, true).expect("enable agy");
    let agy_file = SkillService::get_app_skills_dir(&AppType::Agy)
        .unwrap()
        .join("agy-copy-skill")
        .join("SKILL.md");
    assert_eq!(
        fs::read_to_string(&agy_file).unwrap(),
        "---\nname: agy-copy-skill\ndescription: v1\n---\nv1\n"
    );

    // Saving immediately updates the Copy-mode Agy directory.
    let updated = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(created.id.clone()),
            directory: created.directory.clone(),
            revision: Some(created.revision),
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: agy-copy-skill\ndescription: v2\n---\nv2\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("save resync");
    assert_eq!(
        fs::read_to_string(&agy_file).unwrap(),
        "---\nname: agy-copy-skill\ndescription: v2\n---\nv2\n"
    );

    // Conflicting user edit in Agy directory aborts save without clobbering either side.
    fs::write(&agy_file, "user-edited-agy-copy").unwrap();
    assert!(SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(created.id.clone()),
            directory: created.directory.clone(),
            revision: Some(updated.revision),
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: agy-copy-skill\ndescription: v3\n---\nv3\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .is_err());
    assert_eq!(
        fs::read_to_string(&agy_file).unwrap(),
        "user-edited-agy-copy"
    );
    assert_eq!(
        SkillService::read_file(&db, &created.id, "SKILL.md").unwrap(),
        "---\nname: agy-copy-skill\ndescription: v2\n---\nv2\n"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn protected_update_requires_diff_preview_and_matching_revisions() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    let skill = seed_repo_skill(
        &db,
        "owner",
        "guarded",
        "---\nname: guarded\ndescription: v1\n---\nv1\n",
    );
    let original_hash = skill.content_hash.clone();

    let remote = tempdir().expect("remote");
    let remote_skill = remote.path().join("guarded");
    fs::create_dir_all(&remote_skill).unwrap();
    fs::write(
        remote_skill.join("SKILL.md"),
        "---\nname: guarded\ndescription: upstream v2\n---\nv2\n",
    )
    .unwrap();
    fs::write(remote_skill.join("extra.md"), "new upstream file").unwrap();
    let service = service_at(remote.path(), &"a".repeat(40));

    // Hand-edit via editor: preserves repo provenance and original baseline hash.
    let ws = SkillService::get_workspace(&db, &skill.id).expect("workspace");
    let edited = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(skill.id.clone()),
            directory: skill.directory.clone(),
            revision: Some(ws.revision),
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: guarded\ndescription: hand-edited\n---\nlocal edit\n"
                    .to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("edit repo skill");
    assert!(edited.modified);

    let after_edit = db.get_installed_skill(&skill.id).unwrap().unwrap();
    assert_eq!(after_edit.repo_host, skill.repo_host);
    assert_eq!(after_edit.repo_owner, skill.repo_owner);
    assert_eq!(after_edit.repo_name, skill.repo_name);
    assert_eq!(after_edit.repo_branch, skill.repo_branch);
    assert_eq!(after_edit.content_hash, original_hash);
    let state = db.get_skill_local_state(&skill.id).unwrap().unwrap();
    assert!(state.modified);
    assert_eq!(state.baseline_hash, original_hash);

    // Unconfirmed update_skill must refuse to overwrite.
    let err = service
        .update_skill(&db, &skill.id)
        .await
        .expect_err("must block overwrite");
    assert!(err.to_string().contains("SKILL_UPDATE_CONFIRM_REQUIRED"));

    // Preview returns before/after, changed files, and revisions.
    let preview = service
        .preview_update(&db, &skill.id)
        .await
        .expect("preview update");
    assert!(preview.before.contains("local edit"));
    assert!(preview.after.contains("upstream v2"));
    assert_eq!(preview.files, vec!["SKILL.md", "extra.md"]);
    assert_eq!(preview.revision, edited.revision);

    // Stale local or upstream revision must fail without overwriting.
    assert!(service
        .confirm_update(&db, &skill.id, "stale-local", &preview.source_revision)
        .await
        .is_err());
    assert!(service
        .confirm_update(&db, &skill.id, &preview.revision, "stale-upstream")
        .await
        .is_err());
    assert!(SkillService::read_file(&db, &skill.id, "SKILL.md")
        .unwrap()
        .contains("local edit"));

    // Matching revisions confirm the update and reset modified state.
    service
        .confirm_update(&db, &skill.id, &preview.revision, &preview.source_revision)
        .await
        .expect("confirm update");
    assert!(SkillService::read_file(&db, &skill.id, "SKILL.md")
        .unwrap()
        .contains("upstream v2"));
    let state_after = db.get_skill_local_state(&skill.id).unwrap().unwrap();
    assert!(!state_after.modified);
    assert!(!state_after.local_override);
    assert_ne!(state_after.baseline_hash, original_hash);
}

#[test]
#[serial_test::serial]
fn plugin_skill_override_survives_refresh_and_blocks_permanent_delete() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let ssot = SkillService::get_ssot_dir().expect("ssot");
    let dir = ssot.join("plug-skill");
    write_skill(&dir, "plug-skill");
    let baseline_hash = SkillService::compute_dir_hash(&dir).expect("hash");

    let skill = InstalledSkill {
        id: "plugin:demo:plug-skill".to_string(),
        name: "plug-skill".to_string(),
        description: Some("From plugin".to_string()),
        directory: "plug-skill".to_string(),
        repo_host: None,
        repo_owner: None,
        repo_name: None,
        repo_branch: None,
        readme_url: None,
        apps: SkillApps::only(&AppType::Agy),
        installed_at: 10,
        content_hash: Some(baseline_hash.clone()),
        updated_at: 10,
    };
    db.save_skill(&skill).unwrap();
    SkillService::sync_to_app_dir(&skill.directory, &AppType::Agy).unwrap();
    SkillService::record_plugin_origin(
        &db,
        &skill.id,
        "claude:demo@market",
        Some("1.0.0"),
        Some(&baseline_hash),
    )
    .expect("record origin");

    assert!(SkillService::is_plugin_skill(&db, &skill.id).unwrap());
    assert!(SkillService::can_refresh_from_plugin(&db, &skill.id).unwrap());

    // Edit in SSOT sets local_override = true and survives future plugin refresh.
    let ws = SkillService::get_workspace(&db, &skill.id).unwrap();
    assert!(ws.plugin);
    assert!(!ws.local_override);
    let saved = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: Some(skill.id.clone()),
            directory: skill.directory.clone(),
            revision: Some(ws.revision),
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: plug-skill\ndescription: Custom override\n---\noverride\n"
                    .to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("save plugin override");
    assert!(saved.plugin);
    assert!(saved.local_override);
    assert!(saved.modified);
    assert!(!SkillService::can_refresh_from_plugin(&db, &skill.id).unwrap());

    let refreshed = SkillService::record_plugin_origin(
        &db,
        &skill.id,
        "claude:demo@market",
        Some("2.0.0"),
        Some("new-upstream-hash"),
    )
    .expect("refresh plugin origin");
    assert!(refreshed.local_override);
    assert!(refreshed.modified);
    assert_eq!(refreshed.plugin_version.as_deref(), Some("2.0.0"));
    assert_eq!(
        refreshed.baseline_hash.as_deref(),
        Some(baseline_hash.as_str())
    );
    assert_eq!(
        refreshed.upstream_hash.as_deref(),
        Some("new-upstream-hash")
    );

    // Permanent delete must be rejected for plugin-owned skills.
    assert!(SkillService::delete_permanently(&db, &skill.id).is_err());
    assert!(db.get_installed_skill(&skill.id).unwrap().is_some());

    // Ordinary uninstall hides plugin skill and removes managed copy without deleting SSOT/DB.
    let result = SkillService::uninstall(&db, &skill.id).expect("hide plugin skill");
    assert!(result.backup_path.is_none());
    let still_there = db.get_installed_skill(&skill.id).unwrap().unwrap();
    assert!(still_there.apps.is_empty());
    assert!(dir.join("SKILL.md").is_file());
    assert!(!SkillService::get_app_skills_dir(&AppType::Agy)
        .unwrap()
        .join("plug-skill")
        .exists());
    assert!(db.get_skill_local_state(&skill.id).unwrap().unwrap().hidden);
}

#[test]
#[serial_test::serial]
fn ordinary_uninstall_backs_up_and_permanent_delete_skips_backup() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));

    let backed = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: None,
            directory: "backup-skill".to_string(),
            revision: None,
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: backup-skill\n---\nkeep me\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("create backed skill");
    let uninstall = SkillService::uninstall(&db, &backed.id).expect("uninstall");
    assert!(uninstall.backup_path.is_some());
    assert!(db.get_installed_skill(&backed.id).unwrap().is_none());
    assert!(db.get_skill_local_state(&backed.id).unwrap().is_none());

    let backups = SkillService::list_backups().expect("list backups");
    assert_eq!(backups.len(), 1);
    let restored = SkillService::restore_from_backup(&db, &backups[0].backup_id, &AppType::Claude)
        .expect("restore backup");
    assert_eq!(restored.id, backed.id);

    let permanent = SkillService::save_workspace(
        &db,
        SkillWorkspaceSaveRequest {
            id: None,
            directory: "perm-skill".to_string(),
            revision: None,
            writes: vec![SkillWorkspaceFileWrite {
                path: "SKILL.md".to_string(),
                content: "---\nname: perm-skill\n---\ngone\n".to_string(),
            }],
            deletes: vec![],
        },
    )
    .expect("create permanent skill");
    SkillService::toggle_app(&db, &permanent.id, &AppType::Agy, true).expect("enable agy");

    let backups_before = SkillService::list_backups().unwrap().len();
    SkillService::delete_permanently(&db, &permanent.id).expect("delete permanently");
    assert_eq!(SkillService::list_backups().unwrap().len(), backups_before);
    assert!(db.get_installed_skill(&permanent.id).unwrap().is_none());
    assert!(db.get_skill_local_state(&permanent.id).unwrap().is_none());
    assert!(!SkillService::get_installed_skill_dir("perm-skill")
        .unwrap()
        .exists());
    assert!(!SkillService::get_app_skills_dir(&AppType::Agy)
        .unwrap()
        .join("perm-skill")
        .exists());
}
