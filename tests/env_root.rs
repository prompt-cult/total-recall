//! Storage-root precedence for every harness. Each case runs the real binary
//! in a child process with an isolated environment, so no test mutates the
//! process-wide environment or races a sibling test.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::scratch::{child_cwd, scratch};
use rusqlite::Connection;

const HARNESSES: [&str; 4] = ["vibe", "opencode", "codex", "pi"];
const ROOT_ENV_VARS: [(&str, &str); 4] = [
    ("vibe", "TOTAL_RECALL_VIBE_ROOT"),
    ("opencode", "TOTAL_RECALL_OPENCODE_ROOT"),
    ("codex", "TOTAL_RECALL_CODEX_ROOT"),
    ("pi", "TOTAL_RECALL_PI_ROOT"),
];

#[derive(Clone, Copy)]
enum EnvRoot<'a> {
    Unset,
    Empty,
    Set(&'a Path),
}

fn root_env_var(harness: &str) -> &'static str {
    ROOT_ENV_VARS
        .iter()
        .find_map(|(name, var)| (*name == harness).then_some(*var))
        .expect("known harness")
}

fn default_root(home: &Path, harness: &str) -> PathBuf {
    match harness {
        "vibe" => home.join(".vibe").join("logs").join("session"),
        "opencode" => home.join(".local").join("share").join("opencode"),
        "codex" => home.join(".codex").join("sessions"),
        "pi" => home.join(".pi").join("agent").join("sessions"),
        _ => unreachable!("known harness"),
    }
}

fn fixture_uuid(source: &str) -> &'static str {
    match source {
        "default" => "11111111-1111-4111-8111-111111111111",
        "env" => "22222222-2222-4222-8222-222222222222",
        "explicit" => "33333333-3333-4333-8333-333333333333",
        _ => unreachable!("known fixture source"),
    }
}

fn write_fixture(harness: &str, root: &Path, source: &str) -> String {
    match harness {
        "vibe" => {
            let session_id = format!("session_20260523_203111_{source}");
            let dir = root.join(&session_id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("messages.jsonl"),
                "{\"role\":\"user\",\"content\":\"hello\",\"timestamp\":\"2026-05-23T20:31:11Z\",\"injected\":false}\n",
            )
            .unwrap();
            std::fs::write(
                dir.join("meta.json"),
                format!(
                    "{{\"session_id\":\"{session_id}\",\"start_time\":\"2026-05-23T20:31:11+00:00\",\"end_time\":\"2026-05-23T20:40:00+00:00\",\"title\":\"{source}\",\"total_messages\":1}}"
                ),
            )
            .unwrap();
            session_id
        }
        "opencode" => {
            let session_id = format!("ses_{source}_root");
            std::fs::create_dir_all(root).unwrap();
            let conn = Connection::open(root.join("opencode.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE session_v2 (
                     id text PRIMARY KEY,
                     title text,
                     slug text,
                     parent_id text,
                     directory text,
                     time_created integer NOT NULL,
                     time_updated integer NOT NULL
                 );
                 CREATE TABLE session_message (
                     id text PRIMARY KEY,
                     session_id text NOT NULL,
                     type text NOT NULL,
                     seq integer NOT NULL,
                     time_created integer NOT NULL,
                     data text NOT NULL
                 );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO session_v2
                     (id, title, slug, parent_id, directory, time_created, time_updated)
                 VALUES (?1, ?2, ?2, NULL, ?3, 1000, 2000)",
                rusqlite::params![session_id, source, "/fixture"],
            )
            .unwrap();
            session_id
        }
        "codex" => {
            let session_id = fixture_uuid(source).to_string();
            let dir = root.join("2026").join("05").join("23");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!(
                    "rollout-2026-05-23T20-31-11-{session_id}.jsonl"
                )),
                "{\"timestamp\":\"2026-05-23T20:31:11Z\",\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/fixture\"}}\n",
            )
            .unwrap();
            session_id
        }
        "pi" => {
            let session_id = fixture_uuid(source).to_string();
            let dir = root.join("fixture-project");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!(
                    "2026-05-23T20-31-11-123Z_{session_id}.jsonl"
                )),
                format!(
                    "{{\"type\":\"session\",\"id\":\"{session_id}\",\"cwd\":\"/fixture\",\"timestamp\":\"2026-05-23T20:31:11Z\"}}\n"
                ),
            )
            .unwrap();
            session_id
        }
        _ => unreachable!("known harness"),
    }
}

fn run_list(
    home: &Path,
    harness: &str,
    env_root: EnvRoot<'_>,
    explicit_root: Option<&Path>,
) -> Output {
    let cwd = child_cwd("root_precedence");
    let mut command = Command::new(env!("CARGO_BIN_EXE_total-recall"));
    command
        .args(["--harness", harness])
        .current_dir(&cwd)
        .env("HOME", home)
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY");
    for (_, var) in ROOT_ENV_VARS {
        command.env_remove(var);
    }
    command.env_remove("TOTAL_RECALL_MISTRAL_VIBE_ROOT");
    match env_root {
        EnvRoot::Unset => {}
        EnvRoot::Empty => {
            command.env(root_env_var(harness), "   ");
        }
        EnvRoot::Set(root) => {
            command.env(root_env_var(harness), root);
        }
    }
    if let Some(root) = explicit_root {
        command.args(["--root", root.to_str().expect("UTF-8 fixture root")]);
    }
    let output = command
        .arg("list")
        .arg("--json")
        .output()
        .expect("run total-recall list");
    let _ = std::fs::remove_dir_all(&cwd);
    output
}

fn listed_session_ids(output: &Output) -> Vec<String> {
    assert!(
        output.status.success(),
        "list failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let rows: Vec<serde_json::Value> =
        serde_json::from_slice(&output.stdout).expect("list JSON array");
    rows.into_iter()
        .map(|row| {
            row["session_id"]
                .as_str()
                .expect("row session_id")
                .to_string()
        })
        .collect()
}

#[test]
fn root_precedence_is_default_then_env_then_explicit_for_every_harness() {
    for harness in HARNESSES {
        let home = scratch("root_home");
        let env_root = scratch("root_env");
        let explicit_root = scratch("root_explicit");
        let default_id = write_fixture(harness, &default_root(&home, harness), "default");
        let env_id = write_fixture(harness, &env_root, "env");
        let explicit_id = write_fixture(harness, &explicit_root, "explicit");

        assert_eq!(
            listed_session_ids(&run_list(&home, harness, EnvRoot::Unset, None)),
            vec![default_id],
            "{harness} built-in default"
        );
        assert_eq!(
            listed_session_ids(&run_list(&home, harness, EnvRoot::Set(&env_root), None)),
            vec![env_id],
            "{harness} environment override"
        );
        assert_eq!(
            listed_session_ids(&run_list(
                &home,
                harness,
                EnvRoot::Unset,
                Some(&explicit_root)
            )),
            vec![explicit_id.clone()],
            "{harness} explicit root over built-in default"
        );
        assert_eq!(
            listed_session_ids(&run_list(
                &home,
                harness,
                EnvRoot::Set(&env_root),
                Some(&explicit_root)
            )),
            vec![explicit_id],
            "{harness} explicit root over environment override"
        );
    }
}

#[test]
fn empty_environment_override_uses_the_builtin_default_for_every_harness() {
    for harness in HARNESSES {
        let home = scratch("root_home");
        let default_id = write_fixture(harness, &default_root(&home, harness), "default");
        assert_eq!(
            listed_session_ids(&run_list(&home, harness, EnvRoot::Empty, None)),
            vec![default_id],
            "{harness} empty environment override"
        );
    }
}
