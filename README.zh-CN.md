# FastCtx Classic

[English](./README.md) | **简体中文**

这是基于 [FastCtx v0.2.6](https://github.com/yc-duan/fastctx/releases/tag/v0.2.6) 的独立 Windows x64 维护版。保留原来的 MCP 工具名称与参数，改进批量读取、超时提示和后台任务。变更来源和发布流程见 [UPSTREAM.md](UPSTREAM.md)。

FastCtx 是一个纯本地的 Rust 工具运行时，通过 MCP 提供文件读取、内容搜索、文件查找、批量替换和 Bash 命令执行能力。

仓库操作由常驻进程完成，输入参数和返回结果都有稳定结构。模型可以用更少的步骤取得所需上下文，并把精力留给代码理解、修改决策和结果验证。

每个 `fastctx serve` 进程都是一个轻量 stdio 代理。同一用户、同一 FastCtx 构建的代理共享一个私有本地控制中心，包括它的搜索执行器和全局准入上限；而每条 MCP 连接各自保留自己的工作目录、原生环境、取消状态和后台输出游标。

MCP 会话只由宿主结束，不会因为共享运行时出问题而中断。控制中心不可达时，代理会把无法完成的调用逐条显式报错，再连上一个替代引擎（新拉起一个，或直接在代理自己进程内运行），并在同一条 stdio 通道上继续工作；有副作用的调用绝不重放。控制中心自身则在用过它的宿主进程还活着时一直驻留，等最后一个宿主退出、且没有连接、没有在执行的请求、没有运行中的后台任务之后，再过十分钟退出。

## FastCtx 解决什么

编码智能体访问仓库时，经常要临时拼接 shell 命令，处理引号、转义、路径和平台差异，再从终端文本中提取真正需要的信息。一次简单的文件读取或符号搜索，也可能让模型花掉多轮工具调用来确认命令是否正确、结果是否完整。

这些步骤会占用上下文和推理过程。模型需要同时关注代码问题与工具问题：PowerShell 语法有没有写对，路径是否被错误转义，编码是否产生乱码，长输出是否被宿主截断。工具链越绕，留给仓库本身的信息空间越少。

FastCtx 将常见仓库操作整理成结构化输入输出。模型提供路径、pattern、范围和模式等参数，工具返回格式稳定、边界清楚的结果。命令拼接、目录遍历、编码处理、分页和输出收口由 Rust 运行时负责。

这组工具覆盖编码任务的主要环节：

- `inspect_local_file` 读取文本、图片、PDF 和原始字节；
- `grep` 搜索文件内容；
- `glob` 查找文件；
- `replace` 执行机械批量替换；
- `run`、`run_background`、`job_output`、`job_search`、`job_kill`、`job_list` 执行 Bash 命令并管理可跨会话的持久后台任务。

这能极大减轻模型对工具本身的注意力负担（比如关注在处理 PowerShell 命令正确性上），提高上下文有效性，提高任务完成速度和质量。

## 安装

1. 安装 Git for Windows。从 [Classic 发布页](https://github.com/gruffwy/fastctx-classic/releases) 下载同一版本的 `fastctx-x86_64-pc-windows-msvc.zip` 和 `SHA256SUMS`。
2. 用 PowerShell 运行 `Get-FileHash .\fastctx-x86_64-pc-windows-msvc.zip -Algorithm SHA256`。核对校验值后解压到单独的版本目录。
3. 在 MCP 客户端中把 `command` 指向解压后的 `fastctx.exe`。仅需文件工具时使用 `["serve"]`。需要执行命令时使用 `["serve", "--enable-shell"]`，命令将以当前用户权限运行。
4. 升级前先确认没有需要继续追踪的任务。保留旧目录，切换路径并在新会话中验证。需要回退时重新指向旧版本。

Classic 通过 GitHub Releases 分发。npm 和 crates.io 上的 `fastctx` 由上游发布。已手动配置 MCP 的用户可以跳过 `apply`，避免改写现有配置。

### 非交互使用

```console
fastctx apply --tier standard --yes
fastctx status
fastctx jobs
fastctx jobs kill j-a1b2c3
fastctx unapply --yes
```

- `apply`：安装并写入配置；
- `status`：检查配置、二进制和 MCP 握手；
- `jobs`：列出运行中的后台任务；
- `jobs kill <job_id>`：终止指定后台任务及其完整进程树；
- `unapply`：撤销 FastCtx 管理的内容；
- `lang <code>`：设置控制终端语言。

`status` 使用 `[PASS]`、`[INFO]`、`[FAIL]` 三种状态，也会显示探测到的搜索 CPU 上界以及配置值/实际生效并行度。出现 `[FAIL]` 时退出码为非零。

### 工具上限与设置重置

grep/glob 默认使用自动并行度：操作系统报告的可用并行度，最高 16。在 **配置 → 搜索** 中，可用 ←/→ 选择预设，也可按 Enter 输入 `auto` 或界面显示的 `1..=最大值` 范围内任意整数。该设置在共享控制中心启动时读取；控制中心重启后生效，而控制中心要等用过它的 Codex 进程全部退出才会重启。不需要重新接入。

也可以在 `~/.fastctx/config.toml` 中手工写入同一设置：

```toml
[search]
max_cpu_cores = 4
```

省略该键时完全保留原有自动行为。类型错误、空值、零、负数和超过引擎显示上界的值都会阻止 `serve` 启动，并给出诊断；FastCtx 不会改写源文件。这个数字约束的是单个搜索请求的有效并行度：该请求的 base lane 与共享额外 worker 合计不超过 N。并发请求仍各自保留 base lane，因此它不是 CPU affinity，也不是严格的进程级或整机级 governor。

replace 默认允许最大 256 MiB 的输入文件和替换结果。在 **配置 → 编辑** 中，可用 ←/→ 选择 64 MiB 至 4 GiB 的粗档位。保存后，下一个 replace 请求就会使用新值，已经打开的 Codex 会话也一样；不需要重新接入。上限越高，replace 可使用的内存越多；设置过高可能导致内存不足。

也可以手工设置；最小值为 64 MiB，最大值为 4096 MiB：

```toml
[replace]
max_file_size_mib = 512
```

**配置 → 重置 → 重置全部设置** 的确认页默认选中 **No**。确认后，语言、输出预算、Bash/job 限制、搜索 CPU 上限、replace 文件上限和更新设置等全部用户偏好都会恢复默认；接入回执、已安装二进制、宿主配置与运行中的 job 保留不动。恢复默认 1024 MiB 历史留存配额时，超出配额的最旧 finished 记录可能立即被正常回收。

## 工具

FastCtx 提供十个同级 MCP 工具：

| 工具 | 用途 |
|---|---|
| `inspect_local_file` | 读取任意受支持的单文件，或批量读取 1–32 个文本文件 |
| `grep` | 搜索单个文件或项目树中的内容 |
| `glob` | 按路径模式查找文件 |
| `replace` | 对文件或项目树执行机械批量替换 |
| `run` | 前台执行 Bash 命令 |
| `run_background` | 启动后台 Bash 任务 |
| `job_output` | 查询后台任务并显示最新的未见输出 |
| `job_search` | 检索已保存的后台任务输出，返回原始日志行号 |
| `job_kill` | 终止后台任务的整个进程树 |
| `job_list` | 找回运行中及已留存的终态任务 |

`inspect_local_file`、`grep`、`glob`、`replace` 默认发布。通过控制终端中的 **Bash terminal** 开关启用 shell 工具。启用后，它们与文件工具同属 `mcp__fastctx` 命名空间，工具名称的具体拼写由宿主决定。

### `inspect_local_file`

`inspect_local_file` 读取文本时返回 1 基行号，并支持分页：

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

终态中的续读参数可以直接用于下一次调用。上例继续传入 `offset=160` 即可读取后续内容。

已经知道多个相关文本文件时，应一次批量传入，避免为每个文件额外消耗一轮智能体往返：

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

`files` 形态接受 1–32 个文本文件，严格保持请求顺序，并在同一份 read 预算内装箱。顶层 `limit` 会作为每个未自行设置 limit 的条目的默认值；上例第一个条目用自己的值覆盖默认。某个成员不存在、为空、属于二进制或编码无法判定时，问题会留在该文件自己的段内，其余文件继续处理。预算装满后，末行 `Partial` 会给出下一次调用可原样使用的紧凑 `files=[...]` 数组，包含逐文件 offset、剩余 limit 与 encoding。图片、PDF 和 hex 视图仍使用单文件调用。

`inspect_local_file` 还支持：

- PNG、JPG、GIF、WebP、BMP 图片；
- PDF 文本层和页面渲染图；
- 任意文件的分页 hex 视图；
- UTF-8、BOM 以及常见本地编码。

自动编码判定采用证据充分的结果。编码存在歧义时，错误信息会列出候选和重试方式，可以使用 `encoding` 明确指定：

```json
{
  "file_path": "V:/repo/docs/legacy.txt",
  "encoding": "gbk"
}
```

读取二进制文件时，可以使用：

```json
{
  "file_path": "V:/repo/data/cache.bin",
  "view": "hex"
}
```

### `grep`

`grep` 使用 ripgrep 同源的 Rust regex 引擎：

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

`output_mode` 有四种取值：

- `files_with_matches`：返回命中文件；
- `content`：按文件分组展示匹配内容；
- `count`：返回每个文件的 occurrence 数；
- `summary`：完成全量扫描后返回总数。

`grep` 默认尊重 `.gitignore` 和 `.ignore`，包含隐藏文件，排除 `.git` 与二进制文件。常用筛选参数包括 `glob`、`type`、`case_insensitive`、`multiline` 和 `context`。结果通过 `head_limit` 与 `offset` 分页。

编码判定存疑的文件会进入跳过报告，报告中包含路径、原因和解决参数。单文件可以传 `encoding`，目录搜索可以传 `fallback_encoding`。

### `glob`

`glob` 按相对搜索根的 pattern 查找文件：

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

主要参数：

- `filter_mode: "ignore"`（默认）：只尊重普通 `.ignore` 文件；
- `filter_mode: "all"`：关闭普通 `.ignore` 过滤；
- `output_mode: "paths"`（默认）：每行返回一条绝对路径；
- `output_mode: "details"`：每行返回一个紧凑 JSON 对象，包含路径、字节数和固定九位小数的 RFC 3339 UTC 修改时间；
- `sort: "path"`：按稳定路径顺序排列；
- `sort: "modified"`：按修改时间从新到旧排列；
- `offset` / `limit`：分页读取结果。

`glob` 从不读取 `.gitignore`、`.git/info/exclude` 或用户的 global Git ignore，也不会自动隐藏 `.git`。隐藏文件与 Git 内部文件都是普通候选；不需要的目录应使用 `!target/**`、`!.git/**` 这类负 pattern 明确排除。旧值 `filter_mode: "project"` 仍可反序列化并按 `"ignore"` 执行，但不再发布到工具 schema。`grep` 与 `replace` 的 Git ignore 行为保持不变。

### `replace`

`replace` 适合处理机械、确定性的批量修改，例如符号重命名、import 改写、配置键迁移和固定模式删除。生成式代码修改与逐处语义编辑由宿主的 `apply_patch` 处理。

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

`replace` 会在写入前冻结候选集并统计完整命中数。`dry_run` 用于预览，`max_replacements` 用于限制影响范围。

每个文件在提交前都会重新校验。写入采用同目录原子替换，并保留原编码、BOM、换行风格、尾随换行、Unix mode 和未修改字节。并发改动会让对应文件进入失败报告，其他文件继续处理。

### `run`

`run` 前台执行 Bash 命令，返回合并后的 stdout、stderr 和退出码。Windows 使用 Git Bash，macOS 和 Linux 使用系统 Bash。

```json
{
  "command": "cargo test --quiet",
  "filter": "FAILED|panicked|error|test result:",
  "save_output": true,
  "timeout_ms": 180000
}
```

命令运行在非交互环境中。安装、确认和编辑类命令需要带 `-y`、`--no-edit` 等参数。非零退出码会作为执行结果返回。

在 Windows 上，FastCtx 自己创建的所有非交互子进程都默认以无控制台窗口方式启动，包括 Bash 探测、前后台 Bash、分离监督进程和 doctor 探针；用户无需记住任何隐藏窗口参数。若命令本身显式启动 GUI 或新的终端窗口，该可见效果仍会按命令意图发生。

可用 `filter` 指定 Rust 正则表达式（1 至 4096 字节）。FastCtx 在输出进入内存缓冲区前逐行匹配，统计全部命中行，并在令牌预算内返回前 50 条以内的命中片段和原始行号。过滤仅影响返回内容，保留原始退出码。过滤时按行检测编码，已知源编码时建议传入 `encoding`。

过滤结果中的 `Complete` 表示匹配结果已完整展示。超过 64 KiB 的单行会跳过，结果标记为 `Partial` 并注明跳过的行数。如果命令失败或超时且没有命中，结果会尽量附上末尾 3 行，方便排查。

| `save_output` | 前台日志保存方式 |
|---|---|
| 省略 | 默认关闭。在 TUI 的 FastShell 设置中开启“自动保存前台输出”，或设置 `fastshell.auto_save_output = true`，重新连接后生效。开启后，只有输出被省略、截断或无法完整解码时才保留日志。 |
| `true` | 强制保存，短输出也保留。 |
| `false` | 仅在内存中处理输出，本次调用禁用自动保存。 |

将结果中 `Log file` 后的路径传给 `grep` 即可搜索日志，也可用 `inspect_local_file` 按原始行号读取。日志保留过滤前的输出和源编码，去除 ANSI 控制序列并统一换行符。日志可能含有敏感信息。

开启保存时，超过 64 KiB 的输出可能使用私有临时文件。单次最多保留前 32 MiB，超限时会明确提示。每次保存时，FastCtx 清理 `~/.fastctx/run-logs/` 下存放满 7 天的日志，再按从旧到新的顺序回收，最多保留 128 份、合计 128 MiB。后台任务单独计算容量。

#### 命令环境

stdio MCP server 拿不到用户配置的环境：宿主会清空子进程环境，只补回一份固定的核心变量名单，因此 `JAVA_HOME`、`GOPATH`、`CUDA_PATH` 这类变量根本到不了 FastCtx，也就到不了它执行的命令。

在 Windows 上，FastCtx 会把操作系统为该用户持久保存的环境恢复回来——即 Windows **环境变量**对话框里的系统变量与用户变量——再把宿主实际提供的那份覆盖在上面，宿主值始终优先。`PATH` 是唯一的例外，按并集处理：传入的搜索路径原样保留在前，只把它尚未包含的持久化目录追加在后。macOS 和 Linux 上，登录 shell 本就会加载用户环境所在的 profile，因此不做任何重建。

`run` 与 `run_background` 默认使用登录 shell（`bash -lc`），以便 nvm、pyenv、rustup 这类由 profile 管理的工具链能被解析；传 `login_shell: false` 可使用干净的 `--noprofile --norc` shell。Windows 上，登录 shell 会拿到完整的 Windows 搜索路径，除非 `MSYS2_PATH_TYPE` 已被显式设置——那种情况下尊重该选择。

有两个环境变量用于配置这套行为。两者都既可从持久化环境读取，也可写在宿主 MCP server 配置中 FastCtx 条目的 `env` 表里：

| 变量 | 作用 |
| --- | --- |
| `FASTCTX_INHERIT_ENVIRONMENT=0` | 跳过恢复，命令使用宿主提供的环境。 |
| `FASTCTX_BASH` | 指定所用 Bash 的绝对路径。FastCtx 要求 GNU Bash，且绝不接受 `System32\bash.exe` 这个 WSL 启动器。 |

### `run_background`

`run_background` 启动后台 Bash 任务并立即返回 job id，适合构建、测试、开发服务器和其他长时间运行的命令。

每个任务由独立监督进程管理，不归 MCP server 所有。server 退出、ChatGPT / Codex 重启或切换会话时，任务仍会继续运行，直到命令自然结束或被 `job_kill` 终止。后台任务不提供超时参数。

输出与退出状态保存在 `~/.fastctx/jobs/`，新会话可以凭同一任务 ID 继续读取。任务启动时会返回纯文本日志路径，供 `inspect_local_file` 和 `grep` 回查。单个任务的日志和行索引合计达到启动时的 `fastshell.job_storage_limit_mib` 上限后，FastCtx 继续读取进程输出，停止追加日志并提示截断，保留命令的实际退出码。

默认情况下，成功的文本响应只显示本会话跟踪的运行中任务数量，每次最多提醒 3 个新结束的任务，优先显示失败、被终止或中断的任务。每个结束状态只提醒一次。状态在调用工具时刷新，空闲时没有推送。可用 `job_list` 查看任务清单，用 `job_output` 跟踪单个任务。

如需每次查看任务 ID、状态和运行时长，在 TUI 中开启“详细后台状态”，或设置 `fastshell.detailed_background_status = true` 后重新连接。详细模式会持续显示已结束的任务，直到本会话用 `job_output` 或 `job_kill` 处理该任务。

### `job_output`

`job_output` 查询一个后台任务（也能查询此前会话启动的任务），返回 `running`、`exited` 或 `interrupted` 状态，以及调用方尚未看到的最新输出。`wait_ms`（0–240000，默认 30000）是这次查询最多可以花多久：任务结束即返回，否则等满这个窗口，中间新行不会让调用提前返回。需要立刻拍快照就传 `wait_ms=0`；只有手上没有其他事可做时才应调大它，因为这次调用会一直阻塞。当前格式的输出过长时按窗口交付——装得下的最新若干行，加上首次调用时日志开头的一段——并由一条注给出被跳过的确切行号区间和可供读取的日志路径。该日志的行号与 `after_seq` 使用的 `seq` 是同一套编号，因此在两个工具之间移动无需换算。上一版分段格式写出的记录仍可读取，也兼容旧监督进程继续追加；但它不会假装拥有直接日志坐标，旧环形窗口已经淘汰的字节也无法恢复。

只有任务结束后才会出现 `Complete`；开发服务器或 watcher 可能永远不会到达该状态。当前格式后台任务的日志会保留每一行，所以响应里没展示的内容，一次 `inspect_local_file` 或 `grep` 就能取回；只有上一版格式创建的存量记录受前述兼容边界限制。

### `job_search`

传入 `job_id` 和区分大小写的正则表达式 `pattern`。设置 `literal: true` 可按字面量匹配。结果包含原始日志行号、命中片段，默认附带前后各 1 行。需要续查时，沿用查询参数并传入返回的 `after_seq`。检索使用当次日志快照，游标独立于 `job_output`。可通过 `encoding` 指定日志编码。

### `job_kill`

`job_kill` 终止指定后台任务及其整个进程树。任务已经自然退出时，调用会返回现有退出状态。

### `job_list`

`job_list` 默认使用 `status="running"`，只返回运行中的任务。显式传 `status="finished"` 可查看保留的已退出或已中断记录；确实需要两种生命周期时才用 `status="all"`。每种生命周期内按时间从新到旧排序；`offset` 用于续页，`limit` 只覆盖本次调用的已保存页大小。

终态记录没有 TTL。只有当前用户的 `fastshell.job_storage_limit_mib` 超限时，FastCtx 才会从最旧终态记录开始回收；默认上限为 1024 MiB。运行中的任务及其记录永不被回收。`fastshell.max_running_jobs` 限制该用户全部 FastCtx 会话合计的并发后台任务数，默认 128。`fastshell.job_list_limit` 是默认每页数量，默认 20、有效范围 1–100，TUI 预设为 10 / 20 / 50 / 100。三项设置保存后都立即生效，无需重新接入。

TUI 的 **Jobs** dashboard 直接扫描同一份当前用户 registry，但只显示当前仍在运行的任务，并汇总所有 FastCtx server 与 TUI 实例。任务结束后会从列表消失，同时短暂提示其保留输出仍可由智能体通过 `job_output` 读取。界面按真实来源会话标签分组，并显示 workspace、server PID 与父进程信息；列表用固定列对齐相对时间和 job id，过长的 ASCII/CJK 命令会在同一右边界显示省略号。右侧详情显示精确到秒的 UTC 开始时间和实时 `HH:MM:SS` 已运行时长。输出仍支持水平和纵向移动；页脚固定为一行，优先保留关键按键，并在宽度允许时补充 `←/→ 输出`、`PgUp/PgDn 滚动` 与 `F 跟随`。ChatGPT / Codex 没有向 MCP server 暴露对话标题或 id，因此 FastCtx 不会伪造一个对话名。

## 安全与隐私

FastCtx MCP server 继承宿主进程的本地权限。

| 能力 | 默认状态 | 访问范围 |
|---|---|---|
| `inspect_local_file` / `grep` / `glob` | 开启 | 宿主进程有权读取的本地文件 |
| `replace` | 开启 | 本地文件写入，带 dry-run、CAS 和原子替换保护 |
| Bash 工具 | 关闭 | 用户启用后可执行 Bash 命令 |
| TUI 更新检查 | npm 与 GitHub Release 启动时开启 | 从 `registry.npmjs.org` 与 GitHub 的 `releases/latest` 网页重定向获取版本元数据；下载必须由用户确认 |
| MCP runtime 网络请求 | 无 | `serve` 与工具调用不产生遥测或更新流量 |

启动检查只会发送 FastCtx 版本、常规 HTTPS 请求元数据，以及 npm 的标准仓库请求；不会发送仓库路径、任务数据或文件内容。后台任务的命令、工作目录、输出与退出状态只保存在当前用户的私有目录 `~/.fastctx/jobs/` 中；当前格式任务使用完整纯文本日志。FastCtx 不会上传这些数据。Bash 命令仍可按照命令本身访问网络。预构建版本已经内嵌 PDF 引擎。

MCP server 位于宿主文件沙箱之外。需要逐次确认写入和命令执行时，可以配置：

```toml
[mcp_servers.fastctx]
default_tools_approval_mode = "writes"
```

- `writes`：确认 `replace` 和 shell 执行工具；
- `prompt`：确认全部工具调用。

`replace` 默认随文件工具发布。宿主的 read-only 模式只覆盖宿主自身工具，MCP 写入仍按 server 权限执行。依赖只读边界时，请同时设置 `writes` 或 `prompt`。

## FastCtx 会修改什么

FastCtx 使用或管理以下内容：

- `~/.fastctx/bin/fastctx(.exe)`：稳定的自安装二进制；
- `~/.fastctx/config.toml`：控制终端配置与接入回执；
- `~/.fastctx/jobs/`：由 `run_background` 按需创建的持久后台任务记录与当前格式完整输出日志；
- `~/.codex/config.toml` 中的 `[mcp_servers.fastctx]`，其中包括 `tool_timeout_sec = 300`；
- `direct_only_tool_namespaces` 中的 `mcp__fastctx` 元素；
- `~/.codex/AGENTS.md` 中带边界标记的 FastCtx 段；
- 用户确认后的 `tool_output_token_limit` 档位值。

FastCtx 使用 `toml_edit` 修改已有 TOML，保留注释、格式和其他配置。移除按写入所有权逐项撤销，用户后续改动会保留；删除 `~/.fastctx/` 前会先终止所有运行中的后台任务。

## License

FastCtx 采用 Apache License 2.0。

This product includes FastCtx
(https://github.com/yc-duan/fastctx), Copyright (c) 2026 yc-duan,
used under the Apache License 2.0.

FastCtx is redistributed and/or modified here by the maintainer of
this distribution. Any such change is that maintainer's own work
and their sole responsibility. It is not endorsed by, not
supported by, and not attributable to the author of FastCtx, who
accepts no liability of any kind arising from this distribution or
from anything built on top of it.

内嵌 Pdfium 的第三方许可见 [`THIRD_PARTY_LICENSES.md`](./THIRD_PARTY_LICENSES.md)。

## 致谢

感谢 [linuxdo](https://linux.do/) 社区的讨论、分享与反馈。
