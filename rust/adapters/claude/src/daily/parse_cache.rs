//! Parsed usage of transcripts that have not changed since an earlier report.
//! Only ids and token counts are stored; prices and dates are always computed.

use std::{
    borrow::Cow,
    collections::HashSet,
    fs,
    hash::Hasher,
    io,
    num::NonZeroU64,
    path::{Path, PathBuf},
    process,
    sync::{Arc, LazyLock},
    time::UNIX_EPOCH,
};

use rustc_hash::FxHasher;
use serde::{Deserialize, Serialize};

use ccusage_adapter_common::collect_files_with_extension;
use ccusage_core::{CacheCreationRaw, Diagnostics};

use super::ParsedUsage;
use crate::{
    Speed, TimestampMs, TokenUsageRaw,
    dedupe::{DedupKey, Request},
};

/// Reading a transcript below this size costs about as much as reading its cache.
const MIN_TRANSCRIPT_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct FileStamp {
    len: u64,
    modified_ns: u64,
}

impl FileStamp {
    fn of(path: &Path) -> io::Result<Self> {
        let metadata = fs::metadata(path)?;
        let modified = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        Ok(Self {
            len: metadata.len(),
            modified_ns: u64::try_from(modified.as_nanos()).map_err(io::Error::other)?,
        })
    }
}

/// Everything a cached parse depends on. The executable stands in for a format
/// version: a new build may parse differently, so it starts over.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Key<'a> {
    executable: FileStamp,
    transcript: FileStamp,
    #[serde(borrow)]
    path: Cow<'a, str>,
    #[serde(borrow)]
    session: Cow<'a, str>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct CachedUsage<'a>(
    i64,
    #[serde(borrow)] Cow<'a, str>,
    #[serde(borrow)] Option<Cow<'a, str>>,
    #[serde(borrow)] Option<Cow<'a, str>>,
    Option<NonZeroU64>,
    bool,
    [u64; 4],
    Option<bool>,
    Option<(u64, u64)>,
    #[serde(borrow)] Option<Cow<'a, str>>,
    // Bits, because decimal text need not give back the same f64.
    Option<u64>,
);

impl CachedUsage<'static> {
    pub(super) fn of(parsed: &ParsedUsage<'_>) -> Self {
        let owned = |text: &str| Cow::Owned(text.to_owned());
        let usage = &parsed.usage;
        Self(
            parsed.key.timestamp.as_millis(),
            owned(&parsed.key.session_id),
            parsed.key.message_id.as_deref().map(owned),
            parsed.key.request.id().map(owned),
            parsed.key.request.response(),
            parsed.is_sidechain,
            [
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_creation_input_tokens,
                usage.cache_read_input_tokens,
            ],
            usage.speed.map(|speed| matches!(speed, Speed::Fast)),
            usage
                .cache_creation
                .map(|split| (split.five_minute_tokens(), split.one_hour_tokens())),
            parsed.raw_model.as_deref().map(owned),
            parsed.cost_usd.map(f64::to_bits),
        )
    }
}

pub(super) struct RestoredUsage {
    pub(super) key: DedupKey,
    pub(super) is_sidechain: bool,
    pub(super) usage: TokenUsageRaw,
    pub(super) raw_model: Option<String>,
    pub(super) cost_usd: Option<f64>,
}

impl CachedUsage<'_> {
    fn restore(self, session: &mut Arc<str>) -> RestoredUsage {
        let Self(
            timestamp,
            session_id,
            message_id,
            request_id,
            response,
            is_sidechain,
            [input, output, cache_creation, cache_read],
            fast,
            split,
            raw_model,
            cost_bits,
        ) = self;
        if session.as_ref() != session_id {
            *session = Arc::from(session_id);
        }
        RestoredUsage {
            key: DedupKey {
                timestamp: TimestampMs::from_millis(timestamp),
                session_id: Arc::clone(session),
                message_id: message_id.map(|id| id.into_owned().into_boxed_str()),
                request: Request::new(request_id.map(Cow::into_owned), response),
            },
            is_sidechain,
            usage: TokenUsageRaw {
                input_tokens: input,
                output_tokens: output,
                cache_creation_input_tokens: cache_creation,
                cache_read_input_tokens: cache_read,
                speed: fast.map(|fast| if fast { Speed::Fast } else { Speed::Standard }),
                cache_creation: split
                    .map(|(short, long)| CacheCreationRaw::from_splits(short, long)),
            },
            raw_model: raw_model.map(Cow::into_owned),
            cost_usd: cost_bits.map(f64::from_bits),
        }
    }
}

/// The cache slot of one transcript, stamped before the transcript is read so
/// that lines appended during the read make the next report parse it again.
pub(super) struct Slot<'a> {
    file: PathBuf,
    key: Key<'a>,
}

impl<'a> Slot<'a> {
    pub(super) fn of(
        transcript: &'a Path,
        projects_root: Option<&Path>,
        session: &'a str,
    ) -> Option<Self> {
        static EXECUTABLE: LazyLock<Option<FileStamp>> =
            LazyLock::new(|| FileStamp::of(&std::env::current_exe().ok()?).ok());
        let stamp = FileStamp::of(transcript).ok()?;
        if stamp.len < MIN_TRANSCRIPT_BYTES {
            return None;
        }
        Some(Self {
            file: cache_dir(projects_root?)?.join(file_name(transcript)),
            key: Key {
                executable: (*EXECUTABLE)?,
                transcript: stamp,
                path: Cow::Borrowed(transcript.to_str()?),
                session: Cow::Borrowed(session),
            },
        })
    }

    pub(super) fn load(&self) -> Option<Vec<RestoredUsage>> {
        let content = fs::read(&self.file).ok()?;
        let (key, entries): (Key<'_>, Vec<CachedUsage<'_>>) =
            serde_json::from_slice(&content).ok()?;
        if key != self.key {
            return None;
        }
        let mut session = Arc::<str>::from(self.key.session.as_ref());
        Some(
            entries
                .into_iter()
                .map(|entry| entry.restore(&mut session))
                .collect(),
        )
    }

    /// The cache only saves time, so a report never fails on an unwritable one.
    pub(super) fn store(&self, entries: &[CachedUsage<'_>]) {
        let write = || -> io::Result<()> {
            if let Some(dir) = self.file.parent() {
                fs::create_dir_all(dir)?;
            }
            let staged = self.file.with_extension(process::id().to_string());
            fs::write(&staged, serde_json::to_vec(&(&self.key, entries))?)?;
            fs::rename(&staged, &self.file)
        };
        let _ = write();
    }
}

/// Drops the caches of transcripts a complete scan of these roots no longer found.
pub(super) fn prune<'a>(
    projects_roots: &[PathBuf],
    transcripts: impl Iterator<Item = &'a Path>,
    diagnostics: &Diagnostics,
) {
    let live = transcripts.map(file_name).collect::<HashSet<_>>();
    let mut cached = Vec::new();
    for dir in projects_roots
        .iter()
        .filter_map(|root| cache_dir(root))
        .filter(|dir| dir.is_dir())
    {
        collect_files_with_extension(&dir, "json", &mut cached, &diagnostics.isolated());
    }
    for file in cached {
        let name = file.file_name().and_then(|name| name.to_str());
        if !name.is_some_and(|name| live.contains(name)) {
            let _ = fs::remove_file(file);
        }
    }
}

/// One directory per projects root, so a report on another Claude directory
/// never prunes this one's caches.
fn cache_dir(projects_root: &Path) -> Option<PathBuf> {
    ccusage_core::cli::home::cache_dir()
        .map(|dir| dir.join("claude-usage").join(path_hash(projects_root)))
}

fn file_name(transcript: &Path) -> String {
    format!("{}.json", path_hash(transcript))
}

fn path_hash(path: &Path) -> String {
    let mut hasher = FxHasher::default();
    hasher.write(path.as_os_str().as_encoded_bytes());
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use ccusage_core::cost::PriceTable;
    use ccusage_test_support::{Environment, Fixture, fs_fixture};
    use jiff::tz::TimeZone;

    use super::*;
    use crate::daily::{read::read_daily_usage_file_with_diagnostics, record::ClaudeEntry};

    const TRANSCRIPT: &str = "projects/app/session-a.jsonl";

    fn usage_line(id: &str, input: u64, extra: &str) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-01-02T03:04:05.678Z","sessionId":"session-a","requestId":"req-{id}","costUSD":0.1{extra},"message":{{"id":"msg-{id}","model":"claude-opus-4-6","usage":{{"input_tokens":{input},"output_tokens":7,"cache_creation_input_tokens":30,"cache_read_input_tokens":4,"speed":"fast","cache_creation":{{"ephemeral_5m_input_tokens":10,"ephemeral_1h_input_tokens":20}}}}}}}}"#
        ) + "\n"
    }

    fn fixture(lines: &str) -> Fixture {
        let padding = format!(
            "{{\"type\":\"user\",\"text\":\"{}\"}}\n",
            "x".repeat(200_000)
        );
        fs_fixture!({ "projects/app/session-a.jsonl": format!("{padding}{lines}") })
    }

    fn read(fixture: &Fixture) -> (Vec<ClaudeEntry>, Diagnostics) {
        let diagnostics = Diagnostics::new("claude");
        let entries = Environment::with_var("XDG_CACHE_HOME", fixture.path("cache")).run(|| {
            read_daily_usage_file_with_diagnostics(
                &fixture.path(TRANSCRIPT),
                Some(&fixture.path("projects")),
                &TimeZone::UTC,
                PriceTable::Display,
                &diagnostics,
            )
        });
        (entries, diagnostics)
    }

    fn cache_file(fixture: &Fixture) -> PathBuf {
        fixture
            .path("cache/ccusage/claude-usage")
            .join(path_hash(&fixture.path("projects")))
            .join(file_name(&fixture.path(TRANSCRIPT)))
    }

    #[test]
    fn unchanged_transcript_is_answered_from_the_cache() {
        let fixture =
            fixture(&(usage_line("1", 100, "") + &usage_line("2", 200, r#","isSidechain":true"#)));
        let (parsed, _) = read(&fixture);
        let (cached, _) = read(&fixture);
        assert_eq!(parsed.len(), 2);
        assert_eq!(format!("{parsed:?}"), format!("{cached:?}"));

        let tampered = fs::read_to_string(cache_file(&fixture))
            .unwrap()
            .replace("[100,", "[999,");
        fs::write(cache_file(&fixture), tampered).unwrap();
        assert_eq!(read(&fixture).0[0].usage.input_tokens, 999);
    }

    #[test]
    fn appended_transcript_is_parsed_again() {
        let fixture = fixture(&usage_line("1", 100, ""));
        assert_eq!(read(&fixture).0.len(), 1);
        fs::File::options()
            .append(true)
            .open(fixture.path(TRANSCRIPT))
            .unwrap()
            .write_all(usage_line("2", 200, "").as_bytes())
            .unwrap();
        assert_eq!(read(&fixture).0.len(), 2);
        assert_eq!(read(&fixture).0.len(), 2);
    }

    #[test]
    fn transcript_with_skipped_records_reports_them_every_time() {
        let bad = usage_line("2", 200, "").replace("2026-01-02T03:04:05.678Z", "yesterday");
        let fixture = fixture(&(usage_line("1", 100, "") + &bad));
        for _ in 0..2 {
            let (entries, diagnostics) = read(&fixture);
            assert_eq!(entries.len(), 1);
            assert!(!diagnostics.is_empty());
        }
        assert!(!cache_file(&fixture).exists());
    }

    #[test]
    fn unreadable_cache_falls_back_to_the_transcript() {
        let fixture = fixture(&usage_line("1", 100, ""));
        read(&fixture);
        fs::write(cache_file(&fixture), "{").unwrap();
        assert_eq!(read(&fixture).0[0].usage.input_tokens, 100);
    }

    #[test]
    fn prune_drops_only_missing_transcripts_of_the_scanned_roots() {
        let fixture = fixture(&usage_line("1", 100, ""));
        read(&fixture);
        let orphan = cache_file(&fixture).with_file_name("0000000000000000.json");
        fs::write(&orphan, "[]").unwrap();
        let transcript = fixture.path(TRANSCRIPT);
        let prune_root = |root: &str, live: &[&Path]| {
            Environment::with_var("XDG_CACHE_HOME", fixture.path("cache")).run(|| {
                prune(
                    &[fixture.path(root)],
                    live.iter().copied(),
                    &Diagnostics::new("claude"),
                );
            });
        };
        prune_root("other-projects", &[]);
        assert!(orphan.exists());
        prune_root("projects", &[&transcript]);
        assert!(cache_file(&fixture).exists());
        assert!(!orphan.exists());
    }
}
