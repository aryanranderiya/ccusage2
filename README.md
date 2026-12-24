# ccusage2

Token usage and cost of Claude Code, OpenCode, Codex and Antigravity, per day, week or month. Written in [Blood](https://github.com/anomalyco/blood).

```sh
ccusage2                       # every day, grouped by agent and model
ccusage2 --last 7
ccusage2 monthly opencode
ccusage2 weekly --since 2026-12-01 --json
```

## Why it is fast

Each run checks which files changed and reads only what was appended to them. Every message is stored once in an index in `~/.cache/ccusage2`, and the totals are updated as messages arrive.

On 10 GB of Claude Code logs and a 2.5 GB OpenCode database, on a busy M5 MacBook:

| | Time | Peak memory |
| --- | --- | --- |
| First run | about 50 s | 10 MB |
| Later runs | 30 ms | 3 MB |

The index takes 40 MB of disk. Deleting `~/.cache/ccusage2` is safe: the next run rebuilds it from the logs that still exist. Until then, usage from logs an agent has deleted keeps counting.

## Prices

Prices come from [LiteLLM](https://github.com/BerriAI/litellm), then [models.dev](https://models.dev). OpenCode names its provider, so its messages use that provider's own models.dev rates. They are renewed once a day in the background, and at once when a new model appears. A cost OpenCode recorded itself is used as is. Free models cost $0; a model neither catalogue lists is named under the report.

## Install

Needs macOS on Apple silicon or Linux, Clang 16 or later, and Blood 0.0.22.

```sh
blood build -o ccusage2.bin
install -m 755 ccusage2.bin ~/.local/bin/ccusage2
```

Use `install`, not `cp`: macOS kills a binary that is overwritten in place.

## History

This began as a fork of [ccusage](https://github.com/ccusage/ccusage), whose counting rules it follows. The Rust version, with more agents and the `session`, `blocks`, `statusline` and `sync` commands, is on the [`rust`](https://github.com/aryanranderiya/ccusage2/tree/rust) branch.
