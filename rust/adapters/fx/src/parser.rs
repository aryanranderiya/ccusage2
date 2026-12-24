use std::{path::Path, sync::Arc};

use ccusage_adapter_common::{collect_files_matching, jsonl, units::UnitError};
use ccusage_core::{
    Diagnostics, LoadedEntry, TimestampMs, TokenUsageRaw,
    cli::CostMode,
    cost::{EntryPricing, PriceTable, UsageGranularity, price_entry},
    date_at,
    fast::LinePrefilter,
    model_aliases::resolve_model_name,
    pricing::MatchKind,
    total_usage_tokens,
};
use jiff::tz::TimeZone as JiffTimeZone;
use serde::Deserialize;
use serde_json::Value;

pub(super) const LEDGER: &str = "usage.jsonl";

/// A single parsed fx usage.jsonl record. Only the fields ccusage consumes are
/// declared; serde skips everything else.
#[derive(Debug, Deserialize)]
struct FxLine {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    kind: Option<String>,
    // `coverage` and `incident` records have no `fact`; only `generation`
    // records carry token usage.
    fact: Option<FxGeneration>,
}

/// The `fact` block carried by a `generation` record.
#[derive(Debug, Deserialize)]
struct FxGeneration {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    id: Option<String>,
    #[serde(default, deserialize_with = "jsonl::lenient_u64")]
    created_at_ms: u64,
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    model: Option<String>,
    #[serde(default, deserialize_with = "jsonl::lenient_u64")]
    input_tokens: u64,
    #[serde(default, deserialize_with = "jsonl::lenient_u64")]
    output_tokens: u64,
    #[serde(default, deserialize_with = "jsonl::lenient_u64")]
    cache_read_tokens: u64,
    #[serde(default, deserialize_with = "jsonl::lenient_u64")]
    cache_write_tokens: u64,
    #[serde(default, deserialize_with = "jsonl::lenient_f64")]
    total_cost: Option<f64>,
}

/// One discovered fx session: id plus start time, used to attribute ledger
/// generations to sessions without double counting.
#[derive(Debug)]
struct FxSession {
    id: String,
    project: Option<String>,
    started_at_ms: u64,
}

/// Reads one fx data directory: the root ledger holds every generation once,
/// and the session index attributes each to a session and workspace.
pub(super) fn read_data_dir(
    data_root: &Path,
    tz: &JiffTimeZone,
    mode: CostMode,
    pricing: PriceTable<'_>,
    diagnostics: &Diagnostics,
) -> Result<Vec<LoadedEntry>, UnitError> {
    let sessions = load_session_index(data_root, diagnostics);
    let fallback_project = Arc::<str>::from(
        data_root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("fx"),
    );
    let no_session = Arc::<str>::from("(no session)");
    let prefilter = LinePrefilter::all(&[br#""generation""#, br#""fact""#]);
    let mut entries = Vec::new();
    jsonl::read_records::<FxLine>(
        &data_root.join(LEDGER),
        Some(&prefilter),
        diagnostics,
        |value| value.get("kind").and_then(Value::as_str) == Some("generation"),
        |_, record, _| {
            let fact = record
                .fact
                .filter(|_| record.kind.as_deref() == Some("generation"));
            let Some(fact) = fact.filter(|fact| fact.created_at_ms > 0) else {
                return;
            };
            let (session_id, project) =
                attribute_generation(&fact, &sessions, &fallback_project, &no_session);
            entries.extend(loaded_entry(fact, session_id, project, tz, mode, pricing));
        },
    )?;
    Ok(entries)
}

fn loaded_entry(
    fact: FxGeneration,
    session_id: Arc<str>,
    project: Arc<str>,
    tz: &JiffTimeZone,
    mode: CostMode,
    pricing: PriceTable<'_>,
) -> Option<LoadedEntry> {
    let usage = TokenUsageRaw {
        input_tokens: fact.input_tokens,
        output_tokens: fact.output_tokens,
        cache_creation_input_tokens: fact.cache_write_tokens,
        cache_read_input_tokens: fact.cache_read_tokens,
        speed: None,
        cache_creation: None,
    };
    if total_usage_tokens(usage) == 0 {
        return None;
    }
    // fx records $0 for subscription-covered generations; auto mode prices
    // those from the tokens, display mode keeps the recorded number.
    let recorded_cost = fact
        .total_cost
        .filter(|cost| mode != CostMode::Auto || *cost > 0.0);
    let timestamp = TimestampMs::from_millis(i64::try_from(fact.created_at_ms).ok()?);
    let candidates = fact
        .model
        .as_deref()
        .map(|model| (model, MatchKind::Fuzzy))
        .into_iter()
        .collect::<Vec<_>>();
    let priced = price_entry(
        EntryPricing {
            usage,
            granularity: UsageGranularity::Request,
            reasoning_tokens: 0,
            reported_model: fact.model.as_deref(),
            candidates: &candidates,
            stored_cost: recorded_cost,
            timestamp: Some(timestamp),
        },
        pricing,
    );
    let missing_pricing_model = fact
        .model
        .as_deref()
        .filter(|_| priced.missing_pricing)
        .map(|model| resolve_model_name(model).into_owned());
    Some(LoadedEntry {
        usage,
        message_id: fact.id,
        version: None,
        recorded_cost,
        timestamp,
        date: date_at(timestamp, tz),
        project: Arc::clone(&project),
        session_id,
        project_path: project,
        cost: priced.cost,
        extra_total_tokens: 0,
        credits: None,
        message_count: None,
        model: fact.model.as_deref().map(|model| format!("[fx] {model}")),
        usage_limit_reset_time: None,
        missing_pricing_model,
        estimated_pricing: priced.estimated,
        stored_cost: None,
    })
}

/// Attributes a generation to the most recently started session at or before
/// its timestamp. Sessions can overlap when several fx agents run in parallel,
/// so "latest start wins" keeps attribution deterministic while every
/// generation is still counted exactly once.
fn attribute_generation(
    fact: &FxGeneration,
    sessions: &[FxSession],
    fallback_project: &Arc<str>,
    no_session: &Arc<str>,
) -> (Arc<str>, Arc<str>) {
    let mut best: Option<&FxSession> = None;
    for session in sessions {
        if session.started_at_ms <= fact.created_at_ms
            && best.is_none_or(|current| session.started_at_ms > current.started_at_ms)
        {
            best = Some(session);
        }
    }
    match best {
        Some(session) => (
            Arc::<str>::from(session.id.as_str()),
            session
                .project
                .as_deref()
                .map(Arc::<str>::from)
                .unwrap_or_else(|| Arc::clone(fallback_project)),
        ),
        None => (Arc::clone(no_session), Arc::clone(fallback_project)),
    }
}

/// Collects each session's id, start time and workspace from its event log.
fn load_session_index(data_root: &Path, diagnostics: &Diagnostics) -> Vec<FxSession> {
    let mut logs = Vec::new();
    collect_files_matching(
        &data_root.join("sessions"),
        &|path| path.file_name().is_some_and(|name| name == "events.jsonl"),
        &mut logs,
        diagnostics,
    );
    let prefilter = LinePrefilter::all(&[br#""session_started""#]);
    let mut sessions = Vec::new();
    for events in logs {
        let read = jsonl::read_records::<FxEventLine>(
            &events,
            Some(&prefilter),
            diagnostics,
            |value| value.get("payload").is_some(),
            |_, record, _| {
                let started = record.payload.filter(|started| started.created_at_ms > 0);
                if let Some(FxSessionStarted {
                    id: Some(id),
                    created_at_ms,
                    workspace_root,
                }) = started
                {
                    sessions.push(FxSession {
                        id,
                        project: workspace_root,
                        started_at_ms: created_at_ms,
                    });
                }
            },
        );
        if let Err(error) = read {
            error.record(&events, diagnostics);
        }
    }
    sessions.sort_by(|a, b| (a.started_at_ms, &a.id).cmp(&(b.started_at_ms, &b.id)));
    sessions
}

/// A `session_started` event line; only the identity fields ccusage needs are
/// declared.
#[derive(Debug, Deserialize)]
struct FxEventLine {
    payload: Option<FxSessionStarted>,
}

#[derive(Debug, Deserialize)]
struct FxSessionStarted {
    #[serde(default, deserialize_with = "jsonl::non_empty_string")]
    id: Option<String>,
    #[serde(default, deserialize_with = "jsonl::lenient_u64")]
    created_at_ms: u64,
    #[serde(
        rename = "workspace_root",
        default,
        deserialize_with = "jsonl::non_empty_string"
    )]
    workspace_root: Option<String>,
}

/// fx generation ids are globally unique, so the id alone dedupes overlapping
/// data directories; entries without one compare by everything recorded.
pub(super) fn entry_id(entry: &LoadedEntry) -> String {
    match entry.message_id.as_deref() {
        Some(id) => format!("fx:{id}"),
        None => format!(
            "{}:{}:{}:{:?}",
            entry.project,
            entry.session_id,
            entry.timestamp.as_millis(),
            entry.usage
        ),
    }
}
