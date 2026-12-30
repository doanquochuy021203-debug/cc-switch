//! AI document translation and explanation routing using stored backend providers.
//! Credentials are used strictly in the backend and redacted from all error messages.

use super::CatalogAiAction;
use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::provider::{OpenCodeConfigFormat, Provider};
use crate::proxy::providers::{
    codex_provider_upstream_model, get_claude_api_format,
    should_convert_codex_responses_to_anthropic, should_convert_codex_responses_to_chat,
    should_convert_codex_responses_to_gemini_native, AuthStrategy, ClaudeAdapter, CodexAdapter,
    GeminiAdapter, ProviderAdapter,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use std::str::FromStr;
use std::time::Duration;

pub(crate) const MAX_MARKDOWN_BYTES: usize = 200_000;
const AI_REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";
const DEFAULT_ANTHROPIC_MODEL: &str = "claude-3-5-haiku-latest";
const DEFAULT_OPENAI_MODEL: &str = "gpt-4o-mini";
const DEFAULT_GEMINI_MODEL: &str = "gemini-2.5-flash";
const ERROR_BODY_MAX_CHARS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AiProtocol {
    AnthropicMessages,
    OpenAiChat,
    OpenAiResponses,
    GeminiNative,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedAiRequest {
    pub(crate) protocol: AiProtocol,
    pub(crate) endpoint_url: String,
    pub(crate) model: String,
    pub(crate) headers: HeaderMap,
    pub(crate) known_secrets: Vec<String>,
}

/// Resolve the pinned provider+model or active provider for `requested_app` from SQLite.
/// Must be called without holding locks across network calls.
pub(crate) fn resolve_provider_request(
    db: &Database,
    requested_app: &AppType,
) -> Result<ResolvedAiRequest, AppError> {
    let settings = db.get_catalog_ai_settings()?;
    let pinned_model = settings.model.clone();

    let provider_app = match settings.app.as_deref() {
        Some(raw) => AppType::from_str(raw)?,
        None => requested_app.clone(),
    };

    let provider = if let Some(provider_id) = settings.provider_id.as_deref() {
        db.get_provider_by_id(provider_id, &provider_app)?
            .ok_or_else(|| {
                AppError::Message(format!(
                    "Pinned AI provider '{provider_id}' for '{}' was not found. Update or clear Catalog AI settings.",
                    provider_app.as_str()
                ))
            })?
    } else {
        crate::mode::current::provider_in_use(db, &provider_app)?.ok_or_else(|| {
            AppError::Message(format!(
                "No active provider configured for '{}'. Activate a provider or pin one in Catalog AI settings.",
                provider_app.as_str()
            ))
        })?
    };

    build_request_for_provider(&provider_app, &provider, pinned_model.as_deref())
}

pub(crate) fn build_request_for_provider(
    app: &AppType,
    provider: &Provider,
    pinned_model: Option<&str>,
) -> Result<ResolvedAiRequest, AppError> {
    let pinned_model = pinned_model.map(str::trim).filter(|s| !s.is_empty());

    match app {
        AppType::Claude | AppType::ClaudeDesktop => {
            let adapter = ClaudeAdapter::new();
            let base_url = adapter
                .extract_base_url(provider)
                .map_err(|_| missing_endpoint_error(app, &provider.name))?;
            let auth = adapter
                .extract_auth(provider)
                .ok_or_else(|| missing_auth_error(app, &provider.name))?;
            reject_managed_oauth(auth.strategy, &provider.name)?;
            if provider.is_codex_oauth() || provider.is_xai_oauth() || provider.is_github_copilot()
            {
                return Err(managed_oauth_error(&provider.name));
            }
            reject_managed_oauth(auth.strategy, &provider.name)?;

            let protocol = match get_claude_api_format(provider) {
                "openai_chat" => AiProtocol::OpenAiChat,
                "openai_responses" => AiProtocol::OpenAiResponses,
                "gemini_native" => AiProtocol::GeminiNative,
                _ => AiProtocol::AnthropicMessages,
            };
            let model = pinned_model
                .map(str::to_string)
                .unwrap_or_else(|| pick_fast_model(protocol, provider));

            let mut headers =
                header_vec_to_map(adapter.get_auth_headers(&auth).map_err(|e| {
                    AppError::Message(format!("Invalid provider auth header: {e}"))
                })?);
            let mut known_secrets = vec![auth.api_key.clone()];
            if let Some(tok) = &auth.access_token {
                known_secrets.push(tok.clone());
            }

            if protocol == AiProtocol::AnthropicMessages {
                headers.insert(
                    HeaderName::from_static("anthropic-version"),
                    HeaderValue::from_static("2023-06-01"),
                );
            }
            let endpoint_url = build_protocol_url(&base_url, protocol, &model);
            Ok(ResolvedAiRequest {
                protocol,
                endpoint_url,
                model,
                headers,
                known_secrets,
            })
        }
        AppType::Codex | AppType::GrokBuild => {
            let adapter = CodexAdapter::new();
            let base_url = adapter
                .extract_base_url(provider)
                .map_err(|_| missing_endpoint_error(app, &provider.name))?;
            let auth = adapter
                .extract_auth(provider)
                .ok_or_else(|| missing_auth_error(app, &provider.name))?;
            reject_managed_oauth(auth.strategy, &provider.name)?;
            if provider.is_codex_oauth() || provider.is_xai_oauth() || provider.is_github_copilot()
            {
                return Err(managed_oauth_error(&provider.name));
            }
            reject_managed_oauth(auth.strategy, &provider.name)?;

            let protocol = if should_convert_codex_responses_to_anthropic(provider, "/responses") {
                AiProtocol::AnthropicMessages
            } else if should_convert_codex_responses_to_gemini_native(provider, "/responses") {
                AiProtocol::GeminiNative
            } else if should_convert_codex_responses_to_chat(provider, "/responses") {
                AiProtocol::OpenAiChat
            } else {
                AiProtocol::OpenAiResponses
            };
            let model = pinned_model
                .map(str::to_string)
                .or_else(|| codex_provider_upstream_model(provider))
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| pick_fast_model(protocol, provider));

            let mut headers =
                header_vec_to_map(adapter.get_auth_headers(&auth).map_err(|e| {
                    AppError::Message(format!("Invalid provider auth header: {e}"))
                })?);
            let mut known_secrets = vec![auth.api_key.clone()];
            if let Some(tok) = &auth.access_token {
                known_secrets.push(tok.clone());
            }
            if protocol == AiProtocol::AnthropicMessages {
                headers.insert(
                    HeaderName::from_static("anthropic-version"),
                    HeaderValue::from_static("2023-06-01"),
                );
            }
            let endpoint_url = build_protocol_url(&base_url, protocol, &model);
            Ok(ResolvedAiRequest {
                protocol,
                endpoint_url,
                model,
                headers,
                known_secrets,
            })
        }
        AppType::Gemini | AppType::Agy => {
            if matches!(app, AppType::Agy)
                && crate::services::provider::agy_direct::is_official(provider)
            {
                return Err(AppError::Message(format!(
                    "Official provider '{}' uses managed login and cannot be called directly. Pin an API-key provider in Catalog AI settings.",
                    provider.name
                )));
            }
            let adapter = GeminiAdapter::new();
            let base_url = adapter
                .extract_base_url(provider)
                .ok()
                .filter(|u| !u.trim().is_empty())
                .or_else(|| {
                    matches!(app, AppType::Agy).then(|| DEFAULT_GEMINI_BASE_URL.to_string())
                })
                .ok_or_else(|| missing_endpoint_error(app, &provider.name))?;
            let auth = adapter
                .extract_auth(provider)
                .ok_or_else(|| missing_auth_error(app, &provider.name))?;
            reject_managed_oauth(auth.strategy, &provider.name)?;
            if provider.is_codex_oauth() || provider.is_xai_oauth() || provider.is_github_copilot()
            {
                return Err(managed_oauth_error(&provider.name));
            }

            let protocol = AiProtocol::GeminiNative;
            let model = pinned_model
                .map(str::to_string)
                .unwrap_or_else(|| pick_fast_model(protocol, provider));

            let headers =
                header_vec_to_map(adapter.get_auth_headers(&auth).map_err(|e| {
                    AppError::Message(format!("Invalid provider auth header: {e}"))
                })?);
            let mut known_secrets = vec![auth.api_key.clone()];
            if let Some(tok) = &auth.access_token {
                known_secrets.push(tok.clone());
            }
            let endpoint_url = build_protocol_url(&base_url, protocol, &model);
            Ok(ResolvedAiRequest {
                protocol,
                endpoint_url,
                model,
                headers,
                known_secrets,
            })
        }
        _ => build_generic_provider_request(app, provider, pinned_model),
    }
}

fn build_generic_provider_request(
    app: &AppType,
    provider: &Provider,
    pinned_model: Option<&str>,
) -> Result<ResolvedAiRequest, AppError> {
    if provider.has_official_category() {
        return Err(AppError::Message(format!(
            "Official provider '{}' cannot be called directly from Catalog AI. Pin an API-key provider in Catalog AI settings.",
            provider.name
        )));
    }
    if provider.is_codex_oauth() || provider.is_xai_oauth() || provider.is_github_copilot() {
        return Err(managed_oauth_error(&provider.name));
    }

    let (base_url, api_key, protocol) = extract_generic_config(app, provider)?;
    let model = pinned_model
        .map(str::to_string)
        .unwrap_or_else(|| pick_fast_model(protocol, provider));

    let mut headers = HeaderMap::new();
    let known_secrets = vec![api_key.clone()];
    match protocol {
        AiProtocol::AnthropicMessages => {
            headers.insert(
                HeaderName::from_static("x-api-key"),
                HeaderValue::from_str(&api_key)
                    .map_err(|e| AppError::Message(format!("Invalid API key header: {e}")))?,
            );
            headers.insert(
                HeaderName::from_static("anthropic-version"),
                HeaderValue::from_static("2023-06-01"),
            );
        }
        AiProtocol::GeminiNative => {
            headers.insert(
                HeaderName::from_static("x-goog-api-key"),
                HeaderValue::from_str(&api_key)
                    .map_err(|e| AppError::Message(format!("Invalid API key header: {e}")))?,
            );
        }
        AiProtocol::OpenAiChat | AiProtocol::OpenAiResponses => {
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {api_key}"))
                    .map_err(|e| AppError::Message(format!("Invalid API key header: {e}")))?,
            );
        }
    }

    let endpoint_url = build_protocol_url(&base_url, protocol, &model);
    Ok(ResolvedAiRequest {
        protocol,
        endpoint_url,
        model,
        headers,
        known_secrets,
    })
}

fn extract_generic_config(
    app: &AppType,
    provider: &Provider,
) -> Result<(String, String, AiProtocol), AppError> {
    let settings = &provider.settings_config;
    let first_str = |pointers: &[&str]| -> Option<String> {
        pointers.iter().find_map(|p| {
            settings
                .pointer(p)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
    };

    let (base_url, api_key, protocol) = match app {
        AppType::OpenCode => {
            let format = crate::opencode_config::provider_format(
                settings,
                provider.opencode_config_format(),
            );
            let (url_ptrs, key_ptrs, pkg_ptrs): (&[&str], &[&str], &[&str]) = match format {
                OpenCodeConfigFormat::V2 => (
                    &["/settings/baseURL", "/options/baseURL"],
                    &["/settings/apiKey", "/options/apiKey"],
                    &["/package", "/npm"],
                ),
                OpenCodeConfigFormat::V1 => (
                    &["/options/baseURL", "/settings/baseURL"],
                    &["/options/apiKey", "/settings/apiKey"],
                    &["/npm", "/package"],
                ),
            };
            let pkg = first_str(pkg_ptrs).unwrap_or_default();
            let proto = if pkg.contains("anthropic") {
                AiProtocol::AnthropicMessages
            } else if pkg.contains("google") {
                AiProtocol::GeminiNative
            } else {
                AiProtocol::OpenAiChat
            };
            let base = first_str(url_ptrs).or_else(|| match proto {
                AiProtocol::AnthropicMessages => Some("https://api.anthropic.com".into()),
                AiProtocol::GeminiNative => Some(DEFAULT_GEMINI_BASE_URL.into()),
                _ => pkg
                    .contains("openai")
                    .then(|| "https://api.openai.com/v1".into()),
            });
            (base, first_str(key_ptrs), proto)
        }
        AppType::OpenClaw => (
            first_str(&["/baseUrl", "/baseURL", "/base_url"]),
            first_str(&["/apiKey", "/api_key"]),
            protocol_from_hint(first_str(&["/api"]).as_deref()),
        ),
        AppType::Hermes => (
            first_str(&["/base_url", "/baseUrl", "/baseURL"]),
            first_str(&["/api_key", "/apiKey"]),
            protocol_from_hint(first_str(&["/api_mode"]).as_deref()),
        ),
        AppType::ZCode => (
            first_str(&["/options/baseURL", "/baseURL", "/base_url"]),
            first_str(&["/options/apiKey", "/apiKey", "/api_key"]),
            AiProtocol::OpenAiChat,
        ),
        AppType::Qoder => (
            first_str(&["/baseUrl", "/baseURL", "/base_url"]),
            first_str(&["/apiKey", "/api_key"]),
            AiProtocol::OpenAiChat,
        ),
        AppType::Copilot => (
            first_str(&["/provider/baseUrl", "/baseUrl"]),
            first_str(&["/provider/apiKey", "/apiKey"]),
            AiProtocol::OpenAiChat,
        ),
        AppType::Pi => (
            crate::pi_config::provider_base_url(settings).ok(),
            first_str(&["/apiKey", "/api_key", "/options/apiKey"]),
            protocol_from_hint(first_str(&["/api"]).as_deref()),
        ),
        AppType::Omp => (
            crate::omp_config::provider_base_url(settings).ok(),
            first_str(&["/apiKey", "/api_key", "/options/apiKey"]),
            protocol_from_hint(first_str(&["/api"]).as_deref()),
        ),
        AppType::StepCode => (
            crate::stepcode_config::provider_base_url(settings).ok(),
            first_str(&["/apiKey", "/api_key", "/options/apiKey"]),
            protocol_from_hint(first_str(&["/api"]).as_deref()),
        ),
        _ => (
            first_str(&[
                "/base_url",
                "/baseUrl",
                "/baseURL",
                "/env/ANTHROPIC_BASE_URL",
                "/env/OPENAI_BASE_URL",
                "/env/GOOGLE_GEMINI_BASE_URL",
            ]),
            first_str(&[
                "/apiKey",
                "/api_key",
                "/env/ANTHROPIC_AUTH_TOKEN",
                "/env/ANTHROPIC_API_KEY",
                "/env/OPENAI_API_KEY",
                "/env/GEMINI_API_KEY",
            ]),
            AiProtocol::OpenAiChat,
        ),
    };

    let base_url = base_url.ok_or_else(|| missing_endpoint_error(app, &provider.name))?;
    let api_key = api_key.ok_or_else(|| missing_auth_error(app, &provider.name))?;
    Ok((base_url, api_key, protocol))
}

fn protocol_from_hint(hint: Option<&str>) -> AiProtocol {
    let lower = hint.unwrap_or_default().to_ascii_lowercase();
    if lower.contains("anthropic") {
        AiProtocol::AnthropicMessages
    } else if lower.contains("gemini") || lower.contains("google") {
        AiProtocol::GeminiNative
    } else if lower.contains("responses") {
        AiProtocol::OpenAiResponses
    } else {
        AiProtocol::OpenAiChat
    }
}

fn managed_oauth_error(provider_name: &str) -> AppError {
    AppError::Message(format!(
        "Provider '{provider_name}' uses managed OAuth login and cannot be called directly from Catalog AI. Pin an API-key provider and model in Catalog AI settings."
    ))
}

fn reject_managed_oauth(strategy: AuthStrategy, provider_name: &str) -> Result<(), AppError> {
    if matches!(
        strategy,
        AuthStrategy::CodexOAuth | AuthStrategy::XaiOAuth | AuthStrategy::GitHubCopilot
    ) {
        return Err(managed_oauth_error(provider_name));
    }
    Ok(())
}

fn missing_endpoint_error(app: &AppType, name: &str) -> AppError {
    AppError::Message(format!(
        "Provider '{name}' ({}) is missing an API base URL. Update the provider or pin another provider in Catalog AI settings.",
        app.as_str()
    ))
}

fn missing_auth_error(app: &AppType, name: &str) -> AppError {
    AppError::Message(format!(
        "Provider '{name}' ({}) is missing API credentials. Update the provider or pin another provider in Catalog AI settings.",
        app.as_str()
    ))
}

fn header_vec_to_map(vec: Vec<(http::HeaderName, http::HeaderValue)>) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in vec {
        if let (Ok(rn), Ok(rv)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            map.insert(rn, rv);
        }
    }
    map
}

/// Prefer fast/light configured models when the user hasn't pinned a specific model.
pub(crate) fn pick_fast_model(protocol: AiProtocol, provider: &Provider) -> String {
    let settings = &provider.settings_config;
    let first_str = |pointers: &[&str]| -> Option<String> {
        pointers.iter().find_map(|p| {
            settings
                .pointer(p)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
    };

    match protocol {
        AiProtocol::AnthropicMessages => first_str(&[
            "/env/ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "/env/ANTHROPIC_SMALL_FAST_MODEL",
            "/env/ANTHROPIC_MODEL",
            "/env/ANTHROPIC_DEFAULT_SONNET_MODEL",
            "/model",
        ])
        .unwrap_or_else(|| DEFAULT_ANTHROPIC_MODEL.to_string()),
        AiProtocol::GeminiNative => first_str(&["/env/GEMINI_MODEL", "/model"])
            .unwrap_or_else(|| DEFAULT_GEMINI_MODEL.to_string()),
        AiProtocol::OpenAiChat | AiProtocol::OpenAiResponses => {
            first_str(&["/env/OPENAI_MODEL", "/model"])
                .unwrap_or_else(|| DEFAULT_OPENAI_MODEL.to_string())
        }
    }
}

pub(crate) fn build_protocol_url(base_url: &str, protocol: AiProtocol, model: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    match protocol {
        AiProtocol::AnthropicMessages => {
            let trimmed = strip_suffix_ci(base, "/v1/messages");
            let mut url = format!("{trimmed}/v1/messages");
            while url.contains("/v1/v1") {
                url = url.replace("/v1/v1", "/v1");
            }
            url
        }
        AiProtocol::OpenAiChat => {
            let trimmed = strip_suffix_ci(base, "/chat/completions");
            if trimmed.ends_with("/v1") || trimmed.contains("/v1/") {
                format!("{trimmed}/chat/completions")
            } else {
                format!("{trimmed}/v1/chat/completions")
            }
        }
        AiProtocol::OpenAiResponses => {
            let trimmed = strip_suffix_ci(base, "/responses");
            if trimmed.ends_with("/v1") || trimmed.contains("/v1/") {
                format!("{trimmed}/responses")
            } else {
                format!("{trimmed}/v1/responses")
            }
        }
        AiProtocol::GeminiNative => {
            let clean_model = model.strip_prefix("models/").unwrap_or(model);
            let trimmed = strip_suffix_ci(base, "/v1beta");
            let trimmed = strip_suffix_ci(trimmed, "/v1");
            format!("{trimmed}/v1beta/models/{clean_model}:generateContent")
        }
    }
}

fn strip_suffix_ci<'a>(value: &'a str, suffix: &str) -> &'a str {
    let lower = value.to_ascii_lowercase();
    if lower.ends_with(suffix) {
        value[..value.len() - suffix.len()].trim_end_matches('/')
    } else {
        value
    }
}

fn system_prompt(action: CatalogAiAction) -> &'static str {
    match action {
        CatalogAiAction::Translate => {
            "Bạn là trợ lý dịch thuật kỹ thuật. Hãy dịch chính xác tài liệu Markdown (SKILL.md / AGENT.md) sang Tiếng Việt tự nhiên, rõ ràng. \
Giữ nguyên cấu trúc Markdown, khoá YAML frontmatter, khối code, câu lệnh slash (/skill), đường dẫn file và định danh kỹ thuật. \
Chỉ trả về nội dung Markdown Tiếng Việt, không thêm lời dẫn."
        }
        CatalogAiAction::Explain => {
            "Bạn là trợ lý kỹ thuật AI. Hãy đọc tài liệu Skill / Sub-agent Markdown dưới đây và giải thích rõ ràng bằng Tiếng Việt theo cấu trúc ngắn gọn:\n\
1. **Công dụng chính**\n\
2. **Khi nào nên dùng**\n\
3. **Cách gọi / sử dụng** (giữ nguyên tên lệnh gốc và ví dụ thực tế nếu có)\n\
4. **Đầu vào, điều kiện & lưu ý quan trọng** (nếu tài liệu có đề cập)\n\
Chỉ trả về Markdown rõ ràng, dễ quét nhanh."
        }
    }
}

pub(crate) fn build_request_body(
    protocol: AiProtocol,
    model: &str,
    action: CatalogAiAction,
    markdown: &str,
) -> Value {
    let sys = system_prompt(action);
    match protocol {
        AiProtocol::AnthropicMessages => json!({
            "model": model,
            "max_tokens": 4096,
            "system": sys,
            "messages": [
                { "role": "user", "content": markdown }
            ]
        }),
        AiProtocol::OpenAiChat => json!({
            "model": model,
            "temperature": 0.2,
            "stream": false,
            "messages": [
                { "role": "system", "content": sys },
                { "role": "user", "content": markdown }
            ]
        }),
        AiProtocol::OpenAiResponses => json!({
            "model": model,
            "instructions": sys,
            "input": markdown,
            "stream": false
        }),
        AiProtocol::GeminiNative => json!({
            "systemInstruction": {
                "parts": [{ "text": sys }]
            },
            "contents": [
                { "role": "user", "parts": [{ "text": markdown }] }
            ],
            "generationConfig": {
                "temperature": 0.2
            }
        }),
    }
}

pub(crate) fn extract_response_text(protocol: AiProtocol, json: &Value) -> Option<String> {
    let raw = match protocol {
        AiProtocol::AnthropicMessages => {
            json.get("content").and_then(Value::as_array).map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("")
            })
        }
        AiProtocol::OpenAiChat => json
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(str::to_string),
        AiProtocol::OpenAiResponses => json
            .get("output_text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                json.get("output").and_then(Value::as_array).map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("content").and_then(Value::as_array))
                        .flatten()
                        .filter_map(|c| c.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("")
                })
            }),
        AiProtocol::GeminiNative => json
            .pointer("/candidates/0/content/parts")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("")
            }),
    }?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(crate) async fn execute_ai_request(
    req: &ResolvedAiRequest,
    action: CatalogAiAction,
    markdown: &str,
) -> Result<String, AppError> {
    let body = build_request_body(req.protocol, &req.model, action, markdown);
    let client = crate::proxy::http_client::no_redirect_for_url(&req.endpoint_url)
        .map_err(|e| AppError::Message(redact_error(&e, &req.known_secrets)))?;

    let mut headers = req.headers.clone();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

    let resp = client
        .post(&req.endpoint_url)
        .headers(headers)
        .header("accept", "application/json")
        .header("accept-encoding", "identity")
        .timeout(AI_REQUEST_TIMEOUT)
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            let safe = redact_error(&e.without_url().to_string(), &req.known_secrets);
            let url_safe = crate::url_for_log_with_secrets(&req.endpoint_url, &req.known_secrets);
            AppError::Message(format!("AI request to {url_safe} failed: {safe}"))
        })?;

    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        let snippet = truncate_chars(
            &redact_error(&text, &req.known_secrets),
            ERROR_BODY_MAX_CHARS,
        );
        return Err(AppError::Message(format!(
            "AI provider returned HTTP {status} (model: {}): {snippet}",
            req.model
        )));
    }

    let json: Value = serde_json::from_str(&text).map_err(|e| {
        AppError::Message(format!(
            "AI provider returned invalid JSON (model: {}): {}",
            req.model,
            redact_error(&e.to_string(), &req.known_secrets)
        ))
    })?;

    extract_response_text(req.protocol, &json).ok_or_else(|| {
        AppError::Message(format!(
            "AI provider returned an empty response (model: {})",
            req.model
        ))
    })
}

fn redact_error(message: &str, secrets: &[String]) -> String {
    crate::redact_known_secrets_strict(message, secrets)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let snippet: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{snippet}...")
    } else {
        snippet
    }
}

const CLI_TIMEOUT: Duration = Duration::from_secs(130);
const AGY_WINDOWS_MAX_PROMPT_CHARS: usize = 26_000;

/// Combine system instructions and Markdown into a single prompt suitable for
/// non-interactive CLI invocation. Truncates cleanly on a char boundary when
/// `max_chars` is set (e.g. Windows `CreateProcess` command-line limits for `agy`).
pub(crate) fn build_cli_prompt(
    action: CatalogAiAction,
    markdown: &str,
    max_chars: Option<usize>,
) -> String {
    let sys = system_prompt(action);
    let sep = "\n\n---\n\n";
    let suffix = "\n\n...(Nội dung dài đã được rút gọn theo giới hạn dòng lệnh CLI)...";
    let full = format!("{sys}{sep}{markdown}");

    let Some(limit) = max_chars else {
        return full;
    };
    if full.chars().count() <= limit {
        return full;
    }

    let overhead = sys.chars().count() + sep.chars().count() + suffix.chars().count();
    let md_budget = limit.saturating_sub(overhead);
    let truncated_md: String = markdown.chars().take(md_budget).collect();
    format!("{sys}{sep}{truncated_md}{suffix}")
}

/// Execute Markdown translation or explanation through a local agent CLI.
/// Prioritizes Antigravity CLI (`agy`) and also supports Claude Code (`claude`)
/// and Codex (`codex`).
pub(crate) async fn execute_cli_request(
    app: &AppType,
    pinned_model: Option<&str>,
    action: CatalogAiAction,
    markdown: &str,
) -> Result<String, AppError> {
    let model = pinned_model.map(str::trim).filter(|m| !m.is_empty());
    match app {
        AppType::Agy => execute_agy_cli(model, action, markdown).await,
        AppType::Claude | AppType::ClaudeDesktop => {
            let mut args = vec![
                "-p".to_string(),
                "--output-format".to_string(),
                "text".to_string(),
                "--no-session-persistence".to_string(),
            ];
            if let Some(m) = model {
                args.push("--model".to_string());
                args.push(m.to_string());
            }
            let prompt = build_cli_prompt(action, markdown, None);
            execute_stdin_cli("claude", args, prompt).await
        }
        AppType::Codex => {
            let mut args = vec![
                "exec".to_string(),
                "--skip-git-repo-check".to_string(),
                "--color".to_string(),
                "never".to_string(),
            ];
            if let Some(m) = model {
                args.push("--model".to_string());
                args.push(m.to_string());
            }
            args.push("-".to_string());
            let prompt = build_cli_prompt(action, markdown, None);
            execute_stdin_cli("codex", args, prompt).await
        }
        _ => Err(AppError::Message(format!(
            "CLI mode is currently supported for Antigravity (agy), Claude Code (claude), and Codex (codex). '{}' does not support CLI mode yet; switch to API mode or select Antigravity/Claude/Codex.",
            app.as_str()
        ))),
    }
}

async fn execute_agy_cli(
    pinned_model: Option<&str>,
    action: CatalogAiAction,
    markdown: &str,
) -> Result<String, AppError> {
    use std::process::Stdio;

    let path = tokio::task::spawn_blocking(crate::agy_config::agy_bin_for_cc_switch)
        .await
        .map_err(|e| AppError::Message(format!("Failed to locate Antigravity CLI: {e}")))?
        .map_err(AppError::Message)?
        .ok_or_else(|| {
            AppError::Message(
                "Antigravity CLI (agy) chưa được cài đặt hoặc đang bị tắt trong mục Ứng dụng."
                    .to_string(),
            )
        })?;

    let mut command = crate::agy_config::background_command(&path);
    crate::agy_config::isolate_windows_background_exe(&mut command, &path);
    command.kill_on_drop(true);
    if let Some(dir) = crate::agy_config::override_root_dir() {
        command.arg(format!("--gemini_dir={}", dir.display()));
    }
    crate::agy_config::apply_neutral_current_dir(&mut command);

    let max_chars = cfg!(windows).then_some(AGY_WINDOWS_MAX_PROMPT_CHARS);
    let prompt = build_cli_prompt(action, markdown, max_chars);

    command
        .arg("--output-format=text")
        .arg("--disable-slash-commands")
        .arg("--print-timeout=120s");
    if let Some(model) = pinned_model {
        command.arg(format!("--model={model}"));
    } else {
        command.arg("--effort=low");
    }
    command
        .arg(format!("--print={prompt}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = tokio::time::timeout(CLI_TIMEOUT, command.output())
        .await
        .map_err(|_| {
            AppError::Message(
                "Antigravity CLI (agy) đã hết thời gian chờ (timeout 130s). Hãy thử lại hoặc chọn model nhanh hơn (ví dụ gemini-4-carbon-low).".to_string(),
            )
        })?
        .map_err(|e| AppError::Message(format!("Không thể chạy Antigravity CLI (agy): {e}")))?;

    let stdout = crate::commands::decode_command_output(&output.stdout);
    let stderr = crate::commands::decode_command_output(&output.stderr);
    if !output.status.success() {
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(AppError::Message(format!(
            "Antigravity CLI (agy) trả lỗi ({}): {}",
            output.status,
            truncate_chars(detail, ERROR_BODY_MAX_CHARS)
        )));
    }

    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err(AppError::Message(
            "Antigravity CLI (agy) trả về kết quả rỗng.".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

async fn execute_stdin_cli(
    tool: &'static str,
    args: Vec<String>,
    prompt: String,
) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || run_stdin_cli_blocking(tool, &args, &prompt))
        .await
        .map_err(|e| AppError::Message(format!("{tool} CLI task failed: {e}")))?
}

fn run_stdin_cli_blocking(
    tool: &str,
    args: &[String],
    prompt: &str,
) -> Result<String, AppError> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::time::Instant;

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = crate::commands::detected_tool_command(tool, &arg_refs, Duration::from_secs(10))
        .map_err(AppError::Message)?;
    cmd.current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::Message(format!("Không thể chạy {tool} CLI: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        let bytes = prompt.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= CLI_TIMEOUT {
                    let _ = crate::commands::terminate_child_tree(&mut child);
                    let _ = child.wait();
                    return Err(AppError::Message(format!(
                        "{tool} CLI đã hết thời gian chờ (timeout 130s)."
                    )));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = crate::commands::terminate_child_tree(&mut child);
                return Err(AppError::Message(format!(
                    "Lỗi theo dõi tiến trình {tool} CLI: {e}"
                )));
            }
        }
    };

    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stdout = crate::commands::decode_command_output(&stdout_bytes);
    let stderr = crate::commands::decode_command_output(&stderr_bytes);

    if !status.success() {
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(AppError::Message(format!(
            "{tool} CLI trả lỗi ({status}): {}",
            truncate_chars(detail, ERROR_BODY_MAX_CHARS)
        )));
    }

    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err(AppError::Message(format!(
            "{tool} CLI trả về kết quả rỗng."
        )));
    }
    Ok(trimmed.to_string())
}
