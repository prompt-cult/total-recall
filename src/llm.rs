//! One trait for every OpenAI-compatible chat model.
//!
//! The app never branches on a vendor. It holds a `Box<dyn ChatModel>` and
//! speaks to it the same way regardless of who is behind it. The only
//! per-vendor differences — endpoint, model id, API key env var, and whether
//! the model reasons (`reasoning_effort`) — live inside each impl, not in a
//! caller-side `if vendor == ...`.
//!
//! Selection is by environment, zero preference: [`from_env`] uses the
//! explicitly requested provider when given, otherwise whichever vendor's key
//! is configured (`GROQ_API_KEY` first, then `MISTRAL_API_KEY`). A user
//! signs up to a new provider by adding one impl and one env var read, not by
//! touching the call sites.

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

// --- Vendors ---

pub const VENDOR_GROQ: &str = "groq";
pub const VENDOR_MISTRAL: &str = "mistral";
/// Every vendor this build knows about.
pub const KNOWN_VENDORS: &[&str] = &[VENDOR_GROQ, VENDOR_MISTRAL];
/// The vendors compiled into this build — all of them; selection is by env key.
pub const VENDORS: &[&str] = KNOWN_VENDORS;

const GROQ_API_URL: &str = "https://api.groq.com/openai/v1/chat/completions";
const GROQ_MODEL: &str = "openai/gpt-oss-20b";
const MISTRAL_API_URL: &str = "https://api.mistral.ai/v1/chat/completions";
const MISTRAL_MODEL: &str = "mistral-small-latest";

#[cfg(any(feature = "groq", feature = "mistral"))]
fn load_dotenv() {
    let _ = dotenvy::dotenv();
}
#[cfg(not(any(feature = "groq", feature = "mistral")))]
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

/// Everything a vendor-specific impl needs to speak OpenAI chat completions.
/// The impls are thin wrappers over this; all retry/redaction/cap logic
/// lives here exactly once.
struct Client {
    vendor: &'static str,
    model: String,
    api_url: String,
    api_key: String,
    /// `Some("low")` for reasoning models (Groq gpt-oss), `None` otherwise.
    reasoning_effort: Option<&'static str>,
}

impl Client {
    async fn chat_once(&self, system: &str, user: &str, max_tokens: u32) -> Result<ChatOnce> {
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

    async fn compact(&self, system_prompt: &str, user_prompt: &str) -> Result<String> {
        self.send_guarded(system_prompt, user_prompt).await
    }

    async fn compact_batch_pairs(&self, calls: Vec<(String, String)>) -> Result<Vec<String>> {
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

// --- The two impls ---

macro_rules! impl_chat_model {
    ($t:ty, $vendor:expr) => {
        impl ChatModel for $t {
            fn vendor(&self) -> &'static str {
                $vendor
            }
            fn model(&self) -> &str {
                &self.client.model
            }
            fn chat_once<'a>(
                &'a self,
                system: &'a str,
                user: &'a str,
                max_tokens: u32,
            ) -> ChatFut<'a, ChatOnce> {
                Box::pin(async move { self.client.chat_once(system, user, max_tokens).await })
            }
            fn compact<'a>(&'a self, system: &'a str, user: &'a str) -> ChatFut<'a, String> {
                Box::pin(async move { self.client.compact(system, user).await })
            }
            fn compact_batch_pairs<'a>(
                &'a self,
                calls: Vec<(String, String)>,
            ) -> ChatFut<'a, Vec<String>> {
                Box::pin(async move { self.client.compact_batch_pairs(calls).await })
            }
        }
    };
}

/// Groq — an OpenAI-compatible endpoint running `openai/gpt-oss` (a reasoning
/// model, so it sends `reasoning_effort`).
pub struct GroqChat {
    client: Client,
}

impl GroqChat {
    pub fn from_key(api_key: String) -> Result<Self> {
        if api_key.trim().is_empty() {
            return Err(anyhow!(
                "GROQ_API_KEY is not set or empty — set it in the env, an export in the shell, or a .env file at or above the working directory"
            ));
        }
        Ok(Self {
            client: Client {
                vendor: VENDOR_GROQ,
                model: model_override().unwrap_or_else(|| GROQ_MODEL.to_string()),
                api_url: GROQ_API_URL.to_string(),
                api_key,
                reasoning_effort: Some("low"),
            },
        })
    }
    /// Test hook: point at a mock endpoint.
    pub fn with_endpoint(api_key: String, model: String, api_url: String) -> Self {
        Self {
            client: Client {
                vendor: VENDOR_GROQ,
                model,
                api_url,
                api_key,
                reasoning_effort: Some("low"),
            },
        }
    }
}

impl_chat_model!(GroqChat, VENDOR_GROQ);

/// The env var that carries each vendor's key, in the selection-precedence
/// order [`pick_vendor`] implements. Single source of truth for the env names.
pub const KEY_ENV: &[(&str, &str)] = &[
    (VENDOR_GROQ, "GROQ_API_KEY"),
    (VENDOR_MISTRAL, "MISTRAL_API_KEY"),
];

/// The key variable for `vendor`, if this build knows it.
pub fn key_env_var(vendor: &str) -> Option<&'static str> {
    KEY_ENV
        .iter()
        .find(|(v, _)| *v == vendor)
        .map(|(_, var)| *var)
}

/// Pure model resolution: an explicit override wins over the vendor-specific
/// variable, which wins over the built-in default. A blank value is "unset".
fn resolve_model(preferred: Option<&str>, vendor_specific: Option<&str>) -> String {
    preferred
        .or(vendor_specific)
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(GROQ_MODEL)
        .to_string()
}

/// The model to send, when the caller has set one from the environment. Lets
/// the catalogue be tried (`llama-3.3-70b-versatile`, `openai/gpt-oss-120b`,
/// `qwen/qwen3-32b`) without a rebuild. An empty value is "unset".
pub fn model_override() -> Option<String> {
    load_dotenv();
    let preferred = std::env::var("TOTAL_RECALL_LLM_MODEL").ok();
    let vendor_specific = std::env::var("GROQ_MODEL").ok();
    let resolved = resolve_model(preferred.as_deref(), vendor_specific.as_deref());
    (resolved != GROQ_MODEL).then_some(resolved)
}

/// Mistral — an OpenAI-compatible endpoint with no reasoning effort field.
pub struct MistralChat {
    client: Client,
}

impl MistralChat {
    pub fn from_key(api_key: String) -> Result<Self> {
        if api_key.trim().is_empty() {
            return Err(anyhow!(
                "MISTRAL_API_KEY is not set or empty — set it in the env, an export in the shell, or a .env file at or above the working directory"
            ));
        }
        Ok(Self {
            client: Client {
                vendor: VENDOR_MISTRAL,
                model: MISTRAL_MODEL.to_string(),
                api_url: MISTRAL_API_URL.to_string(),
                api_key,
                reasoning_effort: None,
            },
        })
    }
    /// Test hook: point at a mock endpoint.
    pub fn with_endpoint(api_key: String, model: String, api_url: String) -> Self {
        Self {
            client: Client {
                vendor: VENDOR_MISTRAL,
                model,
                api_url,
                api_key,
                reasoning_effort: None,
            },
        }
    }
}

impl_chat_model!(MistralChat, VENDOR_MISTRAL);

// --- Selection: env-based, zero preference ---

/// Pure vendor selection, unit-tested without touching the environment.
///
/// `preferred` wins when given. Otherwise the first configured key wins:
/// `GROQ_API_KEY` (groq) before `MISTRAL_API_KEY` (mistral). With no
/// key at all the error names both env vars and the three setup places.
pub fn pick_vendor(
    preferred: Option<&str>,
    groq_key: Option<&str>,
    mistral_key: Option<&str>,
) -> Result<&'static str, String> {
    if let Some(p) = preferred {
        return match p {
            VENDOR_GROQ => Ok(VENDOR_GROQ),
            VENDOR_MISTRAL => Ok(VENDOR_MISTRAL),
            other => Err(format!(
                "unknown LLM provider `{other}`. Known vendors: {}",
                KNOWN_VENDORS.join(", ")
            )),
        };
    }
    let has = |k: Option<&str>| k.is_some_and(|k| !k.trim().is_empty());
    if has(groq_key) {
        return Ok(VENDOR_GROQ);
    }
    if has(mistral_key) {
        return Ok(VENDOR_MISTRAL);
    }
    Err(
        "no LLM API key configured. Set GROQ_API_KEY (groq) or MISTRAL_API_KEY \
(mistral) in one of three places: (1) the MCP client config's environment block; \
(2) an export in the shell; (3) a .env file at or above the working directory. \
Pass the provider explicitly (CLI --provider / MCP provider argument) to choose."
            .to_string(),
    )
}

/// The default provider given the current environment: whichever vendor's
/// key is set (groq first), falling back to groq's name for error text.
pub fn default_provider() -> &'static str {
    load_dotenv();
    let inc = std::env::var("GROQ_API_KEY").ok();
    let mis = std::env::var("MISTRAL_API_KEY").ok();
    pick_vendor(None, inc.as_deref(), mis.as_deref()).unwrap_or(VENDOR_GROQ)
}

/// Build the chat model for `preferred` (or the env-selected default).
/// This is the single construction point for the CLI and the MCP server.
pub fn from_env(preferred: Option<&str>) -> Result<Box<dyn ChatModel>> {
    load_dotenv();
    let inc = std::env::var("GROQ_API_KEY").ok();
    let mis = std::env::var("MISTRAL_API_KEY").ok();
    match pick_vendor(preferred, inc.as_deref(), mis.as_deref()).map_err(|e| anyhow!(e))? {
        VENDOR_GROQ => Ok(Box::new(GroqChat::from_key(inc.unwrap_or_default())?)),
        VENDOR_MISTRAL => Ok(Box::new(MistralChat::from_key(mis.unwrap_or_default())?)),
        other => Err(anyhow!("unknown LLM provider `{other}`")),
    }
}

/// Back-compat seam name used by the CLI/MCP: same as [`from_env`].
pub fn provider_for(name: Option<&str>) -> Result<Box<dyn ChatModel>> {
    from_env(name)
}

/// The key guard: resolve the vendor (explicit or env-selected) and require
/// its key to be present and non-empty, before any provider is constructed.
pub fn check_provider_key(provider: Option<&str>) -> Result<(), String> {
    load_dotenv();
    let inc = std::env::var("GROQ_API_KEY").ok();
    let mis = std::env::var("MISTRAL_API_KEY").ok();
    match provider {
        // An explicit provider: that vendor's key is the one required.
        Some(p) => {
            let vendor = pick_vendor(Some(p), inc.as_deref(), mis.as_deref())?;
            key_state(vendor, if vendor == VENDOR_GROQ { inc } else { mis })
        }
        // No provider: prefer whichever key variable is PRESENT, even a blank
        // one, so a whitespace key is reported as EMPTY for the vendor it was
        // meant for rather than as "no key anywhere".
        None => {
            if inc.is_some() {
                key_state(VENDOR_GROQ, inc)
            } else if mis.is_some() {
                key_state(VENDOR_MISTRAL, mis)
            } else {
                Err(no_key_error())
            }
        }
    }
}

/// One vendor's key state. An EMPTY value is the same as missing, and the
/// error says which of the two it is (#143).
fn key_state(vendor: &str, key: Option<String>) -> Result<(), String> {
    let env_var = key_env_var(vendor).unwrap_or("GROQ_API_KEY");
    match key {
        Some(k) if !k.trim().is_empty() => Ok(()),
        Some(_) => Err(missing_key_error(env_var, "set but EMPTY")),
        None => Err(missing_key_error(env_var, "not set")),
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

/// No key variable is set for any vendor: name both, and the three places.
fn no_key_error() -> String {
    "No LLM API key configured. Set one in the MCP client config's environment block, \
export GROQ_API_KEY=… (groq) or export MISTRAL_API_KEY=… (mistral) in the shell, \
or a .env file at or above the working directory. \
Pass the provider explicitly (CLI --provider / MCP provider) to choose. \
Use `chat` to verify."
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_vendor_explicit_wins() {
        assert_eq!(
            pick_vendor(Some("mistral"), Some("k1"), None).unwrap(),
            "mistral"
        );
        assert_eq!(pick_vendor(Some("groq"), None, Some("k2")).unwrap(), "groq");
    }

    #[test]
    fn pick_vendor_unknown_is_refused() {
        let e = pick_vendor(Some("bogus"), Some("k"), Some("k")).unwrap_err();
        assert!(e.contains("bogus"), "{e}");
        assert!(e.contains("groq") && e.contains("mistral"), "{e}");
    }

    #[test]
    fn pick_vendor_env_fallback_order() {
        // Only mistral key -> mistral.
        assert_eq!(pick_vendor(None, None, Some("k")).unwrap(), "mistral");
        // Only groq key -> groq.
        assert_eq!(pick_vendor(None, Some("k"), None).unwrap(), "groq");
        // Both -> groq first (documented precedence).
        assert_eq!(pick_vendor(None, Some("k1"), Some("k2")).unwrap(), "groq");
        // Empty strings are not keys.
        assert!(pick_vendor(None, Some("  "), Some("")).is_err());
    }

    #[test]
    fn pick_vendor_no_keys_names_both_env_vars() {
        let e = pick_vendor(None, None, None).unwrap_err();
        assert!(e.contains("GROQ_API_KEY"), "{e}");
        assert!(e.contains("MISTRAL_API_KEY"), "{e}");
    }

    #[test]
    fn impls_report_their_identity() {
        let m = GroqChat::with_endpoint("k".into(), "openai/gpt-oss-20b".into(), "http://x".into());
        assert_eq!(m.vendor(), "groq");
        assert_eq!(m.model(), "openai/gpt-oss-20b");
        let s = MistralChat::with_endpoint(
            "k".into(),
            "mistral-small-latest".into(),
            "http://x".into(),
        );
        assert_eq!(s.vendor(), "mistral");
        assert_eq!(s.model(), "mistral-small-latest");
    }

    #[test]
    fn reasoning_effort_differs_per_impl() {
        let m = GroqChat::with_endpoint("k".into(), "m".into(), "http://x".into());
        let s = MistralChat::with_endpoint("k".into(), "m".into(), "http://x".into());
        assert_eq!(m.client.reasoning_effort, Some("low"));
        assert_eq!(s.client.reasoning_effort, None);
    }

    #[test]
    fn empty_key_is_refused() {
        assert!(GroqChat::from_key("  ".into()).is_err());
        assert!(MistralChat::from_key("".into()).is_err());
    }

    // --- Groq, exercised standalone (no MCP, no CLI, no network) ---

    #[test]
    fn groq_is_a_known_vendor_and_the_default_one() {
        assert!(KNOWN_VENDORS.contains(&VENDOR_GROQ));
        assert_eq!(VENDOR_GROQ, "groq");
        // Groq leads the precedence list: the default when its key is set.
        assert_eq!(KEY_ENV[0], ("groq", "GROQ_API_KEY"));
    }

    #[test]
    fn groq_from_key_builds_the_documented_endpoint_and_default_model() {
        let g = GroqChat::from_key("gsk_test".into()).expect("key accepted");
        assert_eq!(g.vendor(), "groq");
        // Default model is the fast catalogue entry, unless overridden.
        let expected = model_override().unwrap_or_else(|| GROQ_MODEL.to_string());
        assert_eq!(g.model(), expected);
        assert_eq!(
            GROQ_API_URL,
            "https://api.groq.com/openai/v1/chat/completions"
        );
        assert_eq!(GROQ_MODEL, "openai/gpt-oss-20b");
        // gpt-oss reasons: the low effort hint is sent.
        assert_eq!(g.client.reasoning_effort, Some("low"));
    }

    #[test]
    fn groq_refuses_an_empty_key_by_naming_groq_api_key() {
        let e = match GroqChat::from_key("   ".into()) {
            Ok(_) => panic!("an empty key must be refused"),
            Err(e) => e.to_string(),
        };
        assert!(e.contains("GROQ_API_KEY"), "{e}");
        assert!(!e.contains("INCEPTION"), "no stale vendor name: {e}");
    }

    #[test]
    fn groq_errors_are_labelled_groq_not_mercury() {
        let g = GroqChat::with_endpoint("k".into(), "m".into(), "http://127.0.0.1:1/x".into());
        assert_eq!(g.vendor(), "groq");
        assert_eq!(g.model(), "m");
    }

    #[test]
    fn a_model_override_replaces_the_default() {
        // The override reader is pure over the environment; assert the
        // precedence rule it implements without mutating the process env.
        assert_eq!(resolve_model(None, None), GROQ_MODEL);
        assert_eq!(
            resolve_model(Some("llama-3.3-70b-versatile"), None),
            "llama-3.3-70b-versatile"
        );
        // The dedicated name wins over the vendor-specific one.
        assert_eq!(
            resolve_model(Some("openai/gpt-oss-120b"), Some("qwen/qwen3-32b")),
            "openai/gpt-oss-120b"
        );
        assert_eq!(resolve_model(Some("  "), None), GROQ_MODEL);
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
