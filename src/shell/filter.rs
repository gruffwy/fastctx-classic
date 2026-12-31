//! Match foreground lines before the bounded response ring can evict them.

use super::encoding::{EncodedLine, OutputEncoding, decode_filter_line};
use super::jobs::excerpt;
use super::normalize::NormalizedLine;
use super::output::{budget_too_small_message, compose_response_with_tail, plural};
use crate::budget::{TokenBudget, estimate_tokens};
use crate::model::ToolResponse;
use regex::Regex;

const MAX_HITS: usize = 50;
pub(super) const FAILURE_TAIL: usize = 3;

pub(super) struct RunFilter {
    regex: Regex,
    encoding: Option<OutputEncoding>,
    hits: Vec<String>,
    matches: u64,
    skipped: u64,
    malformed: bool,
    clipped: bool,
}

impl RunFilter {
    pub(super) fn new(pattern: &str, encoding: Option<OutputEncoding>) -> Result<Self, String> {
        if pattern.is_empty() || pattern.len() > 4096 {
            return Err("filter must contain between 1 and 4096 bytes.".into());
        }
        let regex =
            Regex::new(pattern).map_err(|error| format!("Invalid filter regex: {error}"))?;
        Ok(Self {
            regex,
            encoding,
            hits: Vec::new(),
            matches: 0,
            skipped: 0,
            malformed: false,
            clipped: false,
        })
    }

    pub(super) fn observe(&mut self, seq: u64, line: &NormalizedLine) {
        if line.raw_truncated {
            // A prefix would make end anchors produce false positives.
            self.skipped += 1;
            return;
        }
        let (text, malformed) = decode_filter_line(
            EncodedLine {
                bytes: &line.bytes,
                total_bytes: line.total_bytes,
                stream_encoding: line.stream_encoding,
                legacy_text: None,
                known_truncated: false,
            },
            self.encoding,
        );
        self.malformed |= malformed;
        if let Some(found) = self.regex.find(&text) {
            self.matches += 1;
            if self.hits.len() < MAX_HITS {
                let snippet = excerpt(&text, found.start());
                self.clipped |= snippet != text;
                self.hits.push(format!("> {seq}: {snippet}"));
            }
        }
    }

    pub(super) fn needs_tail(&self, exit_code: i32, timeout_ms: Option<u64>) -> bool {
        self.matches == 0 && (exit_code != 0 || timeout_ms.is_some())
    }

    pub(super) fn needs_log(&self, total: u64) -> bool {
        self.malformed || self.clipped || self.hits.len() as u64 != total
    }

    pub(super) fn render(
        &self,
        total: u64,
        exit_code: i32,
        timeout_ms: Option<u64>,
        tail: &[String],
        notes: Option<&str>,
        budget: TokenBudget,
    ) -> (ToolResponse, bool) {
        let outcome = match timeout_ms {
            Some(ms) => format!("timed out after {ms} ms and the process tree was killed"),
            None => format!("exited {exit_code}"),
        };
        let fallback = !tail.is_empty();
        let fallback_lines;
        let lines = if fallback {
            fallback_lines = tail
                .iter()
                .rev()
                .enumerate()
                .map(|(i, line)| format!("  {}: {}", total - i as u64, excerpt(line, 0)))
                .rev()
                .collect::<Vec<_>>();
            &fallback_lines
        } else {
            &self.hits
        };
        let mut detail = String::new();
        if self.skipped > 0 {
            detail.push_str(&format!(
                " Skipped {} {} over 64 KiB.",
                self.skipped,
                plural(self.skipped, "line", "lines")
            ));
        }
        if self.malformed {
            detail.push_str(" Some bytes could not be decoded.");
        }
        if self.clipped {
            detail.push_str(" Long matches excerpted.");
        }
        let candidate = |count: usize| {
            let mut status = format!(
                "{outcome}; {} matching {} out of {total}.",
                self.matches,
                plural(self.matches, "line", "lines")
            );
            let shown = if fallback {
                if count > 0 {
                    status.push_str(&format!(
                        " Showing {count} unfiltered tail {}.",
                        plural(count as u64, "line", "lines")
                    ));
                }
                &lines[lines.len() - count..]
            } else {
                if (count as u64) < self.matches {
                    status.push_str(&format!(" Showing first {count}."));
                }
                &lines[..count]
            };
            let partial = timeout_ms.is_some()
                || !detail.is_empty()
                || (!fallback && (count as u64) < self.matches);
            let kind = if partial { "Partial" } else { "Complete" };
            compose_response_with_tail(None, shown, notes, &format!("({kind}: {status}{detail})"))
        };
        let mut low = 0;
        let mut high = lines.len();
        let mut best = None;
        while low <= high {
            let count = low + (high - low) / 2;
            let response = candidate(count);
            if estimate_tokens(&response) <= budget.value {
                best = Some(response);
                low = count + 1;
            } else if count == 0 {
                break;
            } else {
                high = count - 1;
            }
        }
        let complete = low > lines.len();
        (
            best.map(ToolResponse::text)
                .unwrap_or_else(|| ToolResponse::error(budget_too_small_message(budget))),
            complete,
        )
    }
}
