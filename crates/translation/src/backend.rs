//! Common `TranslationBackend` interface plus the optional, disabled-by-default
//! `OpenAiCompatibleBackend` with strict HTTPS, env-var API key handling, secret redaction,
//! rate limiting, and zero automatic external fallback.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ureq::Agent;
use ureq::tls::{TlsConfig, TlsProvider};

use crate::config::{ExternalApiConfig, GenerationSettings};
use crate::error::{TranslationError, TranslationResultError};
use crate::types::{TokenUsage, TranslationModelCapabilities, TranslationModelSummary};

/// Single chat message passed to a translation backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// Model-agnostic translation generation request.
#[derive(Debug, Clone)]
pub struct BackendRequest {
    pub messages: Vec<ChatMessage>,
    pub generation: GenerationSettings,
    /// Optional JSON Schema object for grammar-constrained structured output on `llama-server`.
    pub json_schema: Option<serde_json::Value>,
    /// Explicitly disable reasoning/thinking mode on Qwen3/3.5 models.
    pub disable_thinking: bool,
}

/// Measured response returned by a translation backend.
#[derive(Debug, Clone)]
pub struct BackendResponse {
    pub content: String,
    pub finish_reason: Option<String>,
    pub token_usage: TokenUsage,
    pub prompt_eval_ms: Option<f64>,
    pub predicted_ms: Option<f64>,
    pub elapsed_ms: f64,
}

/// Common interface implemented by `LocalLlamaCppBackend` and optional `OpenAiCompatibleBackend`.
pub trait TranslationBackend: std::fmt::Debug + Send {
    fn model_summary(&self) -> TranslationModelSummary;
    fn capabilities(&self) -> TranslationModelCapabilities;
    fn complete(&mut self, request: &BackendRequest) -> TranslationResultError<BackendResponse>;
    /// Optional real runtime tokenizer token count (`None` if unsupported -> conservative fallback used).
    fn count_tokens(&mut self, _text: &str) -> Option<usize> {
        None
    }
}

/// Optional external OpenAI-compatible HTTP backend.
///
/// Security invariants:
/// - **Disabled by default** (`ExternalApiConfig::enabled == false` returns `ExternalApiDisabled`).
/// - **Never** triggered automatically as fallback when local translation fails.
/// - **Never** sends images; only text messages explicitly chosen by caller.
/// - Reads API key strictly from environment variable (`api_key_env_var`) and **never** logs or formats it.
pub struct OpenAiCompatibleBackend {
    config: ExternalApiConfig,
    api_key: String,
    agent: Agent,
    last_request_at: Option<Instant>,
}

impl std::fmt::Debug for OpenAiCompatibleBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiCompatibleBackend")
            .field("endpoint_url", &self.config.endpoint_url)
            .field("model_name", &self.config.model_name)
            .field("api_key", &"<REDACTED>")
            .finish()
    }
}

impl OpenAiCompatibleBackend {
    /// Constructs an opt-in external API client after verifying explicit user consent, HTTPS, and env key.
    pub fn new(config: ExternalApiConfig) -> TranslationResultError<Self> {
        if !config.enabled {
            return Err(TranslationError::ExternalApiDisabled);
        }
        let ep = config.endpoint_url.trim();
        let is_https = ep.starts_with("https://");
        let is_test_loopback = config.allow_insecure_loopback_for_tests
            && (ep.starts_with("http://127.0.0.1:") || ep.starts_with("http://localhost:"));
        if !is_https && !is_test_loopback {
            return Err(TranslationError::ExternalApiError {
                detail: "external API endpoint must use https:// with TLS verification enabled"
                    .to_owned(),
            });
        }

        let api_key = std::env::var(&config.api_key_env_var).map_err(|_| {
            TranslationError::ExternalApiError {
                detail: format!(
                    "environment variable `{}` is not set; refusing external API request",
                    config.api_key_env_var
                ),
            }
        })?;
        if api_key.trim().is_empty() {
            return Err(TranslationError::ExternalApiError {
                detail: format!("environment variable `{}` is empty", config.api_key_env_var),
            });
        }

        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .build();
        let agent_cfg = Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(
                config.request_timeout_secs.max(5),
            )))
            .http_status_as_error(false)
            .build();
        let agent = Agent::new_with_config(agent_cfg);

        Ok(Self {
            config,
            api_key,
            agent,
            last_request_at: None,
        })
    }

    fn enforce_rate_limit(&mut self) {
        if self.config.min_request_interval_ms == 0 {
            return;
        }
        if let Some(prev) = self.last_request_at {
            let min_gap = Duration::from_millis(self.config.min_request_interval_ms);
            let elapsed = prev.elapsed();
            if elapsed < min_gap {
                std::thread::sleep(min_gap - elapsed);
            }
        }
        self.last_request_at = Some(Instant::now());
    }
}

#[derive(Debug, Deserialize)]
struct OpenAiChatResponse {
    choices: Vec<OpenAiChoice>,
    #[serde(default)]
    usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    message: OpenAiMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiMessage {
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
}

impl TranslationBackend for OpenAiCompatibleBackend {
    fn model_summary(&self) -> TranslationModelSummary {
        TranslationModelSummary {
            id: self.config.model_name.clone(),
            revision: "external-api".to_owned(),
            sha256: "external-unverified".to_owned(),
            architecture: "OpenAI-Compatible Remote Endpoint".to_owned(),
            quantization: None,
            license: "External Service Terms".to_owned(),
            backend_kind: "openai_compatible_api".to_owned(),
            runtime_version: "external-https".to_owned(),
            requested_device: crate::config::TranslationDevice::Auto,
            effective_device: "ExternalAPI".to_owned(),
            gpu_layers_offloaded: None,
            fallback_reason: None,
            capabilities: self.capabilities(),
        }
    }

    fn capabilities(&self) -> TranslationModelCapabilities {
        TranslationModelCapabilities::general_instruction_llm()
    }

    fn complete(&mut self, request: &BackendRequest) -> TranslationResultError<BackendResponse> {
        self.enforce_rate_limit();
        let started = Instant::now();

        let max_tokens = request
            .generation
            .max_output_tokens
            .min(self.config.max_output_tokens.max(64));

        let payload = serde_json::json!({
            "model": self.config.model_name,
            "messages": request.messages,
            "temperature": request.generation.temperature,
            "top_p": request.generation.top_p,
            "max_tokens": max_tokens,
        });
        let body = serde_json::to_string(&payload).map_err(|err| TranslationError::Json {
            detail: err.to_string(),
        })?;

        let auth_header = format!("Bearer {}", self.api_key);
        let mut resp = self
            .agent
            .post(&self.config.endpoint_url)
            .header("Authorization", &auth_header)
            .header("Content-Type", "application/json")
            .send(body.as_bytes())
            .map_err(|err| TranslationError::ExternalApiError {
                detail: format!("HTTP request failed: {err}"),
            })?;

        let status = resp.status().as_u16();
        let raw =
            resp.body_mut()
                .read_to_string()
                .map_err(|err| TranslationError::ExternalApiError {
                    detail: format!("failed to read HTTP response body: {err}"),
                })?;

        if status == 429 {
            return Err(TranslationError::ExternalApiError {
                detail: "external API rate limit exceeded (HTTP 429)".to_owned(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(TranslationError::ExternalApiError {
                detail: format!("external API returned HTTP {status}"),
            });
        }

        let parsed: OpenAiChatResponse =
            serde_json::from_str(&raw).map_err(|err| TranslationError::ExternalApiError {
                detail: format!("invalid OpenAI-compatible JSON response: {err}"),
            })?;
        let first = parsed.choices.into_iter().next().ok_or_else(|| {
            TranslationError::ExternalApiError {
                detail: "external API returned empty choices array".to_owned(),
            }
        })?;
        let content = first.message.content.unwrap_or_default();
        let usage = parsed
            .usage
            .map_or_else(TokenUsage::default, |u| TokenUsage {
                prompt_tokens: u.prompt_tokens,
                completion_tokens: u.completion_tokens,
                total_tokens: u.total_tokens,
            });

        Ok(BackendResponse {
            content,
            finish_reason: first.finish_reason,
            token_usage: usage,
            prompt_eval_ms: None,
            predicted_ms: None,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }
}
