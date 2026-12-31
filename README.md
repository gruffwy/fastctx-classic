# FastCtx Classic

**English** | [简体中文](./README.zh-CN.md)

An independently maintained Windows x64 build based on [FastCtx v0.2.6](https://github.com/yc-duan/fastctx/releases/tag/v0.2.6). It retains the MCP tool names and parameters and updates batch reading, timeout reporting and background jobs. See [UPSTREAM.md](UPSTREAM.md) for provenance and release checks.

FastCtx is a local Rust tool runtime. It provides file reading, content search, file discovery, batch replacement, and Bash command execution through MCP.

Repository operations run in a persistent process with stable input schemas and output formats. The model can gather the context it needs in fewer steps and spend more attention on understanding code, planning changes, and verifying results.

Each `fastctx serve` process is a thin stdio proxy. Proxies for the same user and FastCtx build share one private local control center, including its search executor and global admission limits, while every MCP connection keeps its own working directory, native environment, cancellation state, and background-output cursor.

An MCP session ends when its host ends it, never because the shared runtime had a problem. If the control center becomes unreachable, the proxy answers the calls it can no longer complete with an explicit error, reconnects to a replacement — starting one, or running the engine inside the proxy itself — and carries on over the same stdio transport. Side-effecting calls are never replayed. The control center itself stays resident while any host process that used it is still running, and exits ten minutes after the last of them is gone, with no connection, no active request, and no running background job.

## What FastCtx solves

Coding agents often assemble shell commands on the fly when they access a repository. They have to handle quotes, escaping, paths, and platform differences, then extract the useful information from terminal output. A simple file read or symbol search can take several tool calls just to confirm that the command is correct and the result is complete.

This work consumes context and reasoning. The model tracks the code problem and the tool mechanics at the same time: whether the PowerShell syntax is correct, whether a path was escaped correctly, whether the encoding produced mojibake, and whether the host truncated a long result. More tool overhead leaves less room for the repository itself.

FastCtx turns common repository operations into structured input and output. The model provides parameters such as a path, pattern, range, and mode. The Rust runtime handles command construction, directory traversal, encoding, pagination, and output boundaries.

The tools cover the main parts of a coding task:

- `inspect_local_file` reads text, images, PDFs, and raw bytes;
- `grep` searches file contents;
- `glob` finds files;
- `replace` performs mechanical batch replacement;
- `run`, `run_background`, `job_output`, `job_search`, `job_kill`, and `job_list` execute Bash commands and manage persistent long-running jobs.

This greatly reduces the attention the model spends on tool mechanics, such as checking whether a PowerShell command is correct. It improves context efficiency and helps tasks finish faster with better results.

## Installation

1. Install Git for Windows. Download `fastctx-x86_64-pc-windows-msvc.zip` and `SHA256SUMS` from the same [Classic release](https://github.com/gruffwy/fastctx-classic/releases).
2. In PowerShell, run `Get-FileHash .\fastctx-x86_64-pc-windows-msvc.zip -Algorithm SHA256`. Compare the digest and extract into a new version directory.
3. Set your MCP client command to the extracted `fastctx.exe`. Use `["serve"]` for file tools or `["serve", "--enable-shell"]` for command execution with your account privileges.
4. Finish active jobs before switching versions. Keep the old directory, update the path and verify a new session. Revert the path to roll back.

Classic ships on GitHub Releases. The npm and crates.io packages belong to upstream. Skip `apply` to preserve manually managed client settings.

### Non-interactive use

```console
fastctx apply --tier standard --yes
fastctx status
fastctx jobs
fastctx jobs kill j-a1b2c3
fastctx unapply --yes
```

- `apply`: install FastCtx and write the configuration;
- `status`: check the configuration, binary, and MCP handshake;
- `jobs`: list running background jobs;
- `jobs kill <job_id>`: stop one background job and its full process tree;
- `unapply`: remove the content managed by FastCtx;
- `lang <code>`: set the control terminal language.

`status` uses three states: `[PASS]`, `[INFO]`, and `[FAIL]`. It also reports the detected search CPU ceiling and the configured/effective parallelism. A `[FAIL]` result returns a non-zero exit code.

### Tool limits and settings reset

grep/glob uses automatic parallelism by default: the operating system's available parallelism, capped at 16. In **Config → Search**, choose a preset with ←/→ or press Enter and type `auto` or any integer in the displayed `1..=maximum` range. The setting is loaded when the shared control center starts and takes effect after that control center restarts, which happens once every Codex process using it has exited. Reconnecting is not required.

The same setting can be written manually in `~/.fastctx/config.toml`:

```toml
[search]
max_cpu_cores = 4
```

Omitting the key keeps the previous automatic behavior. Invalid types, empty values, zero, negative numbers, and values above the engine's displayed ceiling prevent a session from starting and produce a diagnostic without rewriting the file. The limit sets one request's effective search parallelism to its base lane plus shared extra workers, at most N. Across every session in the per-user control center, concurrent requests retain independent base lanes but share one pool of at most N−1 extra lanes, so the upper bound for R concurrent requests is R+N−1. This is not CPU affinity or a strict system-wide governor.

replace accepts files and replacement results up to 256 MiB by default. In **Config → Editing**, choose a coarse 64 MiB–4 GiB preset with ←/→. Saving takes effect on the next replace request, including requests from an already-open Codex session, and does not require reconnecting. Larger limits allow replace to use more memory; values set too high may cause an out-of-memory failure.

The same limit can be written manually; 64 MiB is the minimum and 4096 MiB is the maximum:

```toml
[replace]
max_file_size_mib = 512
```

**Config → Reset → Reset all settings** opens with **No** selected. Confirming restores every user preference, including language, output budgets, Bash/job limits, search CPU limit, replace file limit, and update settings. It preserves the connection receipt, installed binary, host configuration, and running jobs. Restoring the default 1024 MiB job-history quota may immediately evict the oldest finished records above that quota.

## Tools

FastCtx provides ten MCP tools:

| Tool | Purpose |
|---|---|
| `inspect_local_file` | Read one file in any supported format, or batch 1–32 text files |
| `grep` | Search contents in a file or repository tree |
| `glob` | Find files by path pattern |
| `replace` | Apply mechanical batch replacements to files or a repository tree |
| `run` | Run a Bash command in the foreground |
| `run_background` | Start a background Bash job |
| `job_output` | Query a background job and show its newest unseen output |
| `job_search` | Search saved background output and return original log line numbers |
| `job_kill` | Stop the full process tree of a background job |
| `job_list` | Rediscover running and retained finished jobs |

`inspect_local_file`, `grep`, `glob`, and `replace` are published by default. Enable the shell tools with the **Bash terminal** setting in the control terminal. Once enabled, they share the `mcp__fastctx` namespace with the file tools; how a host spells an individual tool inside that namespace is the host's own convention.

### `inspect_local_file`

`inspect_local_file` returns 1-based line numbers for text and supports paging:

```json
{
  "file_path": "V:/repo/src/main.rs",
  "offset": 120,
  "limit": 40
}
```

```text
120	fn main() {
121	    ...
159	}

(Partial: lines 120-159 of 512 shown. Continue with offset=160.)
```

The continuation parameters in the final status line can be used directly in the next call. In this example, pass `offset=160` to read the next section.

When several known text files are relevant, batch them into one call instead of paying one agent round trip per file:

```json
{
  "files": [
    {"path": "V:/repo/src/main.rs", "offset": 120, "limit": 40},
    {"path": "V:/repo/src/config.rs"},
    {"path": "V:/repo/docs/legacy.txt", "encoding": "gbk"}
  ],
  "limit": 400
}
```

The `files` form accepts 1–32 text files, preserves request order, and packs them into one shared read budget. A top-level `limit` applies to every entry that omits its own; the first entry above overrides the default. A missing, empty, binary, or undecodable member is reported inside its own segment while the remaining files continue. If the budget fills, the final `Partial` line contains the exact compact `files=[...]` array for the next call, including per-file offsets, remaining limits, and encodings. Images, PDFs, and hex view remain single-file calls.

`inspect_local_file` also supports:

- PNG, JPG, GIF, WebP, and BMP images;
- PDF text layers and rendered page images;
- a paged hex view for any file;
- UTF-8, BOM-based encodings, and common legacy encodings.

Automatic encoding detection accepts results with sufficient evidence. When the encoding is ambiguous, the error lists candidates and retry options. Pass `encoding` to select one explicitly:

```json
{
  "file_path": "V:/repo/docs/legacy.txt",
  "encoding": "gbk"
}
```

Use the hex view for binary files:

```json
{
  "file_path": "V:/repo/data/cache.bin",
  "view": "hex"
}
```

### `grep`

`grep` uses the Rust regex engine from the ripgrep family:

```json
{
  "pattern": "fn \\w+_lock",
  "path": "V:/repo/src",
  "output_mode": "content",
  "context": 1
}
```

```text
V:/repo/src/edit/locks.rs
62-/// Cross-process lock keyed by file identity.
63:pub fn acquire_path_lock(identity: &PathIdentity) -> LockGuard {
64-    ...

(Complete: all 1 result shown.)
```

`output_mode` has four values:

- `files_with_matches`: return matching files;
- `content`: show matches grouped by file;
- `count`: return the occurrence count for each file;
- `summary`: scan the full target and return global totals.

`grep` respects `.gitignore` and `.ignore` by default, includes hidden files, and excludes `.git` and binary files. Common filters include `glob`, `type`, `case_insensitive`, `multiline`, and `context`. Page through results with `head_limit` and `offset`.

Files with uncertain encodings appear in a skip report with their path, reason, and resolution parameters. Use `encoding` for a single file and `fallback_encoding` for a directory search.

If a file changes during a directory search, `grep` reports that file as skipped and continues; a changing single-file target returns an error so partial matches never masquerade as complete results.

A directory the walk cannot enter — denied permissions, a locked file, a symlink loop — never discards the results found around it. `grep`, `glob`, and `replace` return what they reached, list each unreachable path with its cause, and count them in the terminal note. An unreadable search root is still an error, because a walk that reached nothing cannot report that it found nothing.

### `glob`

`glob` finds files with a pattern relative to the search root:

```json
{
  "pattern": "**/*.toml",
  "path": "V:/repo",
  "sort": "modified",
  "output_mode": "details"
}
```

```text
{"path":"V:/repo/crates/core/Cargo.toml","bytes":1842,"modified":"2026-08-23T16:42:18.123456700Z"}
{"path":"V:/repo/Cargo.toml","bytes":2937,"modified":"2026-08-23T15:07:03.000000000Z"}

(Complete: all 2 files shown.)
```

Main parameters:

- `filter_mode: "ignore"` (default): respect plain `.ignore` files only;
- `filter_mode: "all"`: disable plain `.ignore` filtering;
- `output_mode: "paths"` (default): return one absolute path per line;
- `output_mode: "details"`: return one compact JSON object per line with path, byte size, and a fixed nine-digit RFC 3339 UTC modification time;
- `sort: "path"`: use a stable path order;
- `sort: "modified"`: order files from newest to oldest;
- `offset` / `limit`: page through the result set.

`glob` never reads `.gitignore`, `.git/info/exclude`, or the user's global Git ignore, and it never hides `.git` automatically. Hidden and Git-internal files remain ordinary candidates; exclude unwanted trees explicitly with a negative pattern such as `!target/**` or `!.git/**`. The legacy value `filter_mode: "project"` is still accepted and behaves as `"ignore"`, but is no longer published in the tool schema. `grep` and `replace` keep their existing Git-ignore behavior.

`grep` and `glob` render filename components that are unsafe to place directly in a line as reversible `~fastctx~b...~` or `~fastctx~w...~` escapes. Copy the whole component exactly into a later grep/glob call; do not decode or edit it.

### `replace`

`replace` handles mechanical, deterministic batch changes such as symbol renames, import rewrites, configuration key migrations, and fixed-pattern deletion. Generated code changes and per-location semantic edits are handled by the host's `apply_patch` tool.

```json
{
  "pattern": "old_name\\(",
  "replacement": "new_name(",
  "path": "V:/repo/src",
  "glob": ["**/*.rs"],
  "dry_run": true
}
```

```text
...

(Complete: dry run — 12 matches in 3 files; nothing written.)
```

`replace` freezes the candidate set and counts every match before the first write. Use `dry_run` for preview and `max_replacements` to cap the change scope.

Each file is checked again before commit. Writes use atomic replacement in the same directory and preserve the original encoding, BOM, line endings, trailing newline, Unix mode, and untouched bytes. Concurrent changes move the affected file into the failure report while the remaining files continue.

### `run`

`run` executes a Bash command in the foreground and returns merged stdout, stderr, and the exit code. It uses Git Bash on Windows and the system Bash on macOS and Linux.

```json
{
  "command": "cargo test --quiet",
  "filter": "FAILED|panicked|error|test result:",
  "save_output": true,
  "timeout_ms": 180000
}
```

Commands run in a non-interactive environment. Installation, confirmation, and editor commands need flags such as `-y` and `--no-edit`. Non-zero exit codes are returned as execution results.

On Windows, every FastCtx-owned non-interactive child process is created without allocating a console window, including Bash discovery, foreground/background Bash, detached supervisors, and doctor probes. There is no hidden-window parameter to remember. A command that explicitly launches a GUI or a new terminal still has that visible effect.

Use `filter` to match normalized output lines with a Rust regex (1–4096 bytes). FastCtx scans the stream before the response buffer drops lines. It returns up to 50 numbered matches within the token budget and counts matches through the end of the stream. `Complete` refers to the filtered result. Lines over 64 KiB are skipped and flagged as `Partial`. On failure or timeout with no hits, the last three lines help diagnose the problem. Detection is per line when filtering. Set `encoding` for known non-UTF-8 output.

| `save_output` | Foreground log |
|---|---|
| Omitted | Off by default. Enable **Auto-save run output** under FastShell in the TUI or set `fastshell.auto_save_output = true` and reconnect. Auto-save retains a log when the response omits, truncates or cannot decode output. |
| `true` | Save even a short result. |
| `false` | Keep output in memory only, even when auto-save is enabled. |

Pass the returned `Log file` path to `grep` or read it by original line number with `inspect_local_file`. The unfiltered log preserves the source encoding after ANSI and line-ending normalization. It may contain sensitive data. With saving enabled, captures over 64 KiB can use a private temporary file. Each saved log retains at most the first 32 MiB and reports any loss. On each save, FastCtx removes logs aged seven days or more and evicts the oldest logs to keep at most 128 files and 128 MiB under `~/.fastctx/run-logs/`. The background job quota is separate.

#### Command environment

A stdio MCP server does not receive the environment its user configured. The host clears the child environment and re-adds only a fixed core list of names, so variables such as `JAVA_HOME`, `GOPATH`, or `CUDA_PATH` never reach FastCtx and would otherwise never reach the commands it runs.

On Windows, FastCtx restores the environment the operating system persists for the user — the system and user entries of the Windows **Environment Variables** dialog — and lays whatever the host did provide on top of it, so host values always win. `PATH` is the single exception and is a union: the search path that arrived stays exactly as it is, and only persisted directories it does not already contain are appended after it. On macOS and Linux the login shell already sources the profile where a user's environment lives, so nothing is reconstructed.

`run` and `run_background` use a login shell (`bash -lc`) by default so profile-managed toolchains such as nvm, pyenv, and rustup resolve; pass `login_shell: false` for a clean `--noprofile --norc` shell. On Windows a login shell is given the complete Windows search path unless `MSYS2_PATH_TYPE` is already set, in which case that choice is respected.

Two environment variables configure this. Both are read from either the persisted environment or the `env` table of the FastCtx entry in the host's MCP server configuration:

| Variable | Effect |
| --- | --- |
| `FASTCTX_INHERIT_ENVIRONMENT=0` | Skip the restore, leaving commands with the environment the host provided. |
| `FASTCTX_BASH` | Absolute path to the Bash to use. FastCtx requires GNU Bash and never accepts the `System32\bash.exe` WSL launcher. |

### `run_background`

`run_background` starts a background Bash job and returns a job id immediately. It is useful for builds, tests, development servers, and other long-running commands.

Each job is owned by a detached supervisor rather than by the MCP server. It keeps running across server exits, ChatGPT / Codex restarts, and session changes until the command exits or `job_kill` stops it. There is no background timeout parameter.

Output and exit status are stored under `~/.fastctx/jobs/`, so another FastCtx session can resume the same job by id. For jobs started by the current format, output is appended to a plain log file whose path is returned when the job starts, so `inspect_local_file` and `grep` work on the retained prefix directly. At supervisor startup, each job freezes a hard ceiling for the combined log and line index from the current `fastshell.job_storage_limit_mib` setting. If output reaches that ceiling, FastCtx keeps draining the child process so the command can finish, stops persisting further bytes, and records an explicit truncation notice without changing the command's exit code.

By default, successful text responses show the number of running jobs tracked by this session and report up to three new completions once, prioritizing failed, killed or interrupted jobs. Status refreshes on tool calls only. Use `job_list` for details and `job_output` for a specific job. Enable **Detailed job status** in the TUI or set `fastshell.detailed_background_status = true` and reconnect to repeat per-job status and elapsed time until the session handles a finished job with `job_output` or `job_kill`.

### `job_output`

`job_output` queries a background job, including jobs started in earlier sessions, and reports `running`, `exited`, or `interrupted` together with the newest output the caller has not been shown. `wait_ms` (0–240000, default 30000) is how long the query may take: it returns as soon as the job ends and otherwise waits the window out; intermediate lines do not end the wait. Pass `wait_ms=0` for an immediate snapshot, and raise it only when there is nothing else to do because the call blocks. Long current-format output is windowed — the newest lines that fit, plus the start of the log on the first call — and a note names the exact lines that were skipped and the log path to read them from. Line numbers in that log are the same `seq` numbers `after_seq` takes, so moving between the two tools needs no translation. Records written by the preceding segmented format remain readable, including while an older supervisor is still appending, but they do not advertise direct log coordinates and cannot recover bytes that their original rolling window already evicted.

`Complete` appears only after the job ends; a development server or watcher may never reach it. Before the per-job disk ceiling is reached, anything a response leaves out is still one `inspect_local_file` or `grep` away. After the ceiling is reached, `job_output` and the Jobs dashboard identify the last retained sequence and explain that the supervisor continued draining without persistence. The compatibility limitation above applies only to records created by the preceding format.

### `job_search`

Pass `job_id` and a case-sensitive regex `pattern`, or set `literal: true` for a plain-text match. Results include original line numbers, excerpts, and one context line on each side by default. To page through a large log, reuse the query with the reported `after_seq`. The search reads a snapshot without waiting and has its own cursor. Use `encoding` to override the job's source encoding.

### `job_kill`

`job_kill` stops the selected background job and its full process tree. If the job has already exited, the call returns the existing exit status.

### `job_list`

`job_list` defaults to `status="running"`. Use `status="finished"` to inspect retained exited or interrupted records, and `status="all"` only when both lifecycles are needed. Results are newest first within each lifecycle. `offset` continues a page; `limit` overrides the saved page size for one call.

Finished records have no time-to-live. FastCtx retains them until the current user's `fastshell.job_storage_limit_mib` limit requires eviction of the oldest finished records. The default is 1024 MiB. Running jobs and their records are never evicted; `fastshell.max_running_jobs` limits concurrent jobs across all FastCtx sessions for that user and defaults to 128. `fastshell.job_list_limit` is the default page size (20, valid range 1–100). All three settings take effect immediately when saved and do not require reconnecting; the TUI presets for page size are 10 / 20 / 50 / 100.

The TUI **Jobs** dashboard scans this same current-user registry but shows only jobs that are currently running, aggregated from every FastCtx session and TUI instance. A finished job disappears with a short notice that its retained output remains available to the agent through `job_output`. Jobs are grouped by a source tag with workspace and runtime-process context. Fixed list columns keep relative age and job ids aligned, while long ASCII or CJK commands end with an ellipsis at one shared edge. The detail panel shows the exact UTC start time to the second and a live `HH:MM:SS` elapsed time. Horizontal and vertical output navigation remains available; one width-aware footer row keeps the essential keys visible and adds `←/→ output`, `PgUp/PgDn scroll`, and `F follow` when space permits. ChatGPT / Codex does not expose conversation titles or ids to the MCP server, so FastCtx does not invent one.

## Security and privacy

The FastCtx MCP server inherits the local permissions of the host process.

| Capability | Default state | Access scope |
|---|---|---|
| `inspect_local_file` / `grep` / `glob` | Enabled | Local files readable by the host process |
| `replace` | Enabled | Local file writes with dry-run, CAS, and atomic replacement safeguards |
| Bash tools | Disabled | Bash command execution after the user enables them |
| TUI update check | Enabled for npm and GitHub Release launches | Version metadata from `registry.npmjs.org` and GitHub's `releases/latest` web redirect; downloads require explicit confirmation |
| MCP runtime network requests | None | `serve`, private local proxy traffic, and tool calls perform no telemetry or update traffic |

The startup check sends the FastCtx version, normal HTTPS request metadata, and npm's standard registry request; it never sends repository paths, job data, or file contents. Background jobs persist their command, working directory, retained output prefix, truncation state, and exit status only in the current user's private `~/.fastctx/jobs/` directory. Proxy-to-control-center traffic stays on an owner-private Unix-domain socket or Windows named pipe. FastCtx does not upload this data. Bash commands can access the network according to the command itself. Prebuilt binaries include the PDF engine.

The MCP server runs outside the host filesystem sandbox. Use an approval mode when every write and command execution should be reviewed:

```toml
[mcp_servers.fastctx]
default_tools_approval_mode = "writes"
```

- `writes`: review `replace` and shell execution tools;
- `prompt`: review every tool call.

`replace` is published with the default file tools. The host's read-only mode covers the host's own tools. MCP writes still run with the server process permissions. Set `writes` or `prompt` when the workflow depends on a read-only boundary.

## What FastCtx changes

FastCtx uses or manages these paths and settings:

- `~/.fastctx/bin/fastctx(.exe)`: the stable self-installed binary;
- `~/.fastctx/config.toml`: control terminal settings and the connection receipt;
- `~/.fastctx/jobs/`: persistent background-job records and current-format full output logs, created on demand by `run_background`;
- `[mcp_servers.fastctx]` in `~/.codex/config.toml`, including `tool_timeout_sec = 300`;
- the `mcp__fastctx` entry in `direct_only_tool_namespaces`;
- the marker-delimited FastCtx block in `~/.codex/AGENTS.md`;
- the selected `tool_output_token_limit` value after user confirmation.

FastCtx edits existing TOML with `toml_edit`, preserving comments, formatting, and unrelated configuration. Removal removes entries according to write ownership and preserves later user changes. It stops running background jobs before removing `~/.fastctx/`.

## License

FastCtx is licensed under the Apache License 2.0.

This product includes FastCtx
(https://github.com/yc-duan/fastctx), Copyright (c) 2026 yc-duan,
used under the Apache License 2.0.

FastCtx is redistributed and/or modified here by the maintainer of
this distribution. Any such change is that maintainer's own work
and their sole responsibility. It is not endorsed by, not
supported by, and not attributable to the author of FastCtx, who
accepts no liability of any kind arising from this distribution or
from anything built on top of it.

Third-party notices for the bundled Pdfium build are listed in [`THIRD_PARTY_LICENSES.md`](./THIRD_PARTY_LICENSES.md).

## Acknowledgements

Thanks to the [linuxdo](https://linux.do/) community for discussion, sharing, and feedback.
