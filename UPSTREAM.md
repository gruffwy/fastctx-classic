# FastCtx Classic 维护与发布

本仓库维护 Windows x64 版本。稳定分支为 `classic`，候选改动先在 `integration` 验证。Classic 保留上游的九个 MCP 工具和 `serve --enable-shell` 入口，新增 `job_search`。启用 Shell 后共提供十个 MCP 工具。

## 0.3.1 的改动

- 修复 Guarded 模式下并发读取容易耗尽共享输出预算的问题。`job_output` 等待期间不占用输出预算，`run` 执行期间只为命令回执预留额度。两者都在准备返回结果时申请正文额度。
- 共享输出预算耗尽时，简短提示会保留原始错误标记，并说明连接需空闲多久才能重试。

## 0.3.0 的改动

- 新增 `job_search`，可按后台任务 ID 检索日志、查看匹配行上下文，并按原始行号继续查询。
- `run` 支持用 `filter` 在输出截断前按正则表达式筛选行。设置 `save_output=true` 可在容量限制内保存原始输出，再用 `grep` 检索或用 `inspect_local_file` 分页读取。自动保存默认关闭。
- 后台任务运行时默认只显示数量。任务结束后优先提示失败任务，每个任务只提示一次。将 `fastshell.detailed_background_status` 设为 `true` 可恢复详细状态。

## 0.2.10 的改动

- 改进 `inspect_local_file` 和 `grep` 对含四字节扩展字符的 GB18030 中文文本的自动识别，保留 GBK 兼容性。遇到编码冲突或证据不足时，工具会提示用户指定编码。
- 增加空闲连接回归测试。可通过 `scripts/smoke-windows.py` 的 `--idle-seconds` 参数验证空闲后首次调用能否成功。

## 0.2.9 的来源

| 来源 | 采用的改动 |
|---|---|
| [yc-duan/fastctx v0.2.6](https://github.com/yc-duan/fastctx/tree/22b40ea324a186a921dfe38c205e3ffacdf6546d) | 源码基线、测试套件和构建脚本 |
| [sageri/fastctx v0.2.8](https://github.com/sageri/fastctx/tree/b4018727ee0a896f25798804ce86a3ffd0aaada2) | `fe3eaae`、`2da811b` 修复空文件和批量读取，`0d59d3f` 改进超时回执，`37bd939`、`ac1fef1`、`543e22f` 更新测试 |
| [Fooljack/Fast-CTX daab4b4](https://github.com/Fooljack/Fast-CTX/commit/daab4b438c113f90930f414ed7e6f9bbe05698cd) | 移植后台任务退出记录复查、日志首尾重叠处理、独立控制名额和 rmcp 3 的资源发现兼容逻辑 |

Classic 保留上游共享控制中心的启动策略。更新器使用本仓库的稳定发布源，要求 ZIP 同时包含 Pdfium 和 Rust 依赖许可清单。锁文件随依赖更新，依赖策略沿用上游设置。安装包由本仓库源码编译，未引入其他分支的预编译程序或安装器。

## 测试构建

在 Actions 中选择 **Build Windows**，手动选择分支并运行。下载 `windows-x64-<提交 SHA>` 产物，解压外层产物后可见发布 ZIP 和 `SHA256SUMS`。该工作流可单独构建测试包，正式发布还需要 **Classic CI** 全部通过。

**Classic CI** 分别运行 Windows 默认功能、关闭 PDF 和 Release 三组测试与 Clippy 检查，同时检查最低 Rust 版本、依赖策略、许可证、冻结样例和打包脚本。更新依赖后如有许可清单差异，请核对 `license-inventory` 产物，并将核对后的生成文件按原始字节纳入版本控制。

## 本机验收

在仓库根目录用 PowerShell 7 运行以下命令。需要 Git for Windows 和 Python 3。示例使用 0.3.1，下载目录应放在 `target/acceptance/candidate`。每次使用新的解压目录。

```powershell
./scripts/verify-release-assets.ps1 -ReleaseDirectory target/acceptance/candidate
Expand-Archive -LiteralPath target/acceptance/candidate/fastctx-x86_64-pc-windows-msvc.zip -DestinationPath target/acceptance/unpacked
python -X utf8 scripts/smoke-windows.py target/acceptance/unpacked/fastctx.exe 0.3.1 --seconds 60
```

验收程序在临时用户目录中启动两个先后连接的 MCP 客户端，检查工具清单、中文路径、GBK 读取与搜索、命令执行、退出码和日志完整性。测试结束时应返回 12 条心跳并确认后台命令退出码为 7。测试程序本身应以 0 退出。测试不会调用 `apply`，也不会启动外部 Agent。

## 发布

1. 将通过验证的候选提交快进到 `classic`。等待该分支的 **Classic CI** 成功。
2. 下载该次 CI 的 Windows 产物，按上面的步骤验收并记录 ZIP 的 SHA256。确认版本与 `Cargo.toml` 一致。
3. 在相同提交上创建带注释的版本标签。注释首行格式为 `classic-ci:<运行 ID> sha256:<64 位小写 ZIP 摘要>`。使用 `v主版本.次版本.补丁版本` 格式，仅推送这一枚标签。
4. **Release Windows** 检查提交、标签、CI 运行来源、校验值、文件清单和许可文件，再上传验收过的 ZIP 与 `SHA256SUMS`。测试产物保留 14 天，过期后需要重新运行 CI 并验收新包。已发布版本不可覆盖，修订时使用新版本号。

升级和回退时保留旧程序目录。手动管理的客户端只需切换可执行文件路径，并在新会话中确认版本。切换前先处理在跑的任务，跨版本恢复运行中任务不在此项验收范围内。
