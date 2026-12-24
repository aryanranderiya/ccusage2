use ccusage_adapter_common::rows::SourceRow;
use ccusage_core::short_model_name;

use super::{table::all_report_title, totals};
use crate::{
    Result,
    cli::{AgentReportKind, SharedArgs},
    color, format_currency, print_box_title, print_estimated_pricing_notes_for_models,
    print_missing_pricing_warnings_for_models,
    types::ReportRow,
};

/// Unified reports carry an Agent column, so per-row model labels drop their
/// `[store] ` prefixes ("[pi] deepseek-v4-flash" -> "deepseek-v4-flash") and
/// spend that width on the model name instead.
fn strip_store_prefix(model: &str) -> &str {
    let Some(rest) = model.strip_prefix('[') else {
        return model;
    };
    match rest.split_once(']') {
        Some((_, after)) => after.strip_prefix(' ').unwrap_or(after),
        None => model,
    }
}

/// One day's worth of summary data.
struct SummaryDay {
    label: String,
    total_cost: f64,
    agents: Vec<SummaryAgent>,
}

struct SummaryAgent {
    name: String,
    total_cost: f64,
    models: Vec<SummaryModel>,
}

struct SummaryModel {
    name: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cost: f64,
}

/// One styled run of text in a summary line.
#[derive(Clone)]
struct SummaryCell {
    text: String,
    color: CellColor,
}

#[derive(Clone, Copy, PartialEq)]
enum CellColor {
    Plain,
    Grey,
    Bold,
    Green,
    Blue,
    CyanBold,
}

fn cache_segment(read: u64, creation: u64) -> String {
    if creation > 0 {
        format!(
            "cached +{} / {}",
            short_tokens(creation),
            short_tokens(read)
        )
    } else {
        format!("cached {}", short_tokens(read))
    }
}

fn visible_models(agent: &SourceRow) -> impl Iterator<Item = &crate::ModelBreakdown> {
    agent.model_breakdowns.iter().filter(|model| {
        model.input_tokens
            + model.output_tokens
            + model.cache_read_tokens
            + model.cache_creation_tokens
            > 0
    })
}

fn day_total_tokens(day: &SummaryDay) -> u64 {
    day.agents
        .iter()
        .flat_map(|agent| &agent.models)
        .map(|m| m.input + m.output + m.cache_read + m.cache_write)
        .sum()
}

fn day_all_tokens(days: &[SummaryDay]) -> u64 {
    days.iter().map(|day| day_total_tokens(day)).sum()
}

type SummaryLine = Option<Vec<SummaryCell>>;

/// Cell-aware composer: `left`/`right` are fixed colored cell groups, the
/// middle is produced by `make_mid` at whatever width remains (never below
/// `min_mid`; longer content truncates). Concatenation is exactly `width`.
fn compose_row_cells(
    left: &[SummaryCell],
    right: &[SummaryCell],
    min_mid: usize,
    width: usize,
    make_mid: impl Fn(usize) -> Vec<SummaryCell>,
) -> Vec<SummaryCell> {
    fn visible(cells: &[SummaryCell]) -> usize {
        cells.iter().map(|cell| cell.text.chars().count()).sum()
    }
    let left_w = visible(left);
    let right_w = visible(right);
    let gaps = 2usize; // one space on each side of the middle
    let mid_width = width
        .saturating_sub(left_w + right_w + gaps)
        .max(min_mid.min(width));
    let mut out = left.to_vec();
    out.push(SummaryCell {
        text: " ".to_string(),
        color: CellColor::Plain,
    });
    out.extend(make_mid(mid_width));
    out.push(SummaryCell {
        text: " ".to_string(),
        color: CellColor::Plain,
    });
    out.extend(right.to_vec());
    out
}

/// Renders the summary body as styled cell rows (None = blank separator
/// line). Column widths are measured from PLAIN text first, then colors are
/// attached to fixed-width padded cells, so rails align identically on
/// every row regardless of terminal color support.
fn summary_body_lines(days: &[SummaryDay], width: usize) -> Vec<SummaryLine> {
    let all_models: Vec<&SummaryModel> = days
        .iter()
        .flat_map(|day| day.agents.iter())
        .flat_map(|agent| agent.models.iter())
        .collect();

    let name_width = all_models
        .iter()
        .map(|model| model.name.len())
        .max()
        .unwrap_or(6)
        .clamp(6, 28);
    let in_width = all_models
        .iter()
        .map(|model| format!("in {}", short_tokens(model.input)).len())
        .max()
        .unwrap_or(4)
        .clamp(4, 10);
    let out_width = all_models
        .iter()
        .map(|model| format!("out {}", short_tokens(model.output)).len())
        .max()
        .unwrap_or(4)
        .clamp(4, 11);
    let money_width = all_models
        .iter()
        .map(|model| format_currency(model.cost).len())
        .chain(
            days.iter()
                .flat_map(|day| day.agents.iter())
                .map(|agent| format_currency(agent.total_cost).len()),
        )
        .chain(days.iter().map(|day| format_currency(day.total_cost).len()))
        .chain(std::iter::once(
            format_currency(days.iter().map(|day| day.total_cost).sum()).len(),
        ))
        .max()
        .unwrap_or(8)
        .clamp(8, 13);
    let tokens_of = |agent: &SummaryAgent| -> u64 {
        agent
            .models
            .iter()
            .map(|m| m.input + m.output + m.cache_read + m.cache_write)
            .sum::<u64>()
    };
    let tokens_width = all_models
        .iter()
        .map(|model| {
            short_tokens(model.input + model.output + model.cache_read + model.cache_write).len()
        })
        .chain(
            days.iter()
                .flat_map(|day| day.agents.iter())
                .map(|agent| short_tokens(tokens_of(agent)).len()),
        )
        .chain(
            days.iter()
                .map(|day| short_tokens(day_total_tokens(day)).len()),
        )
        .chain(std::iter::once(short_tokens(day_all_tokens(days)).len()))
        .max()
        .unwrap_or(6)
        .clamp(6, 10);

    // Cell constructors — pad from plain widths, attach color last.
    let cell = |text: String, color: CellColor| SummaryCell { text, color };
    let grey = |text: String| cell(text, CellColor::Grey);
    let bold = |text: String| cell(text, CellColor::Bold);
    let green_cell = |c: SummaryCell| SummaryCell {
        color: CellColor::Green,
        ..c
    };
    let cyan_date = |text: String| cell(text, CellColor::CyanBold);
    let pad_left = |text: String, w: usize, color: CellColor| {
        let padding = w.saturating_sub(text.chars().count());
        cell(format!("{}{}", " ".repeat(padding), text), color)
    };

    let mut lines: Vec<SummaryLine> = Vec::new();
    for (index, day) in days.iter().enumerate() {
        if index > 0 {
            lines.push(None);
        }
        // Day header: cyan date, thin rule, blue totals on the rails.
        let label = format!(" {}", day.label);
        let right = vec![
            pad_left(
                short_tokens(day_total_tokens(day)),
                tokens_width,
                CellColor::Blue,
            ),
            cell(" ".to_string(), CellColor::Plain),
            green_cell(pad_left(
                format_currency(day.total_cost),
                money_width,
                CellColor::Green,
            )),
        ];
        lines.push(Some(compose_row_cells(
            &[cyan_date(label)],
            &right,
            3,
            width,
            |mid_width| vec![grey("─".repeat(mid_width))],
        )));
        // Blank under the date separates header from agents.
        lines.push(None);

        for (agent_index, agent) in day.agents.iter().enumerate() {
            if agent_index > 0 {
                lines.push(None);
            }
            let right = vec![
                pad_left(
                    short_tokens(tokens_of(agent)),
                    tokens_width,
                    CellColor::Blue,
                ),
                cell(" ".to_string(), CellColor::Plain),
                green_cell(pad_left(
                    format_currency(agent.total_cost),
                    money_width,
                    CellColor::Green,
                )),
            ];
            lines.push(Some(compose_row_cells(
                &[bold(format!("   {}", agent.name))],
                &right,
                3,
                width,
                |mid_width| vec![grey(".".repeat(mid_width))],
            )));
            for model in &agent.models {
                let left = vec![cell(
                    format!(
                        "      {:<nw$} {:>iw$} {:>ow$}",
                        model.name,
                        format!("in {}", short_tokens(model.input)),
                        format!("out {}", short_tokens(model.output)),
                        nw = name_width,
                        iw = in_width,
                        ow = out_width,
                    ),
                    CellColor::Plain,
                )];
                let right = vec![
                    pad_left(
                        short_tokens(
                            model.input + model.output + model.cache_read + model.cache_write,
                        ),
                        tokens_width,
                        CellColor::Blue,
                    ),
                    cell(" ".to_string(), CellColor::Plain),
                    green_cell(pad_left(
                        format_currency(model.cost),
                        money_width,
                        CellColor::Green,
                    )),
                ];
                let cache_text = cache_segment(model.cache_read, model.cache_write);
                lines.push(Some(compose_row_cells(
                    &left,
                    &right,
                    0,
                    width,
                    |mid_width| {
                        // Cache fills the middle minus a fixed 3-space gap
                        // before the tokens rail; truncates when narrow.
                        let cell_width = mid_width.saturating_sub(3);
                        if cell_width == 0 {
                            // No room for cache text; keep only the gap.
                            return vec![
                                grey(String::new()),
                                SummaryCell {
                                    text: "   ".to_string(),
                                    color: CellColor::Plain,
                                },
                            ];
                        }
                        let mut text = cache_text.clone();
                        if text.chars().count() > cell_width {
                            let keep = cell_width - 1;
                            text = format!("~{}", &text[text.len() - keep..]);
                        }
                        let pad = cell_width - text.chars().count();
                        vec![
                            grey(" ".repeat(pad)),
                            grey(text),
                            SummaryCell {
                                text: "   ".to_string(),
                                color: CellColor::Plain,
                            },
                        ]
                    },
                )));
            }
        }
    }

    // Grand total footer.
    let meta = format!("{} days", days.len());
    let right = vec![
        pad_left(
            short_tokens(day_all_tokens(days)),
            tokens_width,
            CellColor::Blue,
        ),
        cell(" ".to_string(), CellColor::Plain),
        green_cell(pad_left(
            format_currency(days.iter().map(|d| d.total_cost).sum()),
            money_width,
            CellColor::Green,
        )),
    ];
    lines.push(None);
    lines.push(Some(compose_row_cells(
        &[bold(format!("  TOTAL  {meta}"))],
        &right,
        3,
        width,
        |mid_width| vec![grey("─".repeat(mid_width))],
    )));

    lines
}

/// Collects the loaded report into summary sections and prints the TTY view.
pub(crate) fn print_summary_view(
    rows: &[ReportRow],
    kind: AgentReportKind,
    shared: &SharedArgs,
    detected_agents: &[&'static str],
) -> Result<()> {
    print_box_title(&all_report_title(kind, detected_agents), shared)?;
    if rows.is_empty() {
        ccusage_core::errln!("No usage data found.");
        return Ok(());
    }

    let days: Vec<SummaryDay> = rows
        .iter()
        .map(|row| SummaryDay {
            label: humanize_period(&row.period),
            total_cost: row.total_cost,
            agents: row
                .agent_breakdowns()
                .unwrap_or_default()
                .iter()
                .map(|agent| SummaryAgent {
                    name: strip_store_prefix(agent.agent).to_string(),
                    total_cost: agent.total_cost,
                    models: visible_models(agent)
                        .map(|model| SummaryModel {
                            name: short_model_name(strip_store_prefix(&model.model_name)),
                            input: model.input_tokens,
                            output: model.output_tokens,
                            cache_read: model.cache_read_tokens,
                            cache_write: model.cache_creation_tokens,
                            cost: model.cost,
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();

    let width = crate::terminal_width().clamp(72, 124);
    let lines = summary_body_lines(&days, width);

    let paint = |cell: &SummaryCell| match cell.color {
        CellColor::Plain => cell.text.clone(),
        CellColor::Grey => color(shared, cell.text.clone(), crate::Color::Grey),
        CellColor::Bold => color(shared, cell.text.clone(), crate::Color::Bold),
        CellColor::Green => color(shared, cell.text.clone(), crate::Color::Green),
        CellColor::Blue => color(shared, cell.text.clone(), crate::Color::Blue),
        CellColor::CyanBold => color(shared, cell.text.clone(), crate::Color::CyanBold),
    };

    for line in lines {
        match line {
            Some(cells) => {
                let rendered: String = cells.iter().map(|cell| paint(cell)).collect();
                ccusage_core::outln!("{rendered}")?;
            }
            None => ccusage_core::outln!()?,
        }
    }
    let totals = totals(rows);
    print_missing_pricing_warnings_for_models(
        totals.unpriced_models.iter().map(String::as_str),
        shared.offline,
    );
    print_estimated_pricing_notes_for_models(totals.estimated_models.iter().map(String::as_str));
    Ok(())
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn humanize_period(period: &str) -> String {
    if period.len() == 10 && period.as_bytes()[4] == b'-' {
        let month = period.get(5..7).and_then(|m| m.parse::<usize>().ok());
        let day = period.get(8..10).unwrap_or("");
        if let Some(month) = month.filter(|m| (1..=12).contains(m)) {
            return format!("{} {}", MONTHS[month - 1], day);
        }
    }
    period.to_string()
}

fn short_tokens(tokens: u64) -> String {
    let value = tokens as f64;
    if tokens >= 1_000_000_000 {
        format!("{:.2}B", value / 1e9)
    } else if tokens >= 1_000_000 {
        let mut text = format!("{:.2}", value / 1e6);
        if text.ends_with("00") {
            text.truncate(text.len() - 3);
        } else if text.ends_with('0') {
            text.truncate(text.len() - 1);
        }
        format!("{text}M")
    } else if tokens >= 1_000 {
        format!("{:.0}k", value / 1e3)
    } else {
        format!("{tokens}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_lines(days: &[SummaryDay], width: usize) -> Vec<String> {
        let rows = summary_body_lines(days, width);
        let lines = rows
            .iter()
            .map(|row| {
                row.as_ref()
                    .map(|cells| cells.iter().map(|c| c.text.clone()).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        lines
    }

    fn sample_days() -> Vec<SummaryDay> {
        vec![
            SummaryDay {
                label: "Aug 21".into(),
                total_cost: 87.56,
                agents: vec![
                    SummaryAgent {
                        name: "claude".into(),
                        total_cost: 54.52,
                        models: vec![
                            SummaryModel {
                                name: "opus-5".into(),
                                input: 668,
                                output: 197_000,
                                cache_read: 61_750_000,
                                cache_write: 918_000,
                                cost: 44.99,
                            },
                            SummaryModel {
                                name: "sonnet-5".into(),
                                input: 506,
                                output: 190_000,
                                cache_read: 16_240_000,
                                cache_write: 1_750_000,
                                cost: 9.53,
                            },
                        ],
                    },
                    SummaryAgent {
                        name: "fx".into(),
                        total_cost: 31.84,
                        models: vec![SummaryModel {
                            name: "zai/glm-5.2".into(),
                            input: 15_620_000,
                            output: 223_000,
                            cache_read: 12_300_000,
                            cache_write: 0,
                            cost: 25.40,
                        }],
                    },
                    SummaryAgent {
                        name: "pi".into(),
                        total_cost: 0.0,
                        models: vec![SummaryModel {
                            name: "ox-alpha-free".into(),
                            input: 5_940_000,
                            output: 590_000,
                            cache_read: 193_520_000,
                            cache_write: 0,
                            cost: 0.0,
                        }],
                    },
                ],
            },
            SummaryDay {
                label: "Aug 22".into(),
                total_cost: 1234.56,
                agents: vec![SummaryAgent {
                    name: "prime".into(),
                    total_cost: 1.21,
                    models: vec![SummaryModel {
                        name: "muse-spark-1.2-contributor".into(),
                        input: 10_300_000,
                        output: 169_000,
                        cache_read: 71_600_000,
                        cache_write: 0,
                        cost: 1.21,
                    }],
                }],
            },
        ]
    }

    #[test]
    fn grid_holds_across_widths() {
        let days = sample_days();
        for width in [72usize, 84, 96, 104, 116, 124] {
            let lines = plain_lines(&days, width);
            let bad: Vec<usize> = lines
                .iter()
                .filter(|line| !line.is_empty())
                .map(|line| line.chars().count())
                .filter(|len| *len != width)
                .collect();
            assert!(
                bad.is_empty(),
                "width {width}: lines off grid by {:?}",
                bad.iter()
                    .map(|len| *len as isize - width as isize)
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn money_sits_flush_on_the_rail() {
        let raw = summary_body_lines(&sample_days(), 104);
        let lines: Vec<String> = raw
            .iter()
            .map(|row| {
                row.as_ref()
                    .map(|cells| cells.iter().map(|c| c.text.clone()).collect::<String>())
                    .unwrap_or_default()
            })
            .collect();
        let money_lines: Vec<&String> = lines.iter().filter(|line| line.contains('$')).collect();
        assert!(money_lines.len() >= 9);
        // Fixed width (asserted fully below) plus no trailing padding means
        // every dollar figure ends on exactly the same terminal column.
        for line in &money_lines {
            assert!(
                !line.ends_with(' '),
                "trailing padding breaks the money rail: {line:?}"
            );
            let dollars = line.chars().filter(|ch| *ch == '$').count();
            assert_eq!(dollars, 1, "stray second money figure: {line:?}");
        }
    }

    #[test]
    fn token_columns_align_across_all_model_rows() {
        let raw = summary_body_lines(&sample_days(), 104);
        let lines: Vec<String> = raw
            .iter()
            .map(|row| {
                row.as_ref()
                    .map(|cells| cells.iter().map(|c| c.text.clone()).collect::<String>())
                    .unwrap_or_default()
            })
            .collect();
        let model_rows: Vec<&String> = lines.iter().filter(|line| line.contains(" out ")).collect();
        assert!(model_rows.len() >= 4, "expected model rows");
        let out_cols: Vec<usize> = model_rows
            .iter()
            .map(|line| {
                line.chars()
                    .collect::<Vec<char>>()
                    .windows(4)
                    .position(|w| w == ['o', 'u', 't', ' '])
                    .expect("out present")
            })
            .collect();
        assert!(
            out_cols.iter().all(|col| *col == out_cols[0]),
            "out cols: {out_cols:?}"
        );
        // Cache values must keep their magnitude suffix (guards an old
        // off-by-one that chopped the trailing character).
        for line in &model_rows {
            let cached_start = line.find("cached").expect("cached present");
            let cell = line[cached_start..].trim_end();
            let last = cell.chars().last().expect("non-empty cache cell");
            assert!(
                last.is_ascii_alphanumeric(),
                "cache cell truncated: {line:?}"
            );
        }
        // The strongest layout invariant: every rendered body line occupies
        // exactly `width` display columns, so any column anyone cares about
        // repeats identically down the screen.
        let widths: Vec<usize> = lines
            .iter()
            .filter(|line| !line.is_empty())
            .map(|line| line.chars().count())
            .collect();
        assert!(
            widths.iter().all(|w| *w == 104),
            "line widths vary: {widths:?}"
        );
    }
}
