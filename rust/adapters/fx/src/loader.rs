use std::fs;

use ccusage_adapter_common::{
    dedupe::dedupe_first_wins, source::LoadContext, units::read_typed_units_flat,
};
use ccusage_core::{LoadedEntry, Result};

use super::{parser, paths};

pub(super) fn load_entries(cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
    // Every generation is in the root ledger; a data directory without one has no usage.
    let mut dirs = paths::paths(cx.options.fx_path);
    dirs.retain(|dir| fs::exists(dir.join(parser::LEDGER)).unwrap_or(true));
    let loaded = read_typed_units_flat(&dirs, cx.shared.single_thread, cx.diagnostics, |dir| {
        parser::read_data_dir(
            dir,
            cx.window.timezone(),
            cx.shared.mode,
            cx.pricing.table(cx.shared.mode),
            cx.diagnostics,
        )
    });
    let mut entries = dedupe_first_wins(loaded, parser::entry_id);
    LoadedEntry::sort_by_timestamp(&mut entries);
    Ok(entries)
}

pub(super) fn has_data() -> bool {
    paths::paths(None)
        .iter()
        .any(|dir| dir.join(parser::LEDGER).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_adapter_common::source::SourceOptions;
    use ccusage_core::{
        PricingMap,
        cli::{ReportTimezone, SharedArgs},
    };
    use ccusage_test_support::{Environment, Fixture, fs_fixture};

    fn load(fx_path: &str) -> Vec<LoadedEntry> {
        ccusage_test_support::install_pricing_snapshots();
        let shared = SharedArgs {
            timezone: Some(ReportTimezone::UTC),
            ..SharedArgs::default()
        };
        ccusage_adapter_common::testing::entries(
            &crate::SOURCE,
            &shared,
            SourceOptions {
                fx_path: Some(fx_path),
                ..SourceOptions::default()
            },
            Some(&PricingMap::load_embedded()),
        )
        .unwrap()
    }

    fn fx_dir(fixture: &Fixture) -> String {
        fixture.path(".fx").to_string_lossy().into_owned()
    }

    #[test]
    fn loads_generations_with_session_and_workspace_attribution() {
        let fixture = fs_fixture!({
            ".fx/usage.jsonl": [
                r#"{"schema_version":1,"kind":"coverage","started_at_ms":1787166151090}"#,
                r#"{"schema_version":1,"kind":"generation","fact":{"id":"gen_1","created_at_ms":1787166200000,"model":"zai/glm-5.2","input_tokens":100,"output_tokens":10,"cache_read_tokens":5,"cache_write_tokens":0,"reasoning_tokens":0,"billable_web_search_calls":0,"total_cost":0.01}}"#,
                r#"{"schema_version":1,"kind":"generation","fact":{"id":"gen_2","created_at_ms":1787166300000,"model":"zai/glm-5.2-fast","input_tokens":200,"output_tokens":20,"cache_read_tokens":0,"cache_write_tokens":2,"reasoning_tokens":0,"billable_web_search_calls":0,"total_cost":0}}"#,
                r#"{"schema_version":1,"kind":"incident","occurred_at_ms":1787166520804,"completeness":"incomplete"}"#,
            ]
            .join("\n"),
            ".fx/sessions/1787166124307-abc/events.jsonl": [
                r#"{"schema_version":1,"seq":1,"event_id":"e1","timestamp_ms":1787166124307,"kind":"session_started","payload":{"id":"1787166124307-abc","created_at_ms":1787166124307,"origin_workspace_root":"/Users/me/Projects/alpha","workspace_root":"/Users/me/Projects/alpha"}}"#,
            ]
            .join("\n"),
        });
        let entries = load(&fx_dir(&fixture));

        assert_eq!(entries.len(), 2);
        let first = &entries[0];
        assert_eq!(first.message_id.as_deref(), Some("gen_1"));
        assert_eq!(first.session_id.as_ref(), "1787166124307-abc");
        assert_eq!(first.project.as_ref(), "/Users/me/Projects/alpha");
        assert_eq!(first.model.as_deref(), Some("[fx] zai/glm-5.2"));
        assert_eq!(
            first.recorded_cost,
            Some(0.01),
            "embedded display cost must survive"
        );
        let second = &entries[1];
        assert_eq!(
            second.usage.cache_creation_input_tokens, 2,
            "cache write tokens map from cache_write_tokens"
        );
    }

    #[test]
    fn generation_before_any_session_falls_back_to_data_dir_name() {
        let fixture = fs_fixture!({
            ".fx/usage.jsonl": r#"{"schema_version":1,"kind":"generation","fact":{"id":"gen_early","created_at_ms":1000,"model":"m","input_tokens":3,"output_tokens":4,"cache_read_tokens":0,"cache_write_tokens":0,"total_cost":0}}"#,
        });

        let entries = load(&fx_dir(&fixture));

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id.as_ref(), "(no session)");
        assert_eq!(entries[0].project.as_ref(), ".fx");
    }

    #[test]
    fn zero_token_generations_are_skipped() {
        let fixture = fs_fixture!({
            ".fx/usage.jsonl": r#"{"schema_version":1,"kind":"generation","fact":{"id":"gen_zero","created_at_ms":1787166150000,"model":"zai/glm-5.2","input_tokens":0,"output_tokens":0,"cache_read_tokens":0,"cache_write_tokens":0,"total_cost":0}}"#,
        });

        let entries = load(&fx_dir(&fixture));

        assert!(entries.is_empty());
    }

    #[test]
    fn duplicate_directories_dedupe_by_generation_id() {
        let fixture = fs_fixture!({
            "one/usage.jsonl": r#"{"schema_version":1,"kind":"generation","fact":{"id":"gen_dup","created_at_ms":1787166150000,"model":"m","input_tokens":1,"output_tokens":1,"cache_read_tokens":0,"cache_write_tokens":0,"total_cost":0}}"#,
            "two/usage.jsonl": r#"{"schema_version":1,"kind":"generation","fact":{"id":"gen_dup","created_at_ms":1787166150000,"model":"m","input_tokens":1,"output_tokens":1,"cache_read_tokens":0,"cache_write_tokens":0,"total_cost":0}}"#,
        });
        let one = fixture.path("one").to_string_lossy().to_string();
        let two = fixture.path("two").to_string_lossy().to_string();
        let combined = format!("{one},{two}");

        let entries = load(&combined);

        assert_eq!(entries.len(), 1, "same generation id across dirs dedupes");
    }

    #[test]
    fn has_data_detects_usage_jsonl() {
        let fixture = fs_fixture!({
            ".fx/usage.jsonl": "{}\n",
        });
        Environment::with_vars([("HOME", Some(fixture.root().into())), ("FX_HOME", None)])
            .run(|| assert!(has_data()));
    }

    #[test]
    fn has_data_is_false_without_usage_jsonl() {
        let fixture = fs_fixture!({
            "sessions/abc/events.jsonl": "{}",
        });
        Environment::with_vars([("HOME", Some(fixture.root().into())), ("FX_HOME", None)])
            .run(|| assert!(!has_data()));
    }
}
