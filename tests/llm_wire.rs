//! Wire/guardrail tests for the `ChatModel` trait impl — everything runs
//! against a `TcpListener` mock on 127.0.0.1:0, never the real API.
//! Replaces the purged per-vendor guardrail/redaction suites.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use total_recall::llm::{ChatModel, Client, MAX_INPUT_TOKENS_PER_CALL, ProviderDef, provider_def};

struct MockServer {
    url: String,
    requests: Arc<AtomicUsize>,
    bodies: Arc<std::sync::Mutex<Vec<String>>>,
    handle: tokio::task::JoinHandle<()>,
}

impl MockServer {
    /// Serve `responses` in order (status, body); the last one repeats.
    async fn start(responses: Vec<(u16, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (req_c, bodies_c) = (requests.clone(), bodies.clone());
        let handle = tokio::spawn(async move {
            let mut step = 0usize;
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let (status, body) = responses[step.min(responses.len() - 1)].clone();
                step += 1;
                req_c.fetch_add(1, Ordering::SeqCst);
                let bodies_c = bodies_c.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    // Read headers, then the body per Content-Length.
                    let mut content_length = 0usize;
                    let mut header_end = None;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = find_subsequence(&buf, b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let headers = String::from_utf8_lossy(&buf[..pos]);
                            for line in headers.lines() {
                                if line.to_ascii_lowercase().starts_with("content-length:") {
                                    content_length =
                                        line.split(':').nth(1).unwrap().trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_length
                        {
                            break;
                        }
                    }
                    if let Some(end) = header_end {
                        bodies_c
                            .lock()
                            .unwrap()
                            .push(String::from_utf8_lossy(&buf[end..]).to_string());
                    }
                    let resp = format!(
                        "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        MockServer {
            url: format!("http://127.0.0.1:{port}/v1/chat/completions"),
            requests,
            bodies,
            handle,
        }
    }

    fn request_count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    fn request_bodies(&self) -> Vec<String> {
        self.bodies.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn chat_json(content: &str) -> String {
    serde_json::json!({
        "choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    })
    .to_string()
}

fn groq_def() -> &'static ProviderDef {
    provider_def("groq").expect("groq is in the provider table")
}

fn mistral_def() -> &'static ProviderDef {
    provider_def("mistral").expect("mistral is in the provider table")
}

fn ollama_def() -> &'static ProviderDef {
    provider_def("ollama").expect("ollama is in the provider table")
}

#[tokio::test]
async fn chat_once_round_trips_through_the_trait() {
    let server = MockServer::start(vec![(200, chat_json("pong"))]).await;
    let model: Box<dyn ChatModel> = Box::new(Client::with_endpoint(
        mistral_def(),
        "test-key".into(),
        "mistral-small-latest".into(),
        server.url.clone(),
    ));
    assert_eq!(model.vendor(), "mistral");
    let out = model.chat_once("", "ping", 100).await.expect("chat_once");
    assert_eq!(out.text, "pong");
    assert_eq!(out.usage.unwrap().total_tokens, 15);
    assert_eq!(out.finish_reason.as_deref(), Some("stop"));
    assert_eq!(server.request_count(), 1);
}

#[tokio::test]
async fn reasoning_effort_is_sent_only_by_the_reasoning_model() {
    let server = MockServer::start(vec![(200, chat_json("ok"))]).await;
    let groq = Client::with_endpoint(groq_def(), "k".into(), "groq-3".into(), server.url.clone());
    groq.chat_once("", "hi", 100).await.unwrap();
    let mistral = Client::with_endpoint(
        mistral_def(),
        "k".into(),
        "mistral-small-latest".into(),
        server.url.clone(),
    );
    mistral.chat_once("", "hi", 100).await.unwrap();
    let bodies = server.request_bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[0].contains("\"reasoning_effort\":\"low\""),
        "groq sends it: {}",
        bodies[0]
    );
    assert!(
        !bodies[1].contains("reasoning_effort"),
        "mistral omits it: {}",
        bodies[1]
    );
    assert!(bodies[0].contains("groq-3"));
    assert!(bodies[1].contains("mistral-small-latest"));
}

#[tokio::test]
async fn ollama_sends_no_reasoning_effort_and_the_default_model() {
    let server = MockServer::start(vec![(200, chat_json("ok"))]).await;
    let ollama = Client::with_endpoint(
        ollama_def(),
        "k".into(),
        "mimo-v2.6-flash".into(),
        server.url.clone(),
    );
    assert_eq!(ollama.vendor(), "ollama");
    ollama.chat_once("", "hi", 100).await.unwrap();
    let bodies = server.request_bodies();
    assert_eq!(bodies.len(), 1);
    assert!(
        !bodies[0].contains("reasoning_effort"),
        "ollama omits it: {}",
        bodies[0]
    );
    assert!(bodies[0].contains("mimo-v2.6-flash"), "{}", bodies[0]);
}

#[tokio::test]
async fn http_error_is_labelled_with_the_vendor() {
    let server = MockServer::start(vec![(
        402,
        r#"{"error":{"message":"free tier quota exceeded"}}"#.to_string(),
    )])
    .await;
    let model = Client::with_endpoint(mistral_def(), "k".into(), "m".into(), server.url.clone());
    let err = model.chat_once("", "hi", 100).await.unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("mistral API error 402"), "{msg}");
    assert!(msg.contains("free tier quota exceeded"), "{msg}");
}

#[tokio::test]
async fn secrets_are_redacted_on_the_wire() {
    let server = MockServer::start(vec![(200, chat_json("ok"))]).await;
    let model = Client::with_endpoint(groq_def(), "k".into(), "m".into(), server.url.clone());
    let secret = "sk-abc123def456ghi789jkl012mno345pqr678stu901vwx234yz567";
    model
        .chat_once("", &format!("my key is {secret} please help"), 100)
        .await
        .unwrap();
    let bodies = server.request_bodies();
    assert!(
        !bodies[0].contains(secret),
        "raw secret leaked: {}",
        bodies[0]
    );
    assert!(bodies[0].contains("REDACTED"), "{}", bodies[0]);
}

#[tokio::test]
async fn input_cap_is_enforced_before_any_request() {
    let server = MockServer::start(vec![(200, chat_json("ok"))]).await;
    let model = Client::with_endpoint(mistral_def(), "k".into(), "m".into(), server.url.clone());
    let huge = "x".repeat(MAX_INPUT_TOKENS_PER_CALL * 4 + 100);
    let err = model.compact("", &huge).await.unwrap_err();
    assert!(format!("{err:#}").contains("prompt too large"));
    assert_eq!(server.request_count(), 0, "cap must fire before the wire");
}

#[tokio::test]
async fn compact_batch_pairs_runs_all_calls_in_order() {
    let server = MockServer::start(vec![(200, chat_json("ok"))]).await;
    let model = Client::with_endpoint(groq_def(), "k".into(), "m".into(), server.url.clone());
    let out = model
        .compact_batch_pairs(vec![
            ("s".into(), "p1".into()),
            ("s".into(), "p2".into()),
            ("s".into(), "p3".into()),
        ])
        .await
        .expect("batch");
    assert_eq!(out, vec!["ok", "ok", "ok"]);
    assert_eq!(server.request_count(), 3);
    tokio::time::sleep(Duration::from_millis(50)).await;
}
