use crate::rollout::{RolloutMessage, message_to_text_with_clip, messages_to_text};

pub const SYSTEM_PROMPT: &str = "You are a helpful coding assistant that summarizes conversations.";

/// The clipping policy in force for every session-derived prompt, in the
/// ledger-safe (comma-free) token form recorded on each summary row.
pub const CLIP_POLICY: &str = "tool=500B;text=1500B;thinking=dropped";

/// The same policy in human-facing form, used in footers and reports.
pub const CLIP_POLICY_HUMAN: &str = "tool->500B, text->1500B, thinking dropped";

/// What one prompt build actually sent, next to the raw slice figures — so a
/// "whole session summarised" claim is auditable from the tool's own output
/// (the honesty contract: the ledger never implies the model read more than
/// the prompt carried).
#[derive(Debug, Clone, PartialEq)]
pub struct PromptStats {
    /// Bytes of the assembled prompt actually sent.
    pub prompt_bytes: usize,
    /// ~4 chars/token estimate of that prompt.
    pub prompt_tokens_est: usize,
    /// Raw characters in the source slice (content plus thinking).
    pub raw_chars: u64,
    /// ~4 chars/token estimate of the raw slice.
    pub raw_tokens_est: u64,
    /// Messages whose content was clipped by the size rule.
    pub clipped_messages: usize,
    /// Thinking characters dropped (thinking is never rendered).
    pub dropped_thinking_chars: u64,
    /// The clipping policy token in force ([`CLIP_POLICY`]).
    pub clip_policy: &'static str,
}

const STRUCTURED_PROMPT: &str = r#"Create a structured summary of this coding conversation. Use these exact sections:

## Accomplished
List what was completed.

## Current Work
What is being worked on now.

## Files Involved
List all files mentioned or modified.

## Next Steps
Clear actions to take.

## Key Decisions/Constraints
Important user preferences, project requirements, or decisions made.

Be precise. Include file paths, function names, and specific details.

--- Conversation ---
{conversation}"#;

/// Build the structured prompt with the conversation text injected.
pub fn build_structured_prompt(messages: &[RolloutMessage]) -> String {
    // Keep the hot path focused on producing the prompt. The stats variant
    // intentionally walks each message again to account for raw characters,
    // clipped messages, and dropped thinking; callers that only need the
    // prompt should not pay for that additional audit work.
    STRUCTURED_PROMPT.replace("{conversation}", &messages_to_text(messages))
}

/// [`build_structured_prompt`] plus the honest accounting of what the prompt
/// carries: the rendered (redacted, clipped) text's true size against the raw
/// slice's, the clipped-message count, the dropped thinking, and the policy.
pub fn build_structured_prompt_stats(messages: &[RolloutMessage]) -> (String, PromptStats) {
    let conversation = messages_to_text(messages);
    let prompt = STRUCTURED_PROMPT.replace("{conversation}", &conversation);
    let mut clipped_messages = 0usize;
    let mut dropped_thinking_chars = 0u64;
    let mut raw_chars = 0u64;
    for m in messages {
        raw_chars += m.content.chars().count() as u64;
        if let Some(t) = &m.thinking {
            dropped_thinking_chars += t.chars().count() as u64;
            raw_chars += t.chars().count() as u64;
        }
        if message_to_text_with_clip(m).is_some_and(|(_, clipped)| clipped) {
            clipped_messages += 1;
        }
    }
    let stats = PromptStats {
        prompt_bytes: prompt.len(),
        prompt_tokens_est: crate::estimate_tokens(&prompt),
        raw_chars,
        raw_tokens_est: raw_chars / 4,
        clipped_messages,
        dropped_thinking_chars,
        clip_policy: CLIP_POLICY,
    };
    (prompt, stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rollout::RolloutMessage;

    fn msg(role: &str, content: &str, thinking: Option<&str>) -> RolloutMessage {
        RolloutMessage {
            role: role.into(),
            content: content.into(),
            thinking: thinking.map(str::to_string),
            tool_calls_summary: vec![],
            tool_call_details: Vec::new(),
            tool_call_input: None,
            tool_call_id: None,
            tool_call_name: None,
            tool_call_output: None,
            model: None,
            timestamp: Some("2026-12-11T12:00:00Z".into()),
            injected: false,
        }
    }

    /// #134: the stats must report what the prompt ACTUALLY carries — the
    /// clipped/redacted rendering — alongside the raw slice figures, and name
    /// the clipping policy in force. Written RED.
    #[test]
    fn prompt_stats_report_what_was_actually_sent() {
        let big_tool = "x".repeat(5000);
        let big_text = "y".repeat(4000);
        let messages = vec![
            msg(
                "user",
                &big_text,
                Some("secret reasoning".repeat(100).as_str()),
            ),
            msg("tool", &big_tool, None),
            msg("assistant", "short", None),
        ];
        let (prompt, stats) = build_structured_prompt_stats(&messages);
        let raw_chars: usize = messages
            .iter()
            .map(|m| m.content.len() + m.thinking.as_deref().map_or(0, str::len))
            .sum();
        // The prompt carries the clipped rendering, not the raw text.
        assert!(
            stats.prompt_bytes < raw_chars,
            "prompt {} bytes must be smaller than raw {} chars",
            stats.prompt_bytes,
            raw_chars
        );
        assert!(prompt.contains("... (truncated)"), "{prompt}");
        assert_eq!(stats.clipped_messages, 2, "tool + user content clipped");
        assert!(
            stats.dropped_thinking_chars > 0,
            "thinking is dropped from the prompt and must be counted: {stats:?}"
        );
        assert!(
            !prompt.contains("secret reasoning"),
            "thinking never rendered"
        );
        assert_eq!(stats.raw_chars, raw_chars as u64);
        assert_eq!(stats.prompt_tokens_est, crate::estimate_tokens(&prompt));
        assert_eq!(stats.clip_policy, CLIP_POLICY);
        // The plain builder and the stats builder agree on the text.
        assert_eq!(prompt, build_structured_prompt(&messages));
    }
}
