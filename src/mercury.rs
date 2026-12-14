use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::redact::redact_secrets;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

#[cfg(feature = "mercury")]
const MERCURY_API_URL: &str = "https://api.inceptionlabs.ai/v1/chat/completions";
#[cfg(feature = "mercury")]
const MERCURY_MODEL: &str = "mercury-3";

#[cfg(feature = "mistral")]
const MISTRAL_API_URL: &str = "https://api.mistral.ai/v1/chat/completions";
#[cfg(feature = "mistral")]
const MISTRAL_MODEL: &str = "mistral-small-latest";

/// The LLM vendors compiled into this build. Empty in a vendor-free build
/// (`--no-default-features`); see [`provider_for`].
pub const VENDORS: &[&str] = &[
    #[cfg(feature = "mercury")]
    "mercury",
    #[cfg(feature = "mistral")]
    "mistral",
];

/// Every vendor name this crate knows about, whether or not it is compiled
/// into this build. Separates "you asked for a vendor that isn't in this
/// build" from "that is not a vendor at all".
pub const KNOWN_VENDORS: &[&str] = &["mercury", "mistral"];

/// The LLM providers compiled into this build, for error messages.
fn vendor_list() -> String {
    if VENDORS.is_empty() {
        "none".to_string()
    } else {
        VENDORS.join(", ")
    }
}

/// The error a vendor-free (or vendor-mismatched) build returns instead of
/// silently falling back to a different vendor. States what is missing, how to
/// get it, and that the current binary is otherwise fully functional.
pub fn vendor_not_compiled_error(requested: &str) -> String {
    format!(
        "LLM provider `{requested}` is not compiled into this build: it was built without the \
         `{requested}` cargo feature. Rebuild with `cargo build --release --features {requested}`, \
         or use the vendor-free build (`--no-default-features`) — it makes no LLM calls and needs \
         no API key, and every log-mining tool still works. Vendors compiled into this build: {}.",
        vendor_list()
    )
}

/// The error for a `--provider` value that is not a vendor name at all. Names
/// the valid values so the flag is self-documenting.
pub fn unknown_provider_error(requested: &str) -> String {
    format!(
        "unknown LLM provider `{requested}`. Known vendors: {}; compiled into this build: {}. \
         Select it with the MCP `provider` argument or the CLI `--provider` flag.",
        KNOWN_VENDORS.join(", "),
        vendor_list()
    )
}

/// Build the LLM provider for `name` (`None` = the default compiled-in vendor),
/// or fail descriptively when that vendor is not compiled into this build.
/// This is the single construction point for both the CLI and the MCP server,
/// so a vendor-free build fails the same way everywhere and never falls back
/// to a vendor the caller did not ask for.
pub fn provider_for(name: Option<&str>) -> Result<MercuryProvider> {
    let requested = name.unwrap_or(default_provider());
    if !KNOWN_VENDORS.contains(&requested) {
        return Err(anyhow!(unknown_provider_error(requested)));
    }
    match requested {
        #[cfg(feature = "mercury")]
        "mercury" => MercuryProvider::new(),
        #[cfg(feature = "mistral")]
        "mistral" => MercuryProvider::new_mistral(),
        _ => Err(anyhow!(vendor_not_compiled_error(requested))),
    }
}

/// The context budget the guards are sized against: 500K tokens — HALF of
/// Mercury 3's 1M context window, deliberately. Summarisation must be
/// lossless, so we keep headroom and send more of the session intact rather
/// than pruning harder.
///
/// The bytes→tokens formula used by the guard: ~4 chars/token (bytes ÷ 4),
/// the ratio Inception's own FAQ gives — safe as a guard given the headroom.
pub const CONTEXT_WINDOW_TOKENS: usize = 500_000;

/// Per-call input cap, in tokens (estimated at ~4 chars/token, the FAQ's own
/// ratio): 90% of [`CONTEXT_WINDOW_TOKENS`] — 450K of the 500K budget. The
/// remaining ~50K tokens are the model's room for the completion. Over-cap
/// prompts are rejected with an error naming the cap, never truncated —
/// prompt assembly already bounds prompts below this (tool results snipped
/// to 500 chars in `messages_to_text`), so the cap is an outer guard, not
/// the working size.
pub const MAX_INPUT_TOKENS_PER_CALL: usize = CONTEXT_WINDOW_TOKENS * 90 / 100;

/// Maximum in-flight requests. Benchmarked sweet spot from the ingestion
/// probe of 2026-09-15 (real rollout payloads of 5k/10k/20k tokens,
/// concurrency ramped 1→64, raw data in the gitignored local scratch file
/// `.tmp/mercury-bench/report.md`): ~10k-token prompts at concurrency 4
/// sustained ~22k input tok/s with p50 latency 1.9s and almost no 429s,
/// while concurrency ≥8 hits the 429 wall with no throughput gain. The
/// documented PAYG tier caps are 1,000 req/min, 1M input tok/min and 100k
/// output tok/min; the input-token/min cap is the binding limit (~1M
/// rolling).
pub const MAX_CONCURRENCY: usize = 4;

/// 429 responses are retried at most this many times before giving up.
pub const MAX_429_RETRIES: usize = 5;

/// 5xx responses are retried at most this many times before giving up.
pub const MAX_5XX_RETRIES: usize = 3;

/// Upper bound on a single backoff sleep.
pub const MAX_BACKOFF: Duration = Duration::from_secs(10);

/// Spacing between 5xx retries.
const RETRY_5XX_DELAY: Duration = Duration::from_secs(1);

/// Per-request timeout (unchanged from the pre-guardrail behaviour).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Rough token estimate at ~4 chars/token (ASCII-ish approx; fine for a
/// guard). This is the ratio Inception's own FAQ gives.
pub fn estimate_tokens(text: &str) -> usize {
    text.len() / 4
}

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
/// the token accounting and the API's `finish_reason`. The shape
/// `chat_with_summary_llm` returns as data — the response, the speed, the tokens.
#[derive(Debug, Clone)]
pub struct ChatOnce {
    pub text: String,
    pub elapsed_s: f64,
    pub usage: Option<Usage>,
    pub finish_reason: Option<String>,
}

/// The house key-guard error for `provider`'s key (`None` = the compiled-in
/// default). An EMPTY key string is the same as missing. This runs BEFORE any
/// provider construction, so the setup help is never buried under a mid-flow
/// API failure. Honest in every build: an unknown name fails as unknown, a
/// known-but-uncompiled vendor fails as a build error, and only a vendor that
/// is actually compiled in is asked for its key.
pub fn check_provider_key(provider: Option<&str>) -> Result<(), String> {
    let requested = provider.unwrap_or(default_provider());
    if !KNOWN_VENDORS.contains(&requested) {
        return Err(unknown_provider_error(requested));
    }
    #[cfg(feature = "mercury")]
    if requested == "mercury" {
        return key_state("INCEPTION_API_KEY");
    }
    #[cfg(feature = "mistral")]
    if requested == "mistral" {
        return key_state("MISTRAL_API_KEY");
    }
    Err(vendor_not_compiled_error(requested))
}

/// The three-setup-places check for one provider's key. Compiled out in a
/// vendor-free build, where there is no key to check.
#[cfg(any(feature = "mercury", feature = "mistral"))]
fn key_state(env_var: &str) -> Result<(), String> {
    let _ = dotenvy::dotenv();
    match std::env::var(env_var) {
        Ok(k) if !k.trim().is_empty() => Ok(()),
        Ok(_) => Err(missing_key_error(env_var, "set but EMPTY")),
        Err(_) => Err(missing_key_error(env_var, "not set")),
    }
}

#[cfg(any(feature = "mercury", feature = "mistral"))]
fn missing_key_error(env_var: &str, state: &str) -> String {
    format!(
        "{env_var} is {state}. Set it in one of three places, then retry: \
(1) the MCP client config's mcp environment block — see docs/src/mcp-setup.md; \
(2) export {env_var}=… in the shell (zshenv) — for the CLI; \
(3) a .env file at or above the working directory. \
Use `chat_with_summary_llm` (CLI: `chat-with-summary-llm`) to verify."
    )
}

/// The default summary-LLM provider: the first vendor compiled into this
/// build (`mercury` in the default build). A vendor-free build has none; the
/// name still resolves and fails at [`provider_for`] with
/// [`vendor_not_compiled_error`], never as a missing key.
pub fn default_provider() -> &'static str {
    VENDORS.first().copied().unwrap_or("mercury")
}

/// Mercury 3 provider for compaction.
///
/// Guarded against flooding and oversized calls per the ingestion probe of
/// 2026-09-15 (real rollout payloads 5k/10k/20k tokens, concurrency ramped
/// 1→64; raw data in the gitignored local scratch file
/// `.tmp/mercury-bench/report.md`): the binding limit is a rolling ~1M input
/// tokens/minute (documented PAYG cap; requests/min 1,000 and output
/// tok/min 100,000 never bind for compaction workloads). Guardrails:
///
/// - per-call input cap of [`MAX_INPUT_TOKENS_PER_CALL`] tokens
///   (error-not-truncate on breach),
/// - bounded concurrency of [`MAX_CONCURRENCY`] in-flight requests for
///   [`MercuryProvider::compact_batch`],
/// - 429 + `Retry-After` exponential backoff (5 retries, 10s/attempt cap),
///   429s logged via `tracing`, never hidden,
/// - 5xx retry (3 retries, ~1s spacing).
#[derive(Clone)]
pub struct MercuryProvider {
    api_key: String,
    model: String,
    api_url: String,
    /// The vendor name this instance serves ("mercury" | "mistral") — error
    /// strings label the provider that actually failed (#138).
    vendor: &'static str,
}

impl MercuryProvider {
    /// Create from INCEPTION_API_KEY env var (or .env file).
    #[cfg(feature = "mercury")]
    pub fn new() -> Result<Self> {
        let _ = dotenvy::dotenv();
        let api_key = std::env::var("INCEPTION_API_KEY")
            .map_err(|_| anyhow!("INCEPTION_API_KEY not set in env or .env file"))?;
        // An EMPTY key is the same as missing (#143): never build a provider
        // that would fail mid-request with an auth error.
        if api_key.trim().is_empty() {
            return Err(anyhow!(
                "INCEPTION_API_KEY is set but EMPTY — set it to a real key in the env or a .env file"
            ));
        }
        Ok(Self {
            api_key,
            model: MERCURY_MODEL.to_string(),
            api_url: MERCURY_API_URL.to_string(),
            vendor: "mercury",
        })
    }

    #[cfg(feature = "mercury")]
    pub fn with_model(api_key: String, model: String) -> Self {
        Self {
            api_key,
            model,
            api_url: MERCURY_API_URL.to_string(),
            vendor: "mercury",
        }
    }

    /// Create with a custom API URL, key, and model (e.g. for Mistral).
    pub fn with_api(api_key: String, model: String, api_url: String) -> Self {
        Self {
            api_key,
            model,
            api_url,
            vendor: "mercury",
        }
    }

    /// The vendor this instance serves — used to label its errors (#138).
    pub fn vendor(&self) -> &'static str {
        self.vendor
    }

    /// Create a Mistral provider from MISTRAL_API_KEY env var.
    #[cfg(feature = "mistral")]
    pub fn new_mistral() -> Result<Self> {
        let _ = dotenvy::dotenv();
        let api_key = std::env::var("MISTRAL_API_KEY")
            .map_err(|_| anyhow!("MISTRAL_API_KEY not set in env or .env file"))?;
        if api_key.trim().is_empty() {
            return Err(anyhow!(
                "MISTRAL_API_KEY is set but EMPTY — set it to a real key in the env or a .env file"
            ));
        }
        Ok(Self {
            api_key,
            model: MISTRAL_MODEL.to_string(),
            api_url: MISTRAL_API_URL.to_string(),
            vendor: "mistral",
        })
    }

    /// The model id this provider sends, for the tool's meta record.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Send one prompt through the guarded request path.
    pub async fn compact(&self, system_prompt: &str, user_prompt: &str) -> Result<String> {
        self.send_guarded(system_prompt, user_prompt).await
    }

    /// One-shot chat completion with the response's own `max_tokens` budget:
    /// the thin variant of [`MercuryProvider::compact`] — no batch machinery,
    /// no input-cap theatre (a chat message is small by construction) — but
    /// the same 429/5xx handling, and the same no-content diagnostics as
    /// `send_guarded` (finish_reason named, the knob pointed at). Returns the
    /// [`ChatOnce`] record the `chat_with_summary_llm` tool returns as data.
    pub async fn chat_once(&self, system: &str, user: &str, max_tokens: u32) -> Result<ChatOnce> {
        let vendor = self.vendor;
        let system = redact_secrets(system);
        let user = redact_secrets(user);
        #[cfg(feature = "mercury")]
        let is_mercury_api = self.api_url == MERCURY_API_URL;
        #[cfg(not(feature = "mercury"))]
        let is_mercury_api = false;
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
            reasoning_effort: if is_mercury_api {
                Some("low".to_string())
            } else {
                None
            },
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
            let finish_reason_opt = choice.finish_reason;
            let finish_reason = finish_reason_opt.as_deref().unwrap_or("unknown");
            let text = match choice.message.content {
                Some(content) => content,
                None => {
                    return Err(anyhow!(
                        "{vendor} returned no content (finish_reason: {finish_reason}; a reasoning model can consume the completion budget before any content is produced — raise max_tokens)"
                    ));
                }
            };
            return Ok(ChatOnce {
                text,
                elapsed_s: started.elapsed().as_secs_f64(),
                usage: chat_response.usage,
                finish_reason: finish_reason_opt,
            });
        }
    }

    /// Run several prompts through the guarded request path under a
    /// concurrency semaphore of [`MAX_CONCURRENCY`] (the benchmarked sweet
    /// spot; see the probe notes on [`MAX_CONCURRENCY`]). Per-prompt results
    /// come back in input order. Each prompt is individually subject to the
    /// per-call input cap. All-or-error semantics: if any prompt fails after
    /// retries, the whole batch errs with the failing index and reason.
    ///
    /// The probe (2026-09-15) showed the documented PAYG tier caps at 1,000
    /// req/min, 1M input tok/min, 100k output tok/min, with the input-token
    /// cap binding as a rolling ~1M tok/min wall.
    pub async fn compact_batch(
        &self,
        system_prompt: &str,
        prompts: Vec<String>,
    ) -> Result<Vec<String>> {
        let calls: Vec<(String, String)> = prompts
            .into_iter()
            .map(|prompt| (system_prompt.to_string(), prompt))
            .collect();
        self.compact_batch_pairs(calls).await
    }

    /// Batch machinery behind [`MercuryProvider::compact_batch`] for calls
    /// that each carry their own system prompt: `calls[i]` is
    /// `(system_prompt, user_prompt)`. Same bounded-concurrency, cap, and
    /// all-or-error semantics; results in input order.
    pub async fn compact_batch_pairs(&self, calls: Vec<(String, String)>) -> Result<Vec<String>> {
        // Validate every prompt's cap BEFORE sending anything.
        for (i, (_, prompt)) in calls.iter().enumerate() {
            self.check_input_cap(prompt)
                .map_err(|e| anyhow!("batch prompt index {i}: {e:#}"))?;
        }

        let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENCY));
        let this = Arc::new(self.clone());
        let mut handles = Vec::with_capacity(calls.len());
        for (i, (system, prompt)) in calls.into_iter().enumerate() {
            let this = this.clone();
            let semaphore = semaphore.clone();
            let system = system.clone();
            handles.push(tokio::spawn(async move {
                // Bounded concurrency: the permit is held for the whole
                // request (including retries), capping in-flight requests at
                // MAX_CONCURRENCY.
                let _permit = semaphore.acquire_owned().await.expect("semaphore open");
                (i, this.send_guarded(&system, &prompt).await)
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
    /// loop over 429 (Retry-After honoured, exponential backoff capped at 10s,
    /// [`MAX_429_RETRIES`] retries) and 5xx ([`MAX_5XX_RETRIES`] retries,
    /// ~1s spacing). Each attempt keeps the 120s per-request timeout.
    ///
    /// Redaction runs here, first, on both prompts. The prompt builders
    /// already redact — see [`crate::redact`] — and this is the backstop that
    /// makes the guarantee a property of the process rather than of every
    /// caller's diligence: a future prompt builder that forgets will leak into
    /// a prompt object but not onto the wire. [`crate::redact::redact_secrets`]
    /// is idempotent, so a double pass costs a scan and mangles nothing.
    async fn send_guarded(&self, system_prompt: &str, user_prompt: &str) -> Result<String> {
        let vendor = self.vendor;
        let system_prompt = redact_secrets(system_prompt);
        let user_prompt = redact_secrets(user_prompt);
        let (system_prompt, user_prompt) = (system_prompt.as_str(), user_prompt.as_str());
        self.check_input_cap(user_prompt)?;

        let client = reqwest::Client::new();
        // Only send reasoning_effort for Mercury API
        #[cfg(feature = "mercury")]
        let is_mercury_api = self.api_url == MERCURY_API_URL;
        #[cfg(not(feature = "mercury"))]
        let is_mercury_api = false;
        let reasoning_effort = if is_mercury_api {
            Some("low".to_string())
        } else {
            None
        };
        let request = ChatRequest {
            model: self.model.clone(),
            messages: vec![
                ChatMessage {
                    role: "system".to_string(),
                    content: system_prompt.to_string(),
                },
                ChatMessage {
                    role: "user".to_string(),
                    content: user_prompt.to_string(),
                },
            ],
            temperature: 0.1,
            // Mercury 3 reasons (encrypted, server-side) before it writes:
            // the reasoning draws from this budget first, and a budget it can
            // exhaust returns content: null. 4000 was Mercury 2.5's setting;
            // probed live 2026-11-06 that 32000 is accepted and the model
            // reasons LESS with the headroom (71 tokens vs 114 on a trivial
            // prompt). Usage is billed on actual tokens.
            max_tokens: 32000,
            reasoning_effort,
        };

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
                // Honour Retry-After when present; otherwise back off
                // exponentially (1s, 2s, 4s, 8s, capped at MAX_BACKOFF).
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
                    // Mercury 3 is a reasoning model: the completion budget is
                    // consumed by ENCRYPTED reasoning (reasoning_details)
                    // before any content is produced, and a budget that runs
                    // out mid-reasoning returns content: null with
                    // finish_reason "length". Name the finish_reason and the
                    // knob — never a vague "no content" an agent can misread
                    // as a missing INCEPTION_API_KEY.
                    return Err(anyhow!(
                        "{vendor} returned no content (finish_reason: {finish_reason}; a reasoning model can consume the completion budget before any content is produced — raise max_tokens)"
                    ));
                }
            }
        }
    }
}

/// Read `Retry-After` (seconds form) from response headers; missing or
/// unparseable → `fallback`. The value is capped at [`MAX_BACKOFF`]. Public
/// because the cap and the seconds-only parsing are part of the documented
/// ingestion contract and are asserted directly.
pub fn retry_after_or(headers: &reqwest::header::HeaderMap, fallback: Duration) -> Duration {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs).min(MAX_BACKOFF))
        .unwrap_or(fallback.min(MAX_BACKOFF))
}

#[cfg(feature = "mercury")]
impl Default for MercuryProvider {
    fn default() -> Self {
        Self::new().expect("Failed to create MercuryProvider")
    }
}
