//! Private, bounded foreground logs. Only a published output.log is a retained run.

use super::output_log::{create_private_file, line_ending, stream_bom};
use crate::control::paths::ControlPaths;
use crate::edit::private_storage::{ensure_private_directory, open_lock_file, verify_directory};
use crate::paths::display_path;
use crate::shell::normalize::{NormalizedEvent, StreamEncoding};
use fs2::FileExt;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

const BUFFER_BYTES: usize = 64 * 1024;
const CAPTURE_BYTES: usize = 32 * 1024 * 1024;
const TOTAL_BYTES: u64 = 128 * 1024 * 1024;
const MAX_LOGS: usize = 128;
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
const PENDING: &str = "capture.tmp";
const LOG: &str = "output.log";

pub(in crate::shell) struct RunLogCapture {
    pub(in crate::shell) forced: bool,
    root: PathBuf,
    encoding: Option<StreamEncoding>,
    buffered: Vec<u8>,
    spool: Option<(BufWriter<File>, TempDir)>,
    length: usize,
    partial: bool,
    failed: bool,
}

impl RunLogCapture {
    pub(in crate::shell) fn new(paths: &ControlPaths, forced: bool) -> Self {
        Self {
            forced,
            root: paths.fastctx_dir.join("run-logs"),
            encoding: None,
            buffered: Vec::new(),
            spool: None,
            length: 0,
            partial: false,
            failed: false,
        }
    }

    pub(in crate::shell) fn budget_note(&self) -> String {
        log_note(&self.root.join("r-0a1b2c"), true)
    }

    pub(in crate::shell) fn reserve_if_forced(&mut self) -> Result<(), String> {
        if self.forced {
            self.spill()?;
        }
        Ok(())
    }

    pub(in crate::shell) fn append(&mut self, event: NormalizedEvent) {
        if self.failed || self.partial {
            return;
        }
        let bytes = match &event {
            NormalizedEvent::Start(encoding) => {
                self.encoding = *encoding;
                encoding.map_or(&[][..], stream_bom)
            }
            NormalizedEvent::Bytes(bytes) => bytes,
            NormalizedEvent::LineEnd { terminated: true } => line_ending(self.encoding),
            NormalizedEvent::LineEnd { terminated: false } => return,
        };
        let count = bytes.len().min(CAPTURE_BYTES - self.length);
        self.partial = count < bytes.len();
        self.length += count;
        let bytes = &bytes[..count];
        if self.spool.is_none() && self.length <= BUFFER_BYTES {
            self.buffered.extend_from_slice(bytes);
        } else if self
            .spill()
            .and_then(|(file, _)| file.write_all(bytes).map_err(|e| e.to_string()))
            .is_err()
        {
            // Keep draining the pipe. A storage failure must not change the command's outcome.
            self.failed = true;
            self.spool = None;
        }
    }

    fn spill(&mut self) -> Result<&mut (BufWriter<File>, TempDir), String> {
        if self.spool.is_none() {
            ensure_private_directory(&self.root, "foreground logs")?;
            let dir = tempfile::Builder::new()
                .prefix("r-")
                .rand_bytes(6)
                .tempdir_in(&self.root)
                .map_err(|e| e.to_string())?;
            ensure_private_directory(dir.path(), "foreground log")?;
            let mut file = BufWriter::with_capacity(
                BUFFER_BYTES,
                create_private_file(&dir.path().join(PENDING), "foreground log")?,
            );
            file.write_all(&self.buffered).map_err(|e| e.to_string())?;
            self.buffered.clear();
            self.spool = Some((file, dir));
        }
        Ok(self.spool.as_mut().expect("spool was initialized"))
    }

    pub(in crate::shell) fn finish(mut self) -> Result<String, String> {
        if self.failed {
            return Err("Check free space and permissions.".into());
        }
        self.spill()?;
        let (mut file, dir) = self.spool.take().expect("spool was initialized");
        file.flush().map_err(|e| e.to_string())?;
        drop(file);
        // Serialize publication and eviction across sessions. Pending captures are invisible.
        let lock = open_lock_file(&self.root.join("retention.lock"), "foreground log lock")?;
        lock.lock_exclusive().map_err(|e| e.to_string())?;
        make_room(&self.root, self.length as u64, SystemTime::now()).map_err(|e| e.to_string())?;
        fs::rename(dir.path().join(PENDING), dir.path().join(LOG)).map_err(|e| e.to_string())?;
        Ok(log_note(&dir.keep(), self.partial))
    }
}

fn log_note(directory: &Path, partial: bool) -> String {
    let path = display_path(&directory.join(LOG));
    let limit = if partial {
        "Only the first 32 MiB were saved.\n"
    } else {
        ""
    };
    format!(
        "{limit}Log file: {path}\nSearch with grep or read original lines with inspect_local_file."
    )
}

/// Only remove our own regular files. Never recursively delete a retained directory.
fn make_room(root: &Path, incoming: u64, now: SystemTime) -> std::io::Result<()> {
    let mut logs = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir()
            || !entry.file_name().to_str().is_some_and(|s| {
                s.strip_prefix("r-").is_some_and(|id| {
                    id.len() == 6 && id.bytes().all(|b| b.is_ascii_alphanumeric())
                })
            })
        {
            continue;
        }
        if verify_directory(&entry.path(), "foreground log").is_err() {
            continue;
        }
        let path = entry.path().join(LOG);
        if let Ok(meta) = path.symlink_metadata()
            && meta.is_file()
        {
            logs.push((meta.modified()?, meta.len(), path));
        } else {
            // Foreground processes are bounded to four minutes. Only reap stale
            // temporary files left by a crashed process, never a current capture.
            let pending = entry.path().join(PENDING);
            if let Ok(meta) = pending.symlink_metadata()
                && meta.is_file()
                && now.duration_since(meta.modified()?).unwrap_or_default() >= MAX_AGE
            {
                fs::remove_file(pending)?;
                let _ = fs::remove_dir(entry.path());
            }
        }
    }
    logs.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.0));
    let mut total = incoming;
    for (index, (modified, size, path)) in logs.into_iter().enumerate() {
        total = total.saturating_add(size);
        if index + 1 >= MAX_LOGS
            || total > TOTAL_BYTES
            || now.duration_since(modified).unwrap_or_default() >= MAX_AGE
        {
            fs::remove_file(&path)?;
            let _ = fs::remove_dir(path.parent().expect("log has a parent"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_age_and_crash_cleanup_skip_current_captures_and_unrelated_paths() {
        let root = tempfile::tempdir().unwrap();
        let file = |name: &str, file: &str| {
            let dir = root.path().join(name);
            fs::create_dir(&dir).unwrap();
            let path = dir.join(file);
            fs::write(&path, "log").unwrap();
            path
        };
        let old = file("r-123abc", LOG);
        let pending = file("r-456def", PENDING);
        let unrelated = file("unrelated", LOG);
        let other = file("r-789xyz", "other.txt");
        make_room(root.path(), TOTAL_BYTES - 2, SystemTime::now()).unwrap();
        assert!(!old.exists());
        assert!(pending.is_file() && unrelated.is_file() && other.is_file());
        let recent = file("r-abc123", LOG);
        make_room(
            root.path(),
            0,
            SystemTime::now() + MAX_AGE + Duration::from_secs(1),
        )
        .unwrap();
        assert!(!recent.exists() && !pending.exists());
        assert!(unrelated.is_file() && other.is_file());
    }

    #[test]
    fn spilled_captures_are_discarded_on_drop_and_published_with_an_explicit_cap() {
        let home = tempfile::tempdir().unwrap();
        let paths = ControlPaths::for_home(home.path());
        let mut capture = RunLogCapture::new(&paths, false);
        capture.append(NormalizedEvent::Bytes(vec![b'x'; BUFFER_BYTES + 1]));
        let dir = capture.spool.as_ref().unwrap().1.path().to_owned();
        assert!(dir.join(PENDING).is_file() && !dir.join(LOG).exists());
        drop(capture);
        assert!(!dir.exists());
        let mut capture = RunLogCapture::new(&paths, true);
        for _ in 0..=CAPTURE_BYTES / BUFFER_BYTES {
            capture.append(NormalizedEvent::Bytes(vec![b'x'; BUFFER_BYTES]));
        }
        let dir = capture.spool.as_ref().unwrap().1.path().to_owned();
        let note = capture.finish().unwrap();
        assert!(note.contains("Only the first 32 MiB"));
        assert_eq!(
            dir.join(LOG).metadata().unwrap().len(),
            CAPTURE_BYTES as u64
        );
        assert!(!dir.join(PENDING).exists());
    }
}
