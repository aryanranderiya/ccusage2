use std::ffi::OsString;
use std::path::Path;

pub(crate) fn seed(root: &Path) -> Vec<(&'static str, Vec<OsString>)> {
    let store = root.join("prime/sessions");
    let project = store.join("project-a");
    std::fs::create_dir_all(&project).expect("failed to create prime-agent store");
    let message = |at: &str, model: &str, input: u64| {
        format!(
            r#"{{"type":"message","timestamp":"{at}","message":{{"role":"assistant","model":"{model}","usage":{{"input":{input},"output":50,"cacheRead":400,"cacheWrite":20}}}}}}"#
        )
    };
    let session = [
        r#"{"type":"session","id":"session-a","timestamp":"2025-12-30T10:00:00.000Z"}"#.to_string(),
        message("2025-12-30T10:00:00.000Z", "claude-sonnet-4-20250514", 1000),
        message("2025-12-31T15:00:00.000Z", "gpt-5", 700),
        message("2026-01-01T12:00:00.000Z", "prime-mystery-1", 300),
    ]
    .join("\n");
    std::fs::write(project.join("agent_session-a.jsonl"), session)
        .expect("failed to write prime-agent session");
    vec![("PRIME_AGENT_DIR", vec![store.into_os_string()])]
}
