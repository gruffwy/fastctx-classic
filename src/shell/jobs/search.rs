//! Read-only search over one retained job log snapshot.

use super::{JobManager, missing_job_text, store};
use crate::budget::{TokenBudget, estimate_tokens};
use crate::model::ToolResponse;
use crate::shell::JobSearchRequest;
use crate::shell::encoding::{OutputEncoding, decode_job_search_line, validate_output_encoding};
use crate::shell::output::{budget_too_small_message, global_token_budget};
use regex::RegexBuilder;

const SCAN_LINES: u64 = 100_000;
const SCAN_BYTES: usize = 16 * 1024 * 1024;
const READ_LINES: usize = 512;
const READ_BYTES: usize = 512 * 1024;
const EXCERPT_CHARS: usize = 240;

struct Hit {
    seq: u64,
    excerpt: String,
}

impl JobManager {
    pub(crate) fn search(
        &self,
        request: &JobSearchRequest,
        cancelled: impl Fn() -> bool,
    ) -> ToolResponse {
        match self.search_log(request, cancelled) {
            Ok(text) => ToolResponse::text(text),
            Err(error) => ToolResponse::error(error),
        }
    }

    fn search_log(
        &self,
        request: &JobSearchRequest,
        cancelled: impl Fn() -> bool,
    ) -> Result<String, String> {
        if request.pattern.is_empty() || request.pattern.len() > 4096 {
            return Err("pattern must contain between 1 and 4096 bytes.".into());
        }
        let limit = request.limit.unwrap_or(10);
        if !(1..=50).contains(&limit) {
            return Err("limit must be between 1 and 50.".into());
        }
        let context = request.context.unwrap_or(1);
        if context > 3 {
            return Err("context must be between 0 and 3.".into());
        }
        let pattern = if request.literal {
            regex::escape(&request.pattern)
        } else {
            request.pattern.clone()
        };
        let regex = RegexBuilder::new(&pattern)
            .build()
            .map_err(|error| format!("Invalid regex pattern: {error}"))?;
        let explicit = request
            .encoding
            .as_deref()
            .map(validate_output_encoding)
            .transpose()?;
        let budget = global_token_budget()?;
        check_cancelled(&cancelled)?;
        let paths = self.paths()?;
        let record = store::find_record(&paths.jobs_dir, &request.job_id)?
            .ok_or_else(|| missing_job_text(&request.job_id))?;
        let default_encoding = record
            .meta
            .encoding
            .as_deref()
            .map(validate_output_encoding)
            .transpose()
            .map_err(|error| {
                format!(
                    "Cannot read job {}: invalid stored encoding ({error})",
                    record.id
                )
            })?;
        let encoding = explicit.or(default_encoding);
        let mut log = store::open_log(&record)?;
        let mut page = SearchPage {
            job_id: &record.id,
            snapshot_end: log.total_lines(),
            scanned_through: request.after_seq.min(log.total_lines()),
            running: record.status.is_running(),
            missing: log.had_irretrievable_loss()
                || log.capture_error.is_some()
                || log.output_truncation.is_some(),
            long_lines: false,
            malformed: false,
            hits: Vec::new(),
        };
        let mut first = request.after_seq.saturating_add(1).max(log.oldest_seq());
        let last = page.snapshot_end.min(first.saturating_add(SCAN_LINES - 1));
        let mut scanned_bytes = 0_usize;
        if first <= last {
            page.scanned_through = first - 1;
        }

        'scan: while first <= last {
            check_cancelled(&cancelled)?;
            let batch = log.read_prefix_bounded(first, last, READ_LINES, READ_BYTES)?;
            for line in batch.lines {
                check_cancelled(&cancelled)?;
                if scanned_bytes >= SCAN_BYTES {
                    break 'scan;
                }
                page.missing |= line.seq > page.scanned_through.saturating_add(1);
                page.scanned_through = line.seq;
                scanned_bytes = scanned_bytes.saturating_add(line.bytes.len());
                if line.known_truncated {
                    page.long_lines = true;
                    continue;
                }
                let (decoded, malformed) = decode_job_search_line(line.encoded_line(), encoding);
                page.malformed |= malformed;
                if let Some(found) = regex.find(&decoded) {
                    let excerpt = match_excerpt(
                        &mut log,
                        line.seq,
                        &decoded,
                        found.start(),
                        context,
                        encoding,
                    )?;
                    page.hits.push(Hit {
                        seq: line.seq,
                        excerpt,
                    });
                    if page.hits.len() == limit {
                        break 'scan;
                    }
                }
            }
            if batch.complete {
                page.missing |= page.scanned_through < last;
                page.scanned_through = last;
                break;
            }
            first = page.scanned_through.saturating_add(1);
        }
        page.render(budget)
    }
}

fn check_cancelled(cancelled: &impl Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        Err("The job search was cancelled.".into())
    } else {
        Ok(())
    }
}

fn match_excerpt(
    log: &mut store::LogView,
    seq: u64,
    decoded: &str,
    start: usize,
    context: usize,
    encoding: Option<OutputEncoding>,
) -> Result<String, String> {
    let matching = format!("> {seq}: {}", excerpt(decoded, start));
    if context == 0 {
        return Ok(matching);
    }
    let first = seq.saturating_sub(context as u64).max(log.oldest_seq());
    let last = seq.saturating_add(context as u64).min(log.total_lines());
    let lines = log.read_prefix_bounded(first, last, context * 2 + 1, READ_BYTES)?;
    let mut rendered = Vec::new();
    for line in lines.lines {
        if line.seq == seq {
            rendered.push(matching.clone());
        } else {
            let (decoded, _) = decode_job_search_line(line.encoded_line(), encoding);
            rendered.push(format!("  {}: {}", line.seq, excerpt(&decoded, 0)));
        }
    }
    Ok(rendered.join("\n"))
}

pub(in crate::shell) fn excerpt(line: &str, anchor: usize) -> String {
    let start = line[..anchor]
        .char_indices()
        .rev()
        .take(64)
        .last()
        .map_or(0, |(offset, _)| offset);
    let tail = &line[start..];
    let end = tail
        .char_indices()
        .nth(EXCERPT_CHARS)
        .map_or(tail.len(), |(offset, _)| offset);
    let before = if start > 0 { "…" } else { "" };
    let after = if end < tail.len() { "…" } else { "" };
    format!("{before}{}{after}", &tail[..end])
}

struct SearchPage<'a> {
    job_id: &'a str,
    snapshot_end: u64,
    scanned_through: u64,
    running: bool,
    missing: bool,
    long_lines: bool,
    malformed: bool,
    hits: Vec<Hit>,
}

impl SearchPage<'_> {
    fn render(&self, budget: TokenBudget) -> Result<String, String> {
        let minimum = usize::from(!self.hits.is_empty());
        for count in (minimum..=self.hits.len()).rev() {
            let shown = &self.hits[..count];
            let through = if count < self.hits.len() {
                shown[count - 1].seq
            } else {
                self.scanned_through
            };
            let mut lines = shown
                .iter()
                .map(|hit| hit.excerpt.as_str())
                .collect::<Vec<_>>();
            if self.missing {
                lines.push("(Note: parts of the original job output are unavailable.)");
            }
            if self.long_lines {
                lines.push("(Note: lines exceeding the per-line read limit were skipped. Search the raw log for those lines if available.)");
            }
            if self.malformed {
                lines.push("(Note: some bytes could not be decoded. Retry with the source encoding if needed.)");
            }
            let status = if self.running { "; job running" } else { "" };
            let summary = format!(
                "job {}: {count} matching line(s); searched through line {through} of {}{status}",
                self.job_id, self.snapshot_end
            );
            let terminal = if through < self.snapshot_end {
                format!("(Partial: {summary}. Continue with after_seq={through}.)")
            } else {
                format!("(Complete: {summary}.)")
            };
            lines.push(&terminal);
            let response = lines.join("\n");
            if estimate_tokens(&response) <= budget.value {
                return Ok(response);
            }
        }
        Err(budget_too_small_message(budget))
    }
}
