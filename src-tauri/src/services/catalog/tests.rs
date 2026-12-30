use super::*;
use crate::database::Database;
use crate::provider::{Provider, ProviderMeta};
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

async fn spawn_mock_server(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[test]
fn schema_is_additive_on_old_and_fresh_dbs() {
    // Fresh DB
    let fresh = Database::memory().expect("fresh db");
    let entries = CatalogService::lookup(&fresh, &["skill:a".into()]).expect("lookup fresh");
    assert!(entries.is_empty());

    // Simulate an old DB missing catalog tables, then run create_tables_on_conn.
    let conn = Connection::open_in_memory().expect("old conn");
    conn.execute_batch(
        "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT);
         PRAGMA user_version = 30;",
    )
    .expect("old schema");
    Database::create_tables_on_conn(&conn).expect("upgrade tables");
    assert!(Database::table_exists(&conn, "catalog_translations").expect("translations exists"));
    assert!(Database::table_exists(&conn, "catalog_metadata").expect("metadata exists"));
}

#[test]
fn cache_separation_note_preservation_and_removal() {
    let db = Database::memory().expect("db");
    let h1 = source_hash("First English description");
    let h2 = source_hash("Updated English description");
    assert_ne!(h1, h2);

    db.upsert_catalog_translation(
        &h1,
        "First English description",
        "Mô tả tiếng Việt đầu tiên",
    )
    .expect("insert trans 1");
    db.upsert_catalog_metadata("skill:demo", "First English description", &h1)
        .expect("insert meta 1");
    // Reusable translation shared across different keys with the same source text.
    db.upsert_catalog_metadata("plugin:claude:demo", "First English description", &h1)
        .expect("insert meta 2");

    let note_entry =
        CatalogService::set_note(&db, "skill:demo", Some("  Ghi chú riêng  ")).expect("set note");
    assert_eq!(note_entry.custom_vi_note.as_deref(), Some("Ghi chú riêng"));
    assert_eq!(
        note_entry.translated.as_deref(),
        Some("Mô tả tiếng Việt đầu tiên")
    );

    // Updating original description / source_hash must NOT overwrite custom_vi_note.
    db.upsert_catalog_metadata("skill:demo", "Updated English description", &h2)
        .expect("update meta");
    let after_update = CatalogService::lookup(&db, &["skill:demo".into()]).expect("lookup");
    assert_eq!(after_update.len(), 1);
    assert_eq!(after_update[0].original, "Updated English description");
    assert_eq!(after_update[0].translated, None);
    assert_eq!(
        after_update[0].custom_vi_note.as_deref(),
        Some("Ghi chú riêng")
    );

    // Clearing the note removes the pin while retaining metadata and translation.
    db.upsert_catalog_translation(&h2, "Updated English description", "Mô tả cập nhật")
        .expect("insert trans 2");
    let cleared = CatalogService::set_note(&db, "skill:demo", None).expect("clear note");
    assert_eq!(cleared.custom_vi_note, None);
    assert_eq!(cleared.original, "Updated English description");
    assert_eq!(cleared.translated.as_deref(), Some("Mô tả cập nhật"));

    // Blank note also removes pin.
    let _ = CatalogService::set_note(&db, "skill:demo", Some("temp")).expect("temp note");
    let cleared_blank = CatalogService::set_note(&db, "skill:demo", Some("   ")).expect("blank");
    assert_eq!(cleared_blank.custom_vi_note, None);

    // Shared translation on plugin key remains untouched.
    let other = CatalogService::lookup(&db, &["plugin:claude:demo".into()]).expect("lookup other");
    assert_eq!(
        other[0].translated.as_deref(),
        Some("Mô tả tiếng Việt đầu tiên")
    );
}

#[test]
fn ai_settings_round_trip_and_validation() {
    let db = Database::memory().expect("db");
    let initial = CatalogService::get_ai_settings(&db).expect("initial");
    assert_eq!(
        initial,
        CatalogAiSettings {
            app: None,
            provider_id: None,
            model: None,
            mode: None,
        }
    );

    CatalogService::set_ai_settings(
        &db,
        CatalogAiSettings {
            app: Some("claude".into()),
            provider_id: Some("  prov-1  ".into()),
            model: Some("  claude-3-5-haiku-latest ".into()),
            mode: Some(" CLI ".into()),
        },
    )
    .expect("save settings");

    let saved = CatalogService::get_ai_settings(&db).expect("reload");
    assert_eq!(saved.app.as_deref(), Some("claude"));
    assert_eq!(saved.provider_id.as_deref(), Some("prov-1"));
    assert_eq!(saved.model.as_deref(), Some("claude-3-5-haiku-latest"));
    assert_eq!(saved.mode.as_deref(), Some("cli"));

    // Invalid app rejected.
    let err = CatalogService::set_ai_settings(
        &db,
        CatalogAiSettings {
            app: Some("not-a-real-app".into()),
            provider_id: Some("p".into()),
            model: None,
            mode: None,
        },
    );
    assert!(err.is_err());

    // Invalid mode rejected.
    let mode_err = CatalogService::set_ai_settings(
        &db,
        CatalogAiSettings {
            app: Some("agy".into()),
            provider_id: None,
            model: None,
            mode: Some("invalid".into()),
        },
    );
    assert!(mode_err.is_err());

    // Blank strings normalize to None.
    CatalogService::set_ai_settings(
        &db,
        CatalogAiSettings {
            app: Some("   ".into()),
            provider_id: Some("".into()),
            model: None,
            mode: Some("   ".into()),
        },
    )
    .expect("clear settings");
    assert_eq!(
        CatalogService::get_ai_settings(&db).expect("cleared"),
        CatalogAiSettings::default()
    );
}

#[test]
fn github_validation_and_frontmatter_parsing() {
    // Reject traversal / absolute / drive / UNC / arbitrary characters.
    assert!(github::validate_skill_folder_path("../secret").is_none());
    assert!(github::validate_skill_folder_path("skills/../secret").is_none());
    assert!(github::validate_skill_folder_path("./review-pr").is_none());
    assert!(github::validate_skill_folder_path("skills//review-pr").is_none());
    assert!(github::validate_skill_folder_path("/").is_none());
    assert!(github::validate_skill_folder_path("/etc/passwd").is_none());
    assert!(github::validate_skill_folder_path("  /etc/passwd").is_none());
    assert!(github::validate_skill_folder_path("//server/share/skill").is_none());
    assert!(github::validate_skill_folder_path("\\\\server\\share\\skill").is_none());
    assert!(github::validate_skill_folder_path("C:/skills/demo").is_none());
    assert!(github::validate_skill_folder_path("C:demo").is_none());
    assert!(github::validate_skill_folder_path("a\\b").is_none());
    assert!(github::validate_skill_folder_path("a?b=1").is_none());
    assert!(github::validate_skill_folder_path("a#frag").is_none());
    assert!(github::validate_skill_folder_path("a%2fb").is_none());

    // Valid relative folders (including trailing slash and nested paths) continue to work.
    assert_eq!(
        github::validate_skill_folder_path("review-pr/"),
        Some(vec!["review-pr".to_string()])
    );
    assert_eq!(
        github::validate_skill_folder_path("nested/skills/review-pr"),
        Some(vec![
            "nested".to_string(),
            "skills".to_string(),
            "review-pr".to_string(),
        ])
    );

    // Valid folder produces nested candidates.
    let segs = github::validate_skill_folder_path("review-pr").expect("valid segs");
    let candidates = github::candidate_skill_md_paths(&segs);
    assert_eq!(candidates[0], vec!["review-pr", "SKILL.md"]);
    assert_eq!(candidates[1], vec!["skills", "review-pr", "SKILL.md"]);

    // Missing branch defaults to HEAD.
    let url = github::build_raw_github_url(
        "https://raw.githubusercontent.com",
        &CatalogGithubRef {
            owner: "acme".into(),
            repo: "skills".into(),
            branch: None,
            path: "review-pr".into(),
        },
        &candidates[1],
    )
    .expect("url");
    assert_eq!(
        url,
        "https://raw.githubusercontent.com/acme/skills/HEAD/skills/review-pr/SKILL.md"
    );

    // Invalid owner/repo rejected.
    assert!(github::build_raw_github_url(
        "https://raw.githubusercontent.com",
        &CatalogGithubRef {
            owner: "bad/owner".into(),
            repo: "skills".into(),
            branch: Some("main".into()),
            path: "review-pr".into(),
        },
        &candidates[0],
    )
    .is_none());

    // Parse BOM + CRLF + YAML description.
    let md = "\u{feff}---\r\nname: demo\r\ndescription: \"Helps review\r\n  pull requests\"\r\n---\r\n# Body\r\n";
    assert_eq!(
        github::parse_frontmatter_description(md).as_deref(),
        Some("Helps review pull requests")
    );

    // Fallback when unquoted colon breaks strict YAML.
    let messy = "---\nname: demo\ndescription: Review PRs: fast and safe\n---\nBody";
    assert_eq!(
        github::parse_frontmatter_description(messy).as_deref(),
        Some("Review PRs: fast and safe")
    );
}

#[tokio::test]
async fn translate_visible_caches_hits_fetches_github_and_preserves_notes() {
    let db = Arc::new(Database::memory().expect("db"));
    let translate_hits = Arc::new(AtomicUsize::new(0));
    let github_hits = Arc::new(AtomicUsize::new(0));

    let th = translate_hits.clone();
    let translate_app = Router::new().route(
        "/translate_a/single",
        get(move |Query(params): Query<HashMap<String, String>>| {
            let th = th.clone();
            async move {
                th.fetch_add(1, Ordering::SeqCst);
                let q = params.get("q").cloned().unwrap_or_default();
                let translated = q
                    .split('\n')
                    .map(|line| format!("VI:{line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                Json(json!([[[translated, q, null, null, 1]]]))
            }
        }),
    );

    let gh = github_hits.clone();
    let github_app = Router::new()
        .route(
            "/acme/tools/HEAD/skills/my-skill/SKILL.md",
            get(move || {
                let gh = gh.clone();
                async move {
                    gh.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::OK,
                        "---\nname: my-skill\ndescription: Automates local builds\n---\n# Docs\n",
                    )
                }
            }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND });

    let translate_base = format!(
        "{}/translate_a/single",
        spawn_mock_server(translate_app).await
    );
    let github_base = spawn_mock_server(github_app).await;

    // Pre-pin a custom note on one item.
    CatalogService::set_note(&db, "skill:pinned", Some("Ghi chú cố định")).expect("pin");

    let items = vec![
        CatalogItem {
            key: "skillssh:acme/tools/my-skill".into(),
            description: String::new(),
            github: Some(CatalogGithubRef {
                owner: "acme".into(),
                repo: "tools".into(),
                branch: None,
                path: "my-skill".into(),
            }),
        },
        CatalogItem {
            key: "skill:pinned".into(),
            description: "Pinned item original".into(),
            github: None,
        },
    ];

    let first = CatalogService::translate_visible_with_endpoints(
        db.clone(),
        items.clone(),
        &github_base,
        &translate_base,
        true,
    )
    .await
    .expect("first translate");

    assert_eq!(github_hits.load(Ordering::SeqCst), 1);
    assert_eq!(translate_hits.load(Ordering::SeqCst), 1);
    assert_eq!(first[0].original, "Automates local builds");
    assert_eq!(
        first[0].translated.as_deref(),
        Some("VI:Automates local builds")
    );
    assert_eq!(first[1].custom_vi_note.as_deref(), Some("Ghi chú cố định"));
    assert_eq!(first[1].translated, None); // skipped auto-translate while pinned

    // Second call is a complete cache hit -> zero additional network calls.
    let second = CatalogService::translate_visible_with_endpoints(
        db.clone(),
        items,
        &github_base,
        &translate_base,
        true,
    )
    .await
    .expect("second translate");

    assert_eq!(github_hits.load(Ordering::SeqCst), 1);
    assert_eq!(translate_hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        second[0].translated.as_deref(),
        Some("VI:Automates local builds")
    );

    // Changed original retranslates only the changed item.
    let updated = CatalogService::translate_visible_with_endpoints(
        db,
        vec![CatalogItem {
            key: "skillssh:acme/tools/my-skill".into(),
            description: "New build helper".into(),
            github: None,
        }],
        &github_base,
        &translate_base,
        true,
    )
    .await
    .expect("updated translate");
    assert_eq!(translate_hits.load(Ordering::SeqCst), 2);
    assert_eq!(updated[0].original, "New build helper");
    assert_eq!(
        updated[0].translated.as_deref(),
        Some("VI:New build helper")
    );
}

#[tokio::test]
async fn translate_visible_non_vi_resolves_github_without_google_calls() {
    let db = Arc::new(Database::memory().expect("db"));
    let translate_hits = Arc::new(AtomicUsize::new(0));
    let github_hits = Arc::new(AtomicUsize::new(0));

    let th = translate_hits.clone();
    let translate_app = Router::new().route(
        "/translate_a/single",
        get(move || {
            let th = th.clone();
            async move {
                th.fetch_add(1, Ordering::SeqCst);
                Json(json!([[["should not be called", "x", null, null, 1]]]))
            }
        }),
    );

    let gh = github_hits.clone();
    let github_app = Router::new()
        .route(
            "/acme/tools/HEAD/skills/en-only/SKILL.md",
            get(move || {
                let gh = gh.clone();
                async move {
                    gh.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::OK,
                        "---\nname: en-only\ndescription: English only description\n---\n# Body\n",
                    )
                }
            }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND });

    let translate_base = format!(
        "{}/translate_a/single",
        spawn_mock_server(translate_app).await
    );
    let github_base = spawn_mock_server(github_app).await;

    // Pre-seed a prior valid cache entry and a locked custom note.
    let prior_hash = source_hash("Previously cached");
    db.upsert_catalog_translation(&prior_hash, "Previously cached", "Đã dịch trước")
        .expect("seed translation");
    CatalogService::set_note(&db, "skill:prior", Some("Ghi chú cũ")).expect("seed note");

    let items = vec![
        CatalogItem {
            key: "skillssh:acme/tools/en-only".into(),
            description: String::new(),
            github: Some(CatalogGithubRef {
                owner: "acme".into(),
                repo: "tools".into(),
                branch: None,
                path: "en-only".into(),
            }),
        },
        CatalogItem {
            key: "skill:prior".into(),
            description: "Previously cached".into(),
            github: None,
        },
    ];

    let entries = CatalogService::translate_visible_with_endpoints(
        db.clone(),
        items,
        &github_base,
        &translate_base,
        false,
    )
    .await
    .expect("non-vi resolve");

    assert_eq!(github_hits.load(Ordering::SeqCst), 1);
    assert_eq!(translate_hits.load(Ordering::SeqCst), 0);
    assert_eq!(entries[0].original, "English only description");
    assert_eq!(entries[0].translated, None);
    assert_eq!(entries[1].original, "Previously cached");
    assert_eq!(entries[1].translated.as_deref(), Some("Đã dịch trước"));
    assert_eq!(entries[1].custom_vi_note.as_deref(), Some("Ghi chú cũ"));
}

#[test]
fn codex_chat_routing_and_oauth_rejection() {
    let chat_provider = Provider::with_id(
        "cx1".into(),
        "Codex Chat".into(),
        json!({
            "base_url": "https://api.example.com/v1/chat/completions",
            "api_key": "sk-test-codex-123",
            "model": "gpt-4o-mini"
        }),
        None,
    );
    let req = ai::build_request_for_provider(&AppType::Codex, &chat_provider, None)
        .expect("codex chat req");
    assert_eq!(req.protocol, ai::AiProtocol::OpenAiChat);
    assert_eq!(req.model, "gpt-4o-mini");

    let mut oauth_meta = ProviderMeta::default();
    oauth_meta.provider_type = Some("xai_oauth".into());
    let mut oauth_generic = Provider::with_id("g1".into(), "Grok".into(), json!({}), None);
    oauth_generic.meta = Some(oauth_meta);
    assert!(ai::build_request_for_provider(&AppType::OpenCode, &oauth_generic, None).is_err());
}

#[tokio::test]
async fn translate_batch_falls_back_per_entry_on_mismatch() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let app = Router::new().route(
        "/translate_a/single",
        get(move |Query(params): Query<HashMap<String, String>>| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                let q = params.get("q").cloned().unwrap_or_default();
                if q.contains('\n') {
                    // Simulate Google collapsing lines in a batch request.
                    Json(json!([[["merged output", q, null, null, 1]]]))
                } else {
                    Json(json!([[[format!("VI:{q}"), q, null, null, 1]]]))
                }
            }
        }),
    );
    let base = format!("{}/translate_a/single", spawn_mock_server(app).await);
    let items = vec![("h1".into(), "One".into()), ("h2".into(), "Two".into())];
    let result = translate::translate_batch_with_base(&base, &items).await;
    assert_eq!(calls.load(Ordering::SeqCst), 3); // 1 batch + 2 fallbacks
    assert_eq!(result.get("h1").map(String::as_str), Some("VI:One"));
    assert_eq!(result.get("h2").map(String::as_str), Some("VI:Two"));
}

#[test]
fn ai_request_building_and_response_extraction() {
    // Anthropic fast model selection (prefers Haiku over Sonnet).
    let claude = Provider::with_id(
        "c1".into(),
        "Claude".into(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.example.com",
                "ANTHROPIC_API_KEY": "sk-ant-secret-123",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "claude-haiku-fast",
                "ANTHROPIC_MODEL": "claude-sonnet-big"
            }
        }),
        None,
    );
    let req = ai::build_request_for_provider(&AppType::Claude, &claude, None).expect("claude req");
    assert_eq!(req.protocol, ai::AiProtocol::AnthropicMessages);
    assert_eq!(req.model, "claude-haiku-fast");
    assert_eq!(req.endpoint_url, "https://api.example.com/v1/messages");

    // Pinned model overrides default.
    let pinned = ai::build_request_for_provider(&AppType::Claude, &claude, Some("custom-model"))
        .expect("pinned req");
    assert_eq!(pinned.model, "custom-model");

    // Managed OAuth is rejected cleanly.
    let mut oauth_meta = ProviderMeta::default();
    oauth_meta.provider_type = Some("codex_oauth".into());
    let mut oauth = Provider::with_id("o1".into(), "Codex OAuth".into(), json!({}), None);
    oauth.meta = Some(oauth_meta);
    assert!(ai::build_request_for_provider(&AppType::Codex, &oauth, None).is_err());

    // Response extractors for all 4 protocols.
    assert_eq!(
        ai::extract_response_text(
            ai::AiProtocol::AnthropicMessages,
            &json!({"content": [{"type": "text", "text": "Xin chào"}]})
        )
        .as_deref(),
        Some("Xin chào")
    );
    assert_eq!(
        ai::extract_response_text(
            ai::AiProtocol::OpenAiChat,
            &json!({"choices": [{"message": {"content": "Chào bạn"}}]})
        )
        .as_deref(),
        Some("Chào bạn")
    );
    assert_eq!(
        ai::extract_response_text(
            ai::AiProtocol::OpenAiResponses,
            &json!({"output": [{"content": [{"text": "Từ Responses"}]}]})
        )
        .as_deref(),
        Some("Từ Responses")
    );
    assert_eq!(
        ai::extract_response_text(
            ai::AiProtocol::GeminiNative,
            &json!({"candidates": [{"content": {"parts": [{"text": "Từ Gemini"}]}}]})
        )
        .as_deref(),
        Some("Từ Gemini")
    );
}

#[tokio::test]
async fn ai_execution_routes_and_redacts_secrets() {
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(|Json(body): Json<Value>| async move {
                let model = body.get("model").and_then(Value::as_str).unwrap_or("");
                Json(json!({
                    "choices": [{"message": {"content": format!("ok:{model}")}}]
                }))
            }),
        )
        .route(
            "/v1/messages",
            post(|| async {
                (StatusCode::UNAUTHORIZED, "bad key sk-secret-value-xyz").into_response()
            }),
        );
    let base = spawn_mock_server(app).await;

    let ok_req = ai::ResolvedAiRequest {
        protocol: ai::AiProtocol::OpenAiChat,
        endpoint_url: format!("{base}/v1/chat/completions"),
        model: "gpt-4o-mini".into(),
        headers: reqwest::header::HeaderMap::new(),
        known_secrets: vec!["sk-test".into()],
    };
    let text = ai::execute_ai_request(&ok_req, CatalogAiAction::Explain, "# Skill")
        .await
        .expect("ai ok");
    assert_eq!(text, "ok:gpt-4o-mini");

    let err_req = ai::ResolvedAiRequest {
        protocol: ai::AiProtocol::AnthropicMessages,
        endpoint_url: format!("{base}/v1/messages"),
        model: "claude-haiku-fast".into(),
        headers: reqwest::header::HeaderMap::new(),
        known_secrets: vec!["sk-secret-value-xyz".into()],
    };
    let err = ai::execute_ai_request(&err_req, CatalogAiAction::Translate, "# Skill")
        .await
        .expect_err("should fail")
        .to_string();
    assert!(!err.contains("sk-secret-value-xyz"));
    assert!(err.contains("[REDACTED]"));
}

#[test]
#[serial_test::serial]
fn resolve_provider_request_respects_settings_app_without_pinned_provider() {
    let home = tempfile::tempdir().expect("temp home");
    let _env = crate::test_support::EnvVars::new()
        .set("CC_SWITCH_TEST_HOME", home.path())
        .set("HOME", home.path());
    crate::settings::reload_settings().expect("reload settings");

    let db = Database::memory().expect("db");

    // Seed an active Codex provider; Claude has no valid provider configured.
    let codex_provider = Provider::with_id(
        "codex-active".into(),
        "Codex Active".into(),
        json!({
            "base_url": "https://codex.example.com/v1/chat/completions",
            "api_key": "sk-codex-active",
            "model": "gpt-4o-mini"
        }),
        None,
    );
    db.save_provider(&AppType::Codex, &codex_provider)
        .expect("save codex provider");
    db.set_current_provider(&AppType::Codex, "codex-active")
        .expect("set codex current");

    // User selected Codex as provider app while leaving pinned provider as active default (None).
    CatalogService::set_ai_settings(
        &db,
        CatalogAiSettings {
            app: Some("codex".into()),
            provider_id: None,
            model: None,
            mode: None,
        },
    )
    .expect("save catalog ai settings");

    let req = ai::resolve_provider_request(&db, &AppType::Claude)
        .expect("should resolve active Codex provider instead of Claude");
    assert_eq!(req.protocol, ai::AiProtocol::OpenAiChat);
    assert_eq!(req.model, "gpt-4o-mini");
    assert_eq!(
        req.endpoint_url,
        "https://codex.example.com/v1/chat/completions"
    );
}

#[test]
fn build_cli_prompt_combines_and_truncates_safely() {
    let short = ai::build_cli_prompt(CatalogAiAction::Explain, "# Demo Skill", Some(10_000));
    assert!(short.contains("# Demo Skill"));
    assert!(short.contains("Công dụng chính"));
    assert!(!short.contains("rút gọn"));

    let huge = "a".repeat(2_000);
    let capped = ai::build_cli_prompt(CatalogAiAction::Translate, &huge, Some(600));
    assert!(capped.chars().count() <= 600);
    assert!(capped.contains("rút gọn"));
}
