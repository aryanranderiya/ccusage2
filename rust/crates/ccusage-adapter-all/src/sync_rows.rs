use std::collections::BTreeMap;

use crate::{
    Result,
    cli::{AgentReportKind, SharedArgs, WeekDay},
    loader,
};

/// One date, agent and model with its totals, small enough to publish and
/// merge as a per-machine snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncUsageRow {
    pub date: String,
    pub agent: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
    pub cost: f64,
}

/// Flattens the unified daily report of every detected agent.
pub fn collect_sync_rows(shared: &SharedArgs) -> Result<Vec<SyncUsageRow>> {
    let result = loader::load_rows(
        AgentReportKind::Daily,
        shared,
        &BTreeMap::new(),
        WeekDay::Monday,
    )?;
    crate::emit_diagnostics(&result.diagnostics, shared, &BTreeMap::new());
    Ok(result
        .rows
        .iter()
        .flat_map(|row| {
            row.agent_breakdowns()
                .unwrap_or_default()
                .iter()
                .flat_map(|agent| {
                    agent
                        .model_breakdowns
                        .iter()
                        .filter(|model| model.total_tokens() > 0)
                        .map(|model| SyncUsageRow {
                            date: row.period.clone(),
                            agent: agent.agent.to_string(),
                            model: model.model_name.clone(),
                            input_tokens: model.input_tokens,
                            output_tokens: model.output_tokens,
                            cache_creation_tokens: model.cache_creation_tokens,
                            cache_read_tokens: model.cache_read_tokens,
                            cost: model.cost,
                        })
                })
        })
        .collect())
}
