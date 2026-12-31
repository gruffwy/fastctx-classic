//! Foreground command supervision with timeout and output-independent process life.

use crate::model::ToolResponse;
use crate::shell::encoding::OutputEncoding;
use crate::shell::filter::RunFilter;
use crate::shell::jobs::run_logs::RunLogCapture;
use crate::shell::output::{capture_foreground, format_foreground};
use crate::shell::process::{exit_code, spawn_bash};
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) struct ForegroundCommand<'a> {
    pub(crate) bash: &'a Path,
    pub(crate) command: &'a str,
    pub(crate) cwd: &'a Path,
    pub(crate) timeout_ms: u64,
    pub(crate) login_shell: bool,
    pub(crate) encoding: Option<OutputEncoding>,
    pub(crate) environment: &'a crate::session::SessionEnvironment,
    pub(crate) utf8_locale: &'a str,
    pub(super) archive: Option<RunLogCapture>,
    pub(super) filter: Option<RunFilter>,
}

/// Runs one command while reserving enough time for MCP response serialization.
pub(crate) fn run(
    spec: ForegroundCommand<'_>,
    cancelled: impl Fn() -> bool,
    begin_render: impl FnOnce() -> Result<(), String>,
) -> ToolResponse {
    let ForegroundCommand {
        bash,
        command,
        cwd,
        timeout_ms,
        login_shell,
        encoding,
        environment,
        utf8_locale,
        mut archive,
        mut filter,
    } = spec;
    if let Some(log) = &mut archive
        && let Err(error) = log.reserve_if_forced()
    {
        return ToolResponse::error(format!(
            "Cannot reserve the run log. Command did not start. {error}"
        ));
    }
    let mut process = match spawn_bash(bash, command, cwd, login_shell, environment, utf8_locale) {
        Ok(process) => process,
        Err(error) => return ToolResponse::error(format!("Cannot start the command: {error}.")),
    };
    let reader = process.take_output();
    let reader_thread = std::thread::spawn(move || {
        let (output, archive) = capture_foreground(reader, archive, filter.as_mut())?;
        Ok::<_, std::io::Error>((output, archive, filter))
    });

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match process.try_wait() {
            Ok(Some(status)) => {
                // A shell that detached descendants must not leave them outside this tool's lifetime.
                if let Err(error) = process.terminate_tree() {
                    drop(reader_thread);
                    return ToolResponse::error(format!(
                        "The command exited, but its remaining process tree could not be terminated: {error}. Stop the descendants manually before retrying."
                    ));
                }
                break status;
            }
            Ok(None) => {}
            Err(error) => {
                if let Err(kill_error) = process.terminate_tree() {
                    drop(reader_thread);
                    return ToolResponse::error(format!(
                        "Cannot monitor the command process ({error}), and its process tree could not be terminated ({kill_error}). Stop it manually and retry."
                    ));
                }
                let _ = reader_thread.join();
                return ToolResponse::error(format!(
                    "Cannot monitor the command process: {error}. Retry the command."
                ));
            }
        }
        if cancelled() {
            if let Err(error) = process.terminate_tree() {
                drop(reader_thread);
                return ToolResponse::error(format!(
                    "The command was cancelled, but its process tree could not be terminated: {error}. Stop it manually before retrying."
                ));
            }
            let _ = reader_thread.join();
            return ToolResponse::error(
                "The command was cancelled and its process tree was terminated.".to_string(),
            );
        }
        if started.elapsed() >= Duration::from_millis(timeout_ms) {
            timed_out = true;
            match process.terminate_tree() {
                Ok(status) => break status,
                Err(error) => {
                    drop(reader_thread);
                    return ToolResponse::error(format!(
                        "The command timed out after {timeout_ms} ms, but its process tree could not be terminated: {error}. Stop it manually and retry."
                    ));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    };

    let (captured, archive, filter) = match reader_thread.join() {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            return ToolResponse::error(format!(
                "Cannot read command output: {error}. Retry the command or redirect output to a file."
            ));
        }
        Err(_) => {
            return ToolResponse::error(
                "Internal tool failure: the command-output reader panicked.".to_string(),
            );
        }
    };
    if let Err(error) = begin_render() {
        return ToolResponse::error(error);
    }
    format_foreground(
        &captured,
        command,
        exit_code(status),
        timed_out.then_some(timeout_ms),
        encoding,
        archive,
        filter,
    )
}

#[test]
fn cancelling_after_output_discards_the_private_capture() {
    use crate::control::paths::ControlPaths;
    use crate::session::SessionEnvironment;
    use crate::shell::bash::BashLocator;

    let temp = tempfile::tempdir().unwrap();
    let paths = ControlPaths::for_home(temp.path());
    let environment = SessionEnvironment::capture().unwrap();
    let locator = BashLocator::default();
    let bash = locator.resolve(&environment).unwrap();
    let marker = temp.path().join("ready");
    let response = run(
        ForegroundCommand {
            bash: &bash,
            command: "printf '%080000d\\n' 0; printf y > ready; sleep 20",
            cwd: temp.path(),
            timeout_ms: 10_000,
            login_shell: false,
            encoding: None,
            environment: &environment,
            utf8_locale: locator.utf8_locale(&environment, &bash),
            archive: Some(RunLogCapture::new(&paths, true)),
            filter: Some(RunFilter::new("x", None).unwrap()),
        },
        || marker.exists(),
        || Ok(()),
    );
    assert!(marker.is_file());
    assert!(response.is_error && format!("{response:?}").contains("cancelled"));
    let logs = paths.fastctx_dir.join("run-logs");
    assert!(std::fs::read_dir(logs).unwrap().next().is_none());
}
