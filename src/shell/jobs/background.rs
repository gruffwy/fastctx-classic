//! In-memory per-server tracking for background status lines.

use super::model::{JobRecord, JobStatus};
use super::store;
use crate::background_status::{BackgroundEntry, BackgroundState, BackgroundStatus};
use crate::control::paths::ControlPaths;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

#[derive(Clone, Debug)]
struct TrackedJob {
    started_at: SystemTime,
    started_sort_key: u64,
    pending: Weak<()>,
}

/// Jobs explicitly known to one MCP session; clones share that session state.
#[derive(Clone, Debug, Default)]
pub(super) struct BackgroundTracker {
    jobs: Arc<Mutex<HashMap<String, TrackedJob>>>,
}

impl BackgroundTracker {
    pub(super) fn track_id(&self, job_id: &str, now: SystemTime) {
        let started_sort_key = system_time_nanos(now);
        self.jobs
            .lock()
            .unwrap()
            .entry(job_id.to_string())
            .or_insert(TrackedJob {
                started_at: now,
                started_sort_key,
                pending: Weak::new(),
            });
    }

    pub(super) fn track_record(&self, record: &JobRecord, now: SystemTime) {
        let tracked = tracked_start(record, now);
        self.jobs
            .lock()
            .unwrap()
            .entry(record.id.clone())
            .or_insert(tracked);
    }

    pub(super) fn remove(&self, job_id: &str) {
        self.jobs.lock().unwrap().remove(job_id);
    }

    pub(super) fn has_candidates(&self, exclude: Option<&str>) -> bool {
        self.jobs
            .lock()
            .unwrap()
            .keys()
            .any(|job_id| exclude != Some(job_id.as_str()))
    }

    pub(super) fn snapshot(
        &self,
        paths: &ControlPaths,
        exclude: Option<&str>,
        now: SystemTime,
        detailed: bool,
    ) -> Option<BackgroundStatus> {
        let tracked = self
            .jobs
            .lock()
            .unwrap()
            .iter()
            .filter(|(job_id, _)| exclude != Some(job_id.as_str()))
            .map(|(job_id, tracked)| (job_id.clone(), tracked.started_at))
            .collect::<Vec<_>>();
        if tracked.is_empty() {
            return None;
        }

        let mut entries = Vec::with_capacity(tracked.len());
        let mut missing = Vec::new();
        for (job_id, fallback) in tracked {
            match store::find_record(&paths.jobs_dir, &job_id) {
                Ok(Some(record)) => {
                    let start = tracked_start(&record, fallback);
                    let state = match &record.status {
                        JobStatus::Running => BackgroundState::Running,
                        JobStatus::Exited(exit) if exit.was_killed() => BackgroundState::Killed,
                        JobStatus::Exited(exit) => BackgroundState::Exited(exit.exit_code),
                        JobStatus::Interrupted => BackgroundState::Interrupted,
                    };
                    entries.push(BackgroundEntry {
                        job_id,
                        started_at: start.started_at,
                        started_sort_key: start.started_sort_key,
                        state,
                    });
                }
                Ok(None) => missing.push(job_id),
                Err(_) => {}
            }
        }
        if !missing.is_empty() {
            let mut jobs = self.jobs.lock().unwrap();
            for job_id in missing {
                jobs.remove(&job_id);
            }
        }
        if detailed {
            BackgroundStatus::render(entries, now)
        } else {
            self.compact(entries)
        }
    }

    fn compact(&self, mut entries: Vec<BackgroundEntry>) -> Option<BackgroundStatus> {
        let total = entries.len();
        entries.retain(|entry| entry.state != BackgroundState::Running);
        let running = total - entries.len();
        entries.sort_by(|a, b| {
            (
                a.state == BackgroundState::Exited(0),
                a.started_sort_key,
                &a.job_id,
            )
                .cmp(&(
                    b.state == BackgroundState::Exited(0),
                    b.started_sort_key,
                    &b.job_id,
                ))
        });
        // A dropped reply releases its reservations without consuming any notification.
        let ticket = Arc::new(());
        let mut jobs = self.jobs.lock().unwrap();
        entries.retain(|entry| {
            jobs.get(&entry.job_id)
                .is_some_and(|job| job.pending.upgrade().is_none())
        });
        let remaining = entries.len().saturating_sub(3);
        entries.truncate(3);
        let mut ids = Vec::new();
        for entry in &entries {
            jobs.get_mut(&entry.job_id).unwrap().pending = Arc::downgrade(&ticket);
            ids.push(entry.job_id.clone());
        }
        drop(jobs);
        let tracker = self.clone();
        BackgroundStatus::compact(&entries, running, remaining, move |summary| {
            let mut jobs = tracker.jobs.lock().unwrap();
            for id in ids.iter().take(if summary { 1 } else { ids.len() }) {
                if jobs
                    .get(id)
                    .is_some_and(|job| job.pending.ptr_eq(&Arc::downgrade(&ticket)))
                {
                    jobs.remove(id);
                }
            }
        })
    }
}

fn tracked_start(record: &JobRecord, fallback: SystemTime) -> TrackedJob {
    let nanos = if record.meta.started_at_unix_nanos > 0 {
        Some(record.meta.started_at_unix_nanos)
    } else {
        OffsetDateTime::parse(&record.meta.started_at, &Rfc3339)
            .ok()
            .and_then(|value| u64::try_from(value.unix_timestamp_nanos()).ok())
    };
    let Some(started_sort_key) = nanos else {
        return TrackedJob {
            started_at: fallback,
            started_sort_key: system_time_nanos(fallback),
            pending: Weak::new(),
        };
    };
    TrackedJob {
        started_at: UNIX_EPOCH
            .checked_add(Duration::from_nanos(started_sort_key))
            .unwrap_or(fallback),
        started_sort_key,
        pending: Weak::new(),
    }
}

fn system_time_nanos(value: SystemTime) -> u64 {
    value
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_nanos()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolResponse;
    use crate::background_status::BackgroundDecorator;
    use crate::budget::GLOBAL_TOKEN_BUDGET_ENV;

    #[test]
    fn concurrent_replies_reserve_only_visible_completions_and_retry_dropped_ones() {
        let tracker = BackgroundTracker::default();
        let now = SystemTime::now();
        let states = [
            BackgroundState::Exited(0),
            BackgroundState::Interrupted,
            BackgroundState::Killed,
            BackgroundState::Exited(3),
        ];
        let entries = states
            .into_iter()
            .enumerate()
            .map(|(index, state)| {
                let job_id = format!("j-{index}");
                tracker.track_id(&job_id, now);
                BackgroundEntry {
                    job_id,
                    started_at: now,
                    started_sort_key: index as u64,
                    state,
                }
            })
            .collect::<Vec<_>>();
        let pending = || {
            BackgroundDecorator::new(tracker.compact(entries.clone()), GLOBAL_TOKEN_BUDGET_ENV)
                .finish_pending(ToolResponse::text("message"))
        };
        let (first, dropped) = pending();
        let text = format!("{first:?}");
        assert!(
            text.contains("j-1 interrupted, j-2 killed, j-3 exited 3, 1 more finished"),
            "{text}"
        );
        let (second, receipt) = pending();
        assert!(format!("{second:?}").contains("j-0 exited 0"));
        receipt.unwrap()();
        assert!(tracker.compact(entries.clone()).is_none());
        drop(dropped);
        let (retry, receipt) = pending();
        assert!(format!("{retry:?}").contains("j-1 interrupted, j-2 killed, j-3 exited 3."));
        receipt.unwrap()();
        assert!(!tracker.has_candidates(None));
    }
}
