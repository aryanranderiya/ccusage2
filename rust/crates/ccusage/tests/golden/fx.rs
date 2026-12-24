use std::ffi::OsString;
use std::path::Path;

pub(crate) fn seed(root: &Path) -> Vec<(&'static str, Vec<OsString>)> {
    let home = root.join("fx");
    let session = home.join("sessions/fx-session-a");
    std::fs::create_dir_all(&session).expect("failed to create fx session directory");
    let generation = |id: &str, at: u64, model: &str, input: u64, output: u64, cost: &str| {
        format!(
            r#"{{"schema_version":1,"kind":"generation","fact":{{"id":"{id}","created_at_ms":{at},"model":"{model}","input_tokens":{input},"output_tokens":{output},"cache_read_tokens":400,"cache_write_tokens":20,"total_cost":{cost}}}}}"#
        )
    };
    let billed = generation("gen_1", 1_767_088_800_000, "zai/glm-5.2", 1000, 200, "0.25");
    let ledger = [
        r#"{"schema_version":1,"kind":"coverage","started_at_ms":1767088800000}"#.to_string(),
        billed.clone(),
        billed,
        // Subscription usage is recorded as $0 and priced from its tokens.
        generation(
            "gen_2",
            1_767_193_200_000,
            "claude-sonnet-4-20250514",
            500,
            100,
            "0",
        ),
        generation("gen_3", 1_767_268_800_000, "fx-mystery-1", 300, 70, "0"),
    ]
    .join("\n");
    std::fs::write(home.join("usage.jsonl"), ledger).expect("failed to write fx ledger");
    std::fs::write(
        session.join("events.jsonl"),
        r#"{"schema_version":1,"kind":"session_started","payload":{"id":"fx-session-a","created_at_ms":1767180000000,"workspace_root":"/work/alpha"}}"#,
    )
    .expect("failed to write fx session events");
    vec![("FX_HOME", vec![home.into_os_string()])]
}
