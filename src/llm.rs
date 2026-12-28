//! One trait for every OpenAI-compatible chat model.
//!
//! The app never branches on a vendor. It holds a `Box<dyn ChatModel>` and
//! speaks to it the same way regardless of who is behind it. The only
//! per-vendor differences — endpoint, model id, API key env var, model
//! override env var, and whether the model reasons (`reasoning_effort`) —
//! live in the static [`PROVIDERS`] definition table; one generic [`Client`]
//! implements the trait once and resolves everything from the table row.
//!
//! Selection is by environment, zero preference: [`from_env`] uses the
//! explicitly requested provider when given, otherwise whichever provider's
//! key is configured first in table order (`GROQ_API_KEY`, then
//! `MISTRAL_API_KEY`, then `OLLAMA_API_KEY`). The model resolves as
//! `TOTAL_RECALL_LLM_MODEL`, then the provider's own `*_MODEL` variable, then the table default. A user
//! signs up to a new provider by adding one table row, not by touching the
//! call sites.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::redact::redact_secrets;

// --- Guardrail constants (shared by every impl) ---

/// Maximum in-flight requests (benchmarked sweet spot; see the old
/// 2026-09-15 ingestion probe notes in git history).
pub const MAX_CONCURRENCY: usize = 4;
/// 429 responses are retried at most this many times before giving up.
pub const MAX_429_RETRIES: usize = 5;
/// 5xx responses are retried at most this many times before giving up.
pub const MAX_5XX_RETRIES: usize = 3;
/// Upper bound on a single backoff sleep.
pub const MAX_BACKOFF: Duration = Duration::from_secs(10);
/// Spacing between 5xx retries.
const RETRY_5XX_DELAY: Duration = Duration::from_secs(1);
/// Per-request timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// The context budget the input guard is sized against: 500K tokens.
pub const CONTEXT_WINDOW_TOKENS: usize = 500_000;
/// Per-call input cap, in estimated tokens (~4 chars/token): 90% of the budget.
pub const MAX_INPUT_TOKENS_PER_CALL: usize = CONTEXT_WINDOW_TOKENS * 90 / 100;

/// Rough token estimate at ~4 chars/token (fine for a guard).
pub fn estimate_tokens(text: &str) -> usize {
    text.len() / 4
}

/// Read `Retry-After` (seconds form) from response headers; missing or
/// unparseable → `fallback`. The value is capped at [`MAX_BACKOFF`].
pub fn retry_after_or(headers: &reqwest::header::HeaderMap, fallback: Duration) -> Duration {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs).min(MAX_BACKOFF))
        .unwrap_or(fallback.min(MAX_BACKOFF))
}

// --- Providers ---

/// One row per OpenAI-compatible chat provider. Everything that differs
/// between vendors — endpoint, default model, key env var, model-override
/// env var, and whether the model reasons (`reasoning_effort`) — lives in
/// this table and nowhere else: the wire path and the override logic are
/// one generic [`Client`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderDef {
    /// The provider name ("groq"), used by `--provider` and error labels.
    pub name: &'static str,
    /// The env var carrying this provider's API key ("GROQ_API_KEY").
    pub key_env: &'static str,
    /// The env var carrying a model override ("GROQ_MODEL").
    pub model_env: &'static str,
    /// The OpenAI-compatible chat-completions URL.
    pub api_url: &'static str,
    /// The model id sent when no override is set.
    pub default_model: &'static str,
    /// `Some("low")` for reasoning models (Groq gpt-oss), `None` otherwise.
    pub reasoning_effort: Option<&'static str>,
}

/// Every provider this build knows about, in selection-precedence order.
pub static PROVIDERS: &[ProviderDef] = &[
    ProviderDef {
        name: "groq",
        key_env: "GROQ_API_KEY",
        model_env: "GROQ_MODEL",
        api_url: "https://api.groq.com/openai/v1/chat/completions",
        default_model: "openai/gpt-oss-20b",
        reasoning_effort: Some("low"),
    },
    ProviderDef {
        name: "mistral",
        key_env: "MISTRAL_API_KEY",
        model_env: "MISTRAL_MODEL",
        api_url: "https://api.mistral.ai/v1/chat/completions",
        default_model: "mistral-small-latest",
        reasoning_effort: None,
    },
    ProviderDef {
        name: "ollama",
        key_env: "OLLAMA_API_KEY",
        model_env: "OLLAMA_MODEL",
        api_url: "https://ollama.com/v1/chat/completions",
        default_model: "mimo-v2.6-flash",
        reasoning_effort: None,
    },
];

/// Every vendor this build knows about, in selection-precedence order. A
/// derived read-out of the [`PROVIDERS`] names — the table is the single
/// source of truth (`provider_table_invariants` ties the two together).
pub const KNOWN_VENDORS: &[&str] = &["groq", "mistral", "ollama"];
/// The vendors compiled into this build — all of them; selection is by env key.
pub const VENDORS: &[&str] = KNOWN_VENDORS;

/// The provider definition for `name`, if this build knows it.
pub fn provider_def(name: &str) -> Option<&'static ProviderDef> {
    PROVIDERS.iter().find(|p| p.name == name)
}

#[cfg(any(feature = "groq", feature = "mistral", feature = "ollama"))]
fn load_dotenv() {
    let _ = dotenvy::dotenv();
}
#[cfg(not(any(feature = "groq", feature = "mistral", feature = "ollama")))]
fn load_dotenv() {}

// --- Wire shapes ---

#[derive(Debug, Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<ChatMessage>,
    temperature: f64,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
}

#[derive(Debug, Serialize)]
struct ChatMessage {
    role: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
    usage: Option<Usage>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: ResponseMessage,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResponseMessage {
    content: Option<String>,
}

/// The token accounting the API returns with every completion.
#[derive(Debug, Clone, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
}

/// One one-shot chat completion: the reply text, the wall-clock time it took,
/// the token accounting and the API's `finish_reason`.
#[derive(Debug, Clone)]
pub struct ChatOnce {
    pub text: String,
    pub elapsed_s: f64,
    pub usage: Option<Usage>,
    pub finish_reason: Option<String>,
}

// --- The trait ---

/// A boxed future returned by the trait's async methods. Written out by hand
/// so the crate needs no `async-trait` dependency.
pub type ChatFut<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// One chat model behind a single interface. Implementations differ only in
/// endpoint, model id, key, and whether they send `reasoning_effort`.
pub trait ChatModel: Send + Sync {
    /// The vendor name ("groq" | "mistral") — labels errors only.
    fn vendor(&self) -> &'static str;
    /// The model id this provider sends.
    fn model(&self) -> &str;
    /// One-shot chat completion with an explicit completion budget.
    fn chat_once<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
        max_tokens: u32,
    ) -> ChatFut<'a, ChatOnce>;
    /// Summarise/compact one prompt at the house 32000-token budget.
    fn compact<'a>(&'a self, system: &'a str, user: &'a str) -> ChatFut<'a, String>;
    /// Run several prompts under bounded concurrency, one system prompt each.
    /// Results come back in input order; all-or-error.
    fn compact_batch_pairs<'a>(&'a self, calls: Vec<(String, String)>) -> ChatFut<'a, Vec<String>>;
    /// Batch with a shared system prompt (default: forwards to
    /// [`ChatModel::compact_batch_pairs`]).
    fn compact_batch<'a>(
        &'a self,
        system: &'a str,
        prompts: Vec<String>,
    ) -> ChatFut<'a, Vec<String>> {
        Box::pin(async move {
            let calls = prompts
                .into_iter()
                .map(|p| (system.to_string(), p))
                .collect();
            self.compact_batch_pairs(calls).await
        })
    }
}

// --- Shared HTTP machinery ---

/// The one chat-model type: an OpenAI-compatible chat-completions endpoint
/// resolved from a [`ProviderDef`]. All retry/redaction/cap logic lives here
/// exactly once; providers differ only in the table row they resolve from.
pub struct Client {
    vendor: &'static str,
    model: String,
    api_url: String,
    api_key: String,
    /// `Some("low")` for reasoning models (Groq gpt-oss), `None` otherwise.
    reasoning_effort: Option<&'static str>,
}

impl Client {
    /// The one construction path: given the provider definition and the key
    /// that is set, resolve the model (`TOTAL_RECALL_LLM_MODEL` >
    /// `model_env` > `default_model`) and build the client.
    pub fn from_key(def: &'static ProviderDef, api_key: String) -> Result<Self> {
        if api_key.trim().is_empty() {
            return Err(anyhow!(
                "{} is not set or empty — set it in the env, an export in the shell, or a .env file at or above the working directory",
                def.key_env
            ));
        }
        Ok(Self {
            vendor: def.name,
            model: model_override(def).unwrap_or_else(|| def.default_model.to_string()),
            api_url: def.api_url.to_string(),
            api_key,
            reasoning_effort: def.reasoning_effort,
        })
    }

    /// Test hook: point a provider at a mock endpoint and an explicit model.
    pub fn with_endpoint(
        def: &'static ProviderDef,
        api_key: String,
        model: String,
        api_url: String,
    ) -> Self {
        Self {
            vendor: def.name,
            model,
            api_url,
            api_key,
            reasoning_effort: def.reasoning_effort,
        }
    }

    async fn send_chat_once(&self, system: &str, user: &str, max_tokens: u32) -> Result<ChatOnce> {
        let vendor = self.vendor;
        let system = redact_secrets(system);
        let user = redact_secrets(user);
        let request = ChatRequest {
            model: self.model.clone(),
            messages: vec![
                ChatMessage {
                    role: "system".to_string(),
                    content: system,
                },
                ChatMessage {
                    role: "user".to_string(),
                    content: user,
                },
            ],
            temperature: 0.1,
            max_tokens,
            reasoning_effort: self.reasoning_effort.map(str::to_string),
        };
        let client = reqwest::Client::new();
        let started = std::time::Instant::now();
        let mut retries_429 = 0usize;
        let mut retries_5xx = 0usize;
        loop {
            let resp = client
                .post(&self.api_url)
                .header("Authorization", format!("Bearer {}", self.api_key))
                .header("Content-Type", "application/json")
                .json(&request)
                .timeout(REQUEST_TIMEOUT)
                .send()
                .await?;
            let status = resp.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                if retries_429 >= MAX_429_RETRIES {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(anyhow!(
                        "{vendor} rate limit: still 429 Too Many Requests after {MAX_429_RETRIES} retries: {body}"
                    ));
                }
                retries_429 += 1;
                let fallback = Duration::from_secs(1 << (retries_429 - 1));
                let delay = retry_after_or(resp.headers(), fallback);
                tracing::warn!(
                    "{vendor} 429 (retry {retries_429}/{MAX_429_RETRIES}); backing off {delay:?}"
                );
                tokio::time::sleep(delay).await;
                continue;
            }
            if status.is_server_error() {
                if retries_5xx >= MAX_5XX_RETRIES {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(anyhow!(
                        "{vendor} API error {status} after {MAX_5XX_RETRIES} retries: {body}"
                    ));
                }
                retries_5xx += 1;
                tracing::warn!(
                    "{vendor} 5xx {status} (retry {retries_5xx}/{MAX_5XX_RETRIES}); retrying in {RETRY_5XX_DELAY:?}"
                );
                tokio::time::sleep(RETRY_5XX_DELAY).await;
                continue;
            }
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(anyhow!("{vendor} API error {status}: {body}"));
            }
            let chat_response: ChatResponse = resp.json().await?;
            let choice = chat_response
                .choices
                .into_iter()
                .next()
                .ok_or_else(|| anyhow!("{vendor} returned no choices"))?;
            let finish_reason = choice.finish_reason;
            let text = match choice.message.content {
                Some(content) => content,
                None => {
                    return Err(anyhow!(
                        "{vendor} returned no content (finish_reason: {}; a reasoning model can consume the completion budget before any content is produced — raise max_tokens)",
                        finish_reason.as_deref().unwrap_or("unknown")
                    ));
                }
            };
            return Ok(ChatOnce {
                text,
                elapsed_s: started.elapsed().as_secs_f64(),
                usage: chat_response.usage,
                finish_reason,
            });
        }
    }

    async fn send_batch_pairs(&self, calls: Vec<(String, String)>) -> Result<Vec<String>> {
        for (i, (_, prompt)) in calls.iter().enumerate() {
            self.check_input_cap(prompt)
                .map_err(|e| anyhow!("batch prompt index {i}: {e:#}"))?;
        }
        let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENCY));
        let this = Arc::new(ClientSnapshot::from(self));
        let mut handles = Vec::with_capacity(calls.len());
        for (i, (system, prompt)) in calls.into_iter().enumerate() {
            let this = this.clone();
            let semaphore = semaphore.clone();
            handles.push(tokio::spawn(async move {
                let _permit = semaphore.acquire_owned().await.expect("semaphore open");
                (i, this.0.send_guarded(&system, &prompt).await)
            }));
        }
        let mut results = Vec::with_capacity(handles.len());
        for handle in handles {
            let (i, outcome) = handle
                .await
                .map_err(|e| anyhow!("batch prompt task panicked: {e}"))?;
            let text = outcome.map_err(|e| anyhow!("batch prompt index {i} failed: {e:#}"))?;
            results.push(text);
        }
        Ok(results)
    }

    fn check_input_cap(&self, prompt: &str) -> Result<()> {
        let estimated = estimate_tokens(prompt);
        if estimated > MAX_INPUT_TOKENS_PER_CALL {
            return Err(anyhow!(
                "prompt too large: ~{estimated} estimated tokens exceeds the per-call cap of {MAX_INPUT_TOKENS_PER_CALL} tokens (~4 chars/token); never truncates — split the input"
            ));
        }
        Ok(())
    }

    /// Shared guarded request path: redaction, input-cap check, then a retry
    /// loop over 429 and 5xx. Redaction is the backstop that makes the
    /// no-secrets-on-the-wire guarantee a property of the process.
    async fn send_guarded(&self, system_prompt: &str, user_prompt: &str) -> Result<String> {
        let vendor = self.vendor;
        let system_prompt = redact_secrets(system_prompt);
        let user_prompt = redact_secrets(user_prompt);
        self.check_input_cap(&user_prompt)?;
        let request = ChatRequest {
            model: self.model.clone(),
            messages: vec![
                ChatMessage {
                    role: "system".to_string(),
                    content: system_prompt,
                },
                ChatMessage {
                    role: "user".to_string(),
                    content: user_prompt,
                },
            ],
            temperature: 0.1,
            max_tokens: 32000,
            reasoning_effort: self.reasoning_effort.map(str::to_string),
        };
        let client = reqwest::Client::new();
        let mut retries_429 = 0usize;
        let mut retries_5xx = 0usize;
        loop {
            let resp = client
                .post(&self.api_url)
                .header("Authorization", format!("Bearer {}", self.api_key))
                .header("Content-Type", "application/json")
                .json(&request)
                .timeout(REQUEST_TIMEOUT)
                .send()
                .await?;
            let status = resp.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                if retries_429 >= MAX_429_RETRIES {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(anyhow!(
                        "{vendor} rate limit: still 429 Too Many Requests after {MAX_429_RETRIES} retries: {body}"
                    ));
                }
                retries_429 += 1;
                let fallback = Duration::from_secs(1 << (retries_429 - 1));
                let delay = retry_after_or(resp.headers(), fallback);
                tracing::warn!(
                    "{vendor} 429 (retry {retries_429}/{MAX_429_RETRIES}); backing off {delay:?}"
                );
                tokio::time::sleep(delay).await;
                continue;
            }
            if status.is_server_error() {
                if retries_5xx >= MAX_5XX_RETRIES {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(anyhow!(
                        "{vendor} API error {status} after {MAX_5XX_RETRIES} retries: {body}"
                    ));
                }
                retries_5xx += 1;
                tracing::warn!(
                    "{vendor} 5xx {status} (retry {retries_5xx}/{MAX_5XX_RETRIES}); retrying in {RETRY_5XX_DELAY:?}"
                );
                tokio::time::sleep(RETRY_5XX_DELAY).await;
                continue;
            }
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(anyhow!("{vendor} API error {status}: {body}"));
            }
            let chat_response: ChatResponse = resp.json().await?;
            let choice = chat_response
                .choices
                .into_iter()
                .next()
                .ok_or_else(|| anyhow!("{vendor} returned no choices"))?;
            let finish_reason = choice.finish_reason.as_deref().unwrap_or("unknown");
            match choice.message.content {
                Some(content) => return Ok(content),
                None => {
                    return Err(anyhow!(
                        "{vendor} returned no content (finish_reason: {finish_reason}; a reasoning model can consume the completion budget before any content is produced — raise max_tokens)"
                    ));
                }
            }
        }
    }
}

/// Owned snapshot of a [`Client`] so batch tasks can share it across spawns.
struct ClientSnapshot(Client);

impl ClientSnapshot {
    fn from(c: &Client) -> Self {
        // Client is cheap and immutable; clone field-by-field via a fresh
        // construction is unnecessary — Client is not Clone because it holds
        // only plain data, so derive-less clone is done manually here.
        ClientSnapshot(Client {
            vendor: c.vendor,
            model: c.model.clone(),
            api_url: c.api_url.clone(),
            api_key: c.api_key.clone(),
            reasoning_effort: c.reasoning_effort,
        })
    }
}

// --- The one impl ---

impl ChatModel for Client {
    fn vendor(&self) -> &'static str {
        self.vendor
    }
    fn model(&self) -> &str {
        &self.model
    }
    fn chat_once<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
        max_tokens: u32,
    ) -> ChatFut<'a, ChatOnce> {
        Box::pin(async move { self.send_chat_once(system, user, max_tokens).await })
    }
    fn compact<'a>(&'a self, system: &'a str, user: &'a str) -> ChatFut<'a, String> {
        Box::pin(async move { self.send_guarded(system, user).await })
    }
    fn compact_batch_pairs<'a>(&'a self, calls: Vec<(String, String)>) -> ChatFut<'a, Vec<String>> {
        Box::pin(async move { self.send_batch_pairs(calls).await })
    }
}

/// Pure model resolution: the global override wins over the provider's own
/// variable, which wins over the table default. A blank value is unset and
/// falls through to the next level.
fn resolve_model(global: Option<&str>, vendor_specific: Option<&str>, default: &str) -> String {
    [global, vendor_specific]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|m| !m.is_empty())
        .unwrap_or(default)
        .to_string()
}

/// The model to send, when the environment sets one for this provider:
/// `TOTAL_RECALL_LLM_MODEL`, or the provider's own `model_env` variable. Lets
/// the catalogue be tried (`llama-3.3-70b-versatile`, `openai/gpt-oss-120b`,
/// `qwen/qwen3-32b`) without a rebuild. A blank value is unset.
pub fn model_override(def: &ProviderDef) -> Option<String> {
    load_dotenv();
    let global = std::env::var("TOTAL_RECALL_LLM_MODEL").ok();
    let vendor_specific = std::env::var(def.model_env).ok();
    let resolved = resolve_model(
        global.as_deref(),
        vendor_specific.as_deref(),
        def.default_model,
    );
    (resolved != def.default_model).then_some(resolved)
}

// --- Selection: env-based, zero preference ---

/// Pure provider selection, unit-tested without touching the environment.
///
/// `preferred` (an explicit provider name) wins. Otherwise the first
/// configured key wins, in [`PROVIDERS`] order. `keys` holds the value of
/// each provider's key variable in table order (`None` = not set); a blank
/// value is not a configured key. With no key at all the error names every
/// key variable and the three setup places.
pub fn pick_vendor(
    preferred: Option<&str>,
    keys: &[Option<&str>],
) -> Result<&'static ProviderDef, String> {
    if let Some(p) = preferred {
        return provider_def(p).ok_or_else(|| unknown_provider_error(p));
    }
    let has = |k: Option<&str>| k.is_some_and(|k| !k.trim().is_empty());
    for (def, key) in PROVIDERS.iter().zip(keys) {
        if has(*key) {
            return Ok(def);
        }
    }
    Err(no_keys_error())
}

/// The unknown-provider error: name the offender and every provider in the
/// table.
fn unknown_provider_error(name: &str) -> String {
    format!(
        "unknown LLM provider `{name}`. Known vendors: {}",
        PROVIDERS
            .iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Join as "a", "a or b", "a, b or c".
fn or_list(items: Vec<String>) -> String {
    match items.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {}", rest.join(", "), last),
    }
}

/// No key variable is set for any provider: name every key variable and the
/// three setup places.
fn no_keys_error() -> String {
    format!(
        "no LLM API key configured. Set {} in one of three places: (1) the MCP client config's environment block; (2) an export in the shell; (3) a .env file at or above the working directory. Pass the provider explicitly (CLI --provider / MCP provider argument) to choose.",
        or_list(
            PROVIDERS
                .iter()
                .map(|p| format!("{} ({})", p.key_env, p.name))
                .collect()
        )
    )
}

/// The default provider given the current environment: whichever provider's
/// key is set first in table order, falling back to the first provider's
/// name for error text.
pub fn default_provider() -> &'static str {
    load_dotenv();
    let keys = env_keys();
    let key_refs: Vec<Option<&str>> = keys.iter().map(Option::as_deref).collect();
    pick_vendor(None, &key_refs)
        .map(|d| d.name)
        .unwrap_or(PROVIDERS[0].name)
}

/// Every provider's key variable read from the environment, in table order.
fn env_keys() -> Vec<Option<String>> {
    PROVIDERS
        .iter()
        .map(|p| std::env::var(p.key_env).ok())
        .collect()
}

/// Build the chat model for `preferred` (or the env-selected default).
/// This is the single construction point for the CLI and the MCP server.
pub fn from_env(preferred: Option<&str>) -> Result<Box<dyn ChatModel>> {
    load_dotenv();
    let keys = env_keys();
    let key_refs: Vec<Option<&str>> = keys.iter().map(Option::as_deref).collect();
    let def = pick_vendor(preferred, &key_refs).map_err(|e| anyhow!(e))?;
    let api_key = std::env::var(def.key_env).ok().unwrap_or_default();
    Ok(Box::new(Client::from_key(def, api_key)?))
}

/// Back-compat seam name used by the CLI/MCP: same as [`from_env`].
pub fn provider_for(name: Option<&str>) -> Result<Box<dyn ChatModel>> {
    from_env(name)
}

/// The key guard: resolve the provider (explicit or env-selected) and require
/// its key to be present and non-empty, before any provider is constructed.
pub fn check_provider_key(provider: Option<&str>) -> Result<(), String> {
    load_dotenv();
    match provider {
        // An explicit provider: that provider's key is the one required.
        Some(p) => {
            let def = provider_def(p).ok_or_else(|| unknown_provider_error(p))?;
            key_state(def, std::env::var(def.key_env).ok())
        }
        // No provider: prefer whose key variable is PRESENT, even a blank
        // one, so a whitespace key is reported as EMPTY for the provider it
        // was meant for rather than as "no key anywhere".
        None => match PROVIDERS.iter().find(|d| std::env::var(d.key_env).is_ok()) {
            Some(def) => key_state(def, std::env::var(def.key_env).ok()),
            None => Err(no_key_error()),
        },
    }
}

/// One provider's key state. An EMPTY value is the same as missing, and the
/// error says which of the two it is (#143).
fn key_state(def: &ProviderDef, key: Option<String>) -> Result<(), String> {
    match key {
        Some(k) if !k.trim().is_empty() => Ok(()),
        Some(_) => Err(missing_key_error(def.key_env, "set but EMPTY")),
        None => Err(missing_key_error(def.key_env, "not set")),
    }
}

/// The three-setup-places check for one provider's key.
fn missing_key_error(env_var: &str, state: &str) -> String {
    format!(
        "{env_var} is {state}. Set it in one of three places, then retry: \
(1) the MCP client config's mcp environment block — see docs/src/mcp-setup.md; \
(2) export {env_var}=… in the shell (zshenv) — for the CLI; \
(3) a .env file at or above the working directory. \
Use `chat` (CLI: `chat`) to verify."
    )
}

/// No key variable is set for any provider: name every one, and the places.
fn no_key_error() -> String {
    format!(
        "No LLM API key configured. Set one in the MCP client config's environment block, {} in the shell, or a .env file at or above the working directory. Pass the provider explicitly (CLI --provider / MCP provider) to choose. Use `chat` to verify.",
        or_list(
            PROVIDERS
                .iter()
                .map(|p| format!("export {}=… ({})", p.key_env, p.name))
                .collect()
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groq_def() -> &'static ProviderDef {
        provider_def("groq").expect("groq is in PROVIDERS")
    }

    fn mistral_def() -> &'static ProviderDef {
        provider_def("mistral").expect("mistral is in PROVIDERS")
    }

    fn ollama_def() -> &'static ProviderDef {
        provider_def("ollama").expect("ollama is in PROVIDERS")
    }

    #[test]
    fn pick_vendor_explicit_wins() {
        let got = pick_vendor(Some("mistral"), &[Some("k1"), None]).unwrap();
        assert_eq!(got, mistral_def());
        let got = pick_vendor(Some("groq"), &[None, Some("k2")]).unwrap();
        assert_eq!(got, groq_def());
    }

    #[test]
    fn pick_vendor_unknown_is_refused() {
        let e = pick_vendor(Some("bogus"), &[Some("k"), Some("k"), Some("k")]).unwrap_err();
        assert!(e.contains("bogus"), "{e}");
        assert!(
            e.contains("groq") && e.contains("mistral") && e.contains("ollama"),
            "{e}"
        );
    }

    #[test]
    fn pick_vendor_env_fallback_order() {
        // Only mistral's key is set -> mistral.
        let got = pick_vendor(None, &[None, Some("k"), None]).unwrap();
        assert_eq!(got, mistral_def());
        // Only groq's key is set -> groq.
        let got = pick_vendor(None, &[Some("k"), None, None]).unwrap();
        assert_eq!(got, groq_def());
        // Both -> groq first (documented precedence).
        let got = pick_vendor(None, &[Some("k1"), Some("k2"), None]).unwrap();
        assert_eq!(got, groq_def());
        // Only ollama's key is set -> ollama.
        let got = pick_vendor(None, &[None, None, Some("k")]).unwrap();
        assert_eq!(got, ollama_def());
        // All three -> groq first (table order is the precedence).
        let got = pick_vendor(None, &[Some("k1"), Some("k2"), Some("k3")]).unwrap();
        assert_eq!(got, groq_def());
        // Empty strings are not keys.
        assert!(pick_vendor(None, &[Some("  "), Some(""), Some(" ")]).is_err());
    }

    #[test]
    fn pick_vendor_no_keys_names_both_env_vars() {
        let e = pick_vendor(None, &[]).unwrap_err();
        assert!(e.contains("GROQ_API_KEY"), "{e}");
        assert!(e.contains("MISTRAL_API_KEY"), "{e}");
        assert!(e.contains("OLLAMA_API_KEY"), "{e}");
    }

    #[test]
    fn ollama_row_serves_mimo_with_an_ollama_model_override() {
        let def = ollama_def();
        assert_eq!(def.key_env, "OLLAMA_API_KEY");
        assert_eq!(def.model_env, "OLLAMA_MODEL");
        assert_eq!(def.api_url, "https://ollama.com/v1/chat/completions");
        assert_eq!(def.default_model, "mimo-v2.6-flash");
        assert_eq!(def.reasoning_effort, None);
        // Table order is the selection precedence: ollama is appended last.
        assert_eq!(PROVIDERS[PROVIDERS.len() - 1].name, "ollama");
    }

    #[test]
    fn impls_report_their_identity() {
        let m = Client::with_endpoint(
            groq_def(),
            "k".into(),
            "openai/gpt-oss-20b".into(),
            "http://x".into(),
        );
        assert_eq!(m.vendor(), "groq");
        assert_eq!(m.model(), "openai/gpt-oss-20b");
        let s = Client::with_endpoint(
            mistral_def(),
            "k".into(),
            "mistral-small-latest".into(),
            "http://x".into(),
        );
        assert_eq!(s.vendor(), "mistral");
        assert_eq!(s.model(), "mistral-small-latest");
    }

    #[test]
    fn reasoning_effort_differs_per_impl() {
        let m = Client::with_endpoint(groq_def(), "k".into(), "m".into(), "http://x".into());
        let s = Client::with_endpoint(mistral_def(), "k".into(), "m".into(), "http://x".into());
        assert_eq!(m.reasoning_effort, Some("low"));
        assert_eq!(s.reasoning_effort, None);
    }

    #[test]
    fn empty_key_is_refused() {
        assert!(Client::from_key(groq_def(), "  ".into()).is_err());
        assert!(Client::from_key(mistral_def(), "".into()).is_err());
    }

    // --- Groq, exercised standalone (no MCP, no CLI, no network) ---

    #[test]
    fn groq_is_a_known_vendor_and_the_default_one() {
        assert!(KNOWN_VENDORS.contains(&"groq"));
        // Groq leads the precedence list: the default when its key is set.
        assert_eq!(PROVIDERS[0].name, "groq");
        assert_eq!(PROVIDERS[0].key_env, "GROQ_API_KEY");
    }

    #[test]
    fn groq_from_key_builds_the_documented_endpoint_and_default_model() {
        let def = groq_def();
        let g = Client::from_key(def, "gsk_test".into()).expect("key accepted");
        assert_eq!(g.vendor(), "groq");
        // Default model is the fast catalogue entry, unless overridden.
        let expected = model_override(def).unwrap_or_else(|| def.default_model.to_string());
        assert_eq!(g.model(), expected);
        assert_eq!(
            def.api_url,
            "https://api.groq.com/openai/v1/chat/completions"
        );
        assert_eq!(def.default_model, "openai/gpt-oss-20b");
        // gpt-oss reasons: the low effort hint is sent.
        assert_eq!(g.reasoning_effort, Some("low"));
    }

    #[test]
    fn groq_refuses_an_empty_key_by_naming_groq_api_key() {
        let e = match Client::from_key(groq_def(), "   ".into()) {
            Ok(_) => panic!("an empty key must be refused"),
            Err(e) => e.to_string(),
        };
        assert!(e.contains("GROQ_API_KEY"), "{e}");
        assert!(!e.contains("INCEPTION"), "no stale vendor name: {e}");
    }

    #[test]
    fn groq_errors_are_labelled_groq_not_mercury() {
        let g = Client::with_endpoint(
            groq_def(),
            "k".into(),
            "m".into(),
            "http://127.0.0.1:1/x".into(),
        );
        assert_eq!(g.vendor(), "groq");
        assert_eq!(g.model(), "m");
    }

    #[test]
    fn a_model_override_replaces_the_default() {
        // The override reader is pure over the environment; assert the
        // precedence rule it implements without mutating the process env.
        let def = groq_def();
        assert_eq!(
            resolve_model(None, None, def.default_model),
            def.default_model
        );
        assert_eq!(
            resolve_model(Some("llama-3.3-70b-versatile"), None, def.default_model),
            "llama-3.3-70b-versatile"
        );
        // The dedicated name wins over the vendor-specific one.
        assert_eq!(
            resolve_model(
                Some("openai/gpt-oss-120b"),
                Some("qwen/qwen3-32b"),
                def.default_model
            ),
            "openai/gpt-oss-120b"
        );
        assert_eq!(
            resolve_model(Some("  "), None, def.default_model),
            def.default_model
        );
    }

    // --- One table, one override path (GH #167) ---

    #[test]
    fn model_override_precedence_per_provider() {
        for def in PROVIDERS {
            // Nothing set: the provider's default model.
            assert_eq!(
                resolve_model(None, None, def.default_model),
                def.default_model
            );
            // The provider's own variable beats the default.
            let got = resolve_model(None, Some("per-vendor-model"), def.default_model);
            assert_eq!(got, "per-vendor-model");
            // The global variable beats the provider's own.
            let got = resolve_model(Some("global"), Some("per-vendor-model"), def.default_model);
            assert_eq!(got, "global");
            // A blank value is unset and falls through to the next level.
            let got = resolve_model(Some("  "), None, def.default_model);
            assert_eq!(got, def.default_model);
            let got = resolve_model(None, Some(""), def.default_model);
            assert_eq!(got, def.default_model);
            let got = resolve_model(Some(""), Some("per-vendor-model"), def.default_model);
            assert_eq!(got, "per-vendor-model");
        }
        // GH #167: mistral resolves through the same path via MISTRAL_MODEL.
        assert_eq!(mistral_def().model_env, "MISTRAL_MODEL");
    }

    #[test]
    fn provider_table_invariants() {
        for (i, def) in PROVIDERS.iter().enumerate() {
            assert!(!def.name.is_empty(), "provider {i} has no name");
            assert!(!def.key_env.is_empty(), "{} has no key_env", def.name);
            assert!(!def.model_env.is_empty(), "{} has no model_env", def.name);
            assert!(!def.api_url.is_empty(), "{} has no api_url", def.name);
            assert!(
                !def.default_model.is_empty(),
                "{} has no default_model",
                def.name
            );
            for other in &PROVIDERS[i + 1..] {
                assert_ne!(def.name, other.name, "duplicate provider name");
                assert_ne!(def.key_env, other.key_env, "duplicate key_env");
                assert_ne!(def.model_env, other.model_env, "duplicate model_env");
            }
        }
        // The vendor name lists are read-outs of the table, in table order.
        let names: Vec<&str> = PROVIDERS.iter().map(|d| d.name).collect();
        assert_eq!(KNOWN_VENDORS, names.as_slice());
        assert_eq!(VENDORS, KNOWN_VENDORS);
    }

    #[test]
    fn errors_name_the_right_key_env_var_per_provider() {
        for def in PROVIDERS {
            // The empty-key constructor error names this provider's key var.
            let e = match Client::from_key(def, "   ".into()) {
                Ok(_) => panic!("an empty key must be refused"),
                Err(e) => e.to_string(),
            };
            assert!(e.contains(def.key_env), "{e}");
            // The key-guard errors name it too, and say which state it is in.
            let not_set = key_state(def, None).unwrap_err();
            assert!(not_set.contains(def.key_env), "{not_set}");
            assert!(not_set.contains("not set"), "{not_set}");
            let empty = key_state(def, Some("  ".to_string())).unwrap_err();
            assert!(empty.contains(def.key_env), "{empty}");
            assert!(empty.contains("set but EMPTY"), "{empty}");
        }
    }

    #[test]
    fn token_estimate_and_retry_after() {
        assert_eq!(estimate_tokens("1234"), 1);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "3".parse().unwrap());
        assert_eq!(
            retry_after_or(&headers, Duration::from_secs(9)),
            Duration::from_secs(3)
        );
        assert_eq!(
            retry_after_or(&headers, Duration::from_secs(60)),
            Duration::from_secs(3)
        );
        let empty = reqwest::header::HeaderMap::new();
        assert_eq!(retry_after_or(&empty, Duration::from_secs(60)), MAX_BACKOFF);
    }
}
