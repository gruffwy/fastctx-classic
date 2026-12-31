//! fastshell core: bash-backed foreground commands and bounded background jobs.

mod apply_patch_hint;
pub(crate) mod bash;
mod buffer;
mod encoding;
mod filter;
mod foreground;
pub(crate) mod jobs;
mod normalize;
mod output;
mod process;

use crate::model::ToolResponse;
use crate::paths::{canonical_existing, display_path, parse_input_path};
use bash::BashLocator;
use jobs::JobManager;
use schemars::JsonSchema;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

const DEFAULT_TIMEOUT_MS: u64 = 120_000;
pub(crate) const MAX_BLOCKING_CALL_MS: u64 = 240_000;
const DEFAULT_WAIT_MS: u64 = 30_000;

fn default_login_shell() -> bool {
    true
}

fn default_wait_ms() -> Option<u64> {
    Some(DEFAULT_WAIT_MS)
}

/// Parameters for a foreground bash command.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunRequest {
    /// The bash command line to run (passed to bash).
    pub command: String,
    /// Absolute path of the working directory. Omit for the session working directory.
    pub cwd: Option<String>,
    /// Kill the command (whole process tree) after this many milliseconds.
    #[schemars(range(min = 1, max = 240_000))]
    pub timeout_ms: Option<u64>,
    /// Run with a login shell (bash -lc) so your profile is loaded (PATH for nvm/cargo/pyenv).
    /// Set false for a clean non-login shell (--noprofile --norc) that skips profile side effects.
    #[serde(default = "default_login_shell")]
    #[schemars(default = "default_login_shell")]
    pub login_shell: bool,
    /// Known source encoding of the command's output, as a WHATWG label like "gbk" or
    /// "shift_jis". The response is always UTF-8. Omit for automatic detection.
    pub encoding: Option<String>,
    /// Keep a private local log even for short output (true) or never save (false).
    /// Omit to follow the user's auto-save preference (off by default).
    pub save_output: Option<bool>,
    /// Rust regex (1–4096 bytes) on normalized lines. Return numbered excerpts of
    /// matches without changing the command, exit code, or saved log.
    pub filter: Option<String>,
}

/// Parameters for starting a background bash command.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunBackgroundRequest {
    /// The bash command line to run (passed to bash).
    pub command: String,
    /// Absolute path of the working directory. Omit for the session working directory.
    pub cwd: Option<String>,
    /// Same as run: login shell (bash -lc) by default; false for a clean non-login shell.
    #[serde(default = "default_login_shell")]
    #[schemars(default = "default_login_shell")]
    pub login_shell: bool,
    /// Default source encoding for this job's output when shown by job_output (WHATWG label
    /// like "gbk"). Each job_output call may override it.
    pub encoding: Option<String>,
}

/// Parameters for querying a background job.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobOutputRequest {
    /// The job id returned by run_background.
    pub job_id: String,
    /// How long this query may take, in milliseconds. It returns earlier only when the job ends.
    /// Use 0 for an immediate snapshot.
    #[schemars(default = "default_wait_ms", range(min = 0, max = 240_000))]
    pub wait_ms: Option<u64>,
    /// Return output after this line number of the job's log. Omit to continue where your last
    /// call left off; pass it to re-read a stretch you already saw, for example with a different
    /// encoding.
    #[schemars(range(min = 0))]
    pub after_seq: Option<u64>,
    /// Decode this job's stored output with this source encoding for this call (WHATWG label
    /// like "gbk"). Overrides the job's default. The response is always UTF-8.
    pub encoding: Option<String>,
}

/// Parameters for searching a retained background job log.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobSearchRequest {
    /// The job id returned by run_background.
    pub job_id: String,
    /// Case-sensitive Rust regex searched on each retained line. Maximum 4096 bytes.
    pub pattern: String,
    /// Treat the pattern as plain text instead of a regex. Defaults to false.
    #[serde(default)]
    pub literal: bool,
    /// Start after this original log line number. Defaults to 0.
    #[serde(default)]
    pub after_seq: u64,
    /// Maximum matching lines returned. Defaults to 10.
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<usize>,
    /// Lines of context on each side of a match. Defaults to 1.
    #[schemars(range(min = 0, max = 3))]
    pub context: Option<usize>,
    /// Source encoding override, as for job_output (e.g. "gbk").
    pub encoding: Option<String>,
}

/// Parameters for terminating a background job tree.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobKillRequest {
    /// The job id returned by run_background.
    pub job_id: String,
}

/// Parameters for listing persistent background jobs.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobListRequest {
    /// Lifecycle subset to list: "running" (default, still-alive process trees), "finished" (retained exited and interrupted records), or "all". Omit for currently running jobs.
    #[serde(default)]
    #[schemars(default)]
    pub status: JobListStatus,
    /// Maximum records in this page. Omit to use `fastshell.job_list_limit` (default 20).
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<i64>,
    /// Skip this many entries of the sorted list (from a prior Partial note's offset).
    #[schemars(range(min = 0))]
    pub offset: Option<i64>,
}

/// Lifecycle subset exposed by `job_list`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum JobListStatus {
    /// Jobs whose process trees are still alive.
    #[default]
    Running,
    /// Retained exited and interrupted records.
    Finished,
    /// Running jobs followed by retained terminal records.
    All,
}

/// Stateful shell service shared by the shell tools in one MCP connection.
#[derive(Clone, Debug)]
pub struct FastShell {
    bash: Arc<BashLocator>,
    jobs: JobManager,
    session: Arc<crate::session::SessionContext>,
}

impl FastShell {
    /// Creates a shell service whose background-job registry is shared across server restarts.
    pub fn new() -> Self {
        Self::with_session(crate::session::SessionContext::library_default())
    }

    /// Creates a shell service bound to one immutable MCP connection.
    pub(crate) fn with_session(session: Arc<crate::session::SessionContext>) -> Self {
        Self {
            bash: Arc::new(BashLocator::default()),
            jobs: JobManager::with_session(Arc::clone(&session)),
            session,
        }
    }

    /// Executes a bounded foreground command.
    pub fn run(&self, request: RunRequest) -> ToolResponse {
        self.run_until_cancelled(request, || false, None)
    }

    pub(crate) fn run_until_cancelled(
        &self,
        request: RunRequest,
        cancelled: impl Fn() -> bool,
        mut waiting: Option<&mut crate::server_support::WaitingResponse<'_>>,
    ) -> ToolResponse {
        if request.command.trim().is_empty() {
            return ToolResponse::error("Invalid command: it must be a non-empty string.");
        }
        let timeout_ms = request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        if !(1..=MAX_BLOCKING_CALL_MS).contains(&timeout_ms) {
            return invalid_timeout(timeout_ms);
        }
        let encoding = match request
            .encoding
            .as_deref()
            .map(encoding::validate_output_encoding)
            .transpose()
        {
            Ok(encoding) => encoding,
            Err(error) => return ToolResponse::error(error),
        };
        let filter = match request
            .filter
            .as_deref()
            .map(|pattern| filter::RunFilter::new(pattern, encoding))
            .transpose()
        {
            Ok(filter) => filter,
            Err(error) => return ToolResponse::error(error),
        };
        let archive = request
            .save_output
            .unwrap_or(self.session.settings.fastshell.auto_save_output)
            .then(|| {
                jobs::run_logs::RunLogCapture::new(
                    &self.session.control_paths,
                    request.save_output.is_some(),
                )
            });
        let required = match output::validate_run_budget(timeout_ms, archive.as_ref()) {
            Ok(required) => required,
            Err(error) => return ToolResponse::error(error),
        };
        let cwd = match resolve_cwd(request.cwd.as_deref(), self.session.environment.cwd()) {
            Ok(cwd) => cwd,
            Err(error) => return ToolResponse::error(error),
        };
        let environment = &self.session.command_environment;
        let bash = match self.bash.resolve(environment) {
            Ok(bash) => bash,
            Err(error) => return ToolResponse::error(error),
        };
        if let Some(waiting) = &mut waiting
            && !waiting.reserve_receipt(required)
        {
            return ToolResponse::error(
                "Guarded output budget is busy. Command did not start. Retry after pending calls finish.",
            );
        }
        foreground::run(
            foreground::ForegroundCommand {
                bash: &bash,
                command: &request.command,
                cwd: &cwd,
                timeout_ms,
                login_shell: request.login_shell,
                encoding,
                environment,
                utf8_locale: self.bash.utf8_locale(environment, &bash),
                archive,
                filter,
            },
            cancelled,
            || {
                if let Some(waiting) = waiting {
                    waiting.begin_render();
                    // Allow the mandatory command receipt to displace optional background status.
                    crate::budget::tool_token_budget_for_required(
                        crate::budget::RUN_TOKEN_BUDGET_ENV,
                        required,
                    )?;
                }
                Ok(())
            },
        )
    }

    /// Starts a background command and returns immediately.
    pub fn run_background(&self, request: RunBackgroundRequest) -> ToolResponse {
        if request.command.trim().is_empty() {
            return ToolResponse::error("Invalid command: it must be a non-empty string.");
        }
        let encoding = match request
            .encoding
            .as_deref()
            .map(encoding::validate_output_encoding)
            .transpose()
        {
            Ok(encoding) => encoding,
            Err(error) => return ToolResponse::error(error),
        };
        let cwd = match resolve_cwd(request.cwd.as_deref(), self.session.environment.cwd()) {
            Ok(cwd) => cwd,
            Err(error) => return ToolResponse::error(error),
        };
        let environment = &self.session.command_environment;
        let bash = match self.bash.resolve(environment) {
            Ok(bash) => bash,
            Err(error) => return ToolResponse::error(error),
        };
        self.jobs.start(jobs::BackgroundLaunch {
            bash: &bash,
            command: &request.command,
            cwd: &cwd,
            login_shell: request.login_shell,
            encoding,
            environment,
            utf8_locale: self.bash.utf8_locale(environment, &bash),
        })
    }

    /// Returns output after an explicit sequence anchor or the server-side cursor.
    pub fn job_output(&self, request: JobOutputRequest) -> ToolResponse {
        self.job_output_until_cancelled(request, || false, None)
    }

    pub(crate) fn job_output_until_cancelled(
        &self,
        request: JobOutputRequest,
        cancelled: impl Fn() -> bool,
        waiting: Option<&mut crate::server_support::WaitingResponse<'_>>,
    ) -> ToolResponse {
        let wait_ms = request.wait_ms.unwrap_or(DEFAULT_WAIT_MS);
        if wait_ms > MAX_BLOCKING_CALL_MS {
            return ToolResponse::error(format!(
                "Invalid wait_ms value: {wait_ms}. Expected an integer from 0 to 240000."
            ));
        }
        let encoding = match request
            .encoding
            .as_deref()
            .map(encoding::validate_output_encoding)
            .transpose()
        {
            Ok(encoding) => encoding,
            Err(error) => return ToolResponse::error(error),
        };
        self.jobs.output_until_cancelled(
            &request.job_id,
            wait_ms,
            request.after_seq,
            encoding,
            cancelled,
            || {
                if let Some(waiting) = waiting {
                    waiting.begin_render();
                }
            },
        )
    }

    /// Searches saved output independently of the job_output cursor.
    pub(crate) fn job_search_until_cancelled(
        &self,
        request: JobSearchRequest,
        cancelled: impl Fn() -> bool,
    ) -> ToolResponse {
        self.jobs.search(&request, cancelled)
    }

    /// Terminates a job's whole process tree, or reports its prior exit.
    pub fn job_kill(&self, request: JobKillRequest) -> ToolResponse {
        self.jobs.kill(&request.job_id)
    }

    /// Lists a bounded lifecycle subset across every server session.
    pub fn job_list(&self, request: JobListRequest) -> ToolResponse {
        let offset = request.offset.unwrap_or(0);
        if offset < 0 {
            return ToolResponse::error(format!(
                "Invalid offset value: {offset}. Expected a non-negative integer."
            ));
        }
        if let Some(limit) = request.limit
            && !(1..=crate::control::settings::MAX_JOB_LIST_LIMIT as i64).contains(&limit)
        {
            return ToolResponse::error(format!(
                "Invalid limit value: {limit}. Expected an integer from 1 to 100."
            ));
        }
        self.jobs.list(
            request.status,
            offset as u64,
            request.limit.map(|limit| limit as u64),
        )
    }

    pub(crate) fn background_status(
        &self,
        exclude: Option<&str>,
    ) -> Option<crate::background_status::BackgroundStatus> {
        self.jobs.background_status_at(
            exclude,
            SystemTime::now(),
            self.session.settings.fastshell.detailed_background_status,
        )
    }
}

impl Default for FastShell {
    fn default() -> Self {
        Self::new()
    }
}

fn invalid_timeout(timeout_ms: u64) -> ToolResponse {
    ToolResponse::error(format!(
        "Invalid timeout_ms value: {timeout_ms}. Expected an integer from 1 to 240000."
    ))
}

fn resolve_cwd(input: Option<&str>, session_cwd: &std::path::Path) -> Result<PathBuf, String> {
    let path = match input {
        Some(input) => {
            let path = parse_input_path(input);
            if !path.is_absolute() {
                return Err("The cwd parameter must be an absolute path.".to_string());
            }
            if !path.exists() {
                return Err(format!(
                    "Working directory does not exist: {}",
                    display_path(&path)
                ));
            }
            if !path.is_dir() {
                return Err(format!(
                    "Working directory is not a directory: {}",
                    display_path(&path)
                ));
            }
            path
        }
        None => session_cwd.to_path_buf(),
    };
    Ok(canonical_existing(&path).unwrap_or(path))
}
