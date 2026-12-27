# Rust Yu Windows 分发说明

Rust Yu 提供三种发布形态：NSIS 安装版、便携 ZIP 和 Scoop 便携包。三者共用同一个 Tauri GUI 和 Rust 工作流；区别只在启动器如何管理应用自身的状态和升级入口。

## 安装版

安装版由 Tauri NSIS 目标生成，默认安装到受保护目录，并沿用管理员 GUI 启动流程。安装版的缓存、备份、安装监控和报告存放在当前用户的 Rust Yu 应用数据目录。卸载 Rust Yu 时，NSIS hook 会先要求 GUI 清理受保护的启动任务，失败就中止卸载。

```powershell
Set-Location .\src-tauri
npx tauri build --target x86_64-pc-windows-msvc --bundles nsis
```

## 便携版

先得到 x64 目标的 `rust-yu-tauri.exe`（工作区默认输出在 `src-tauri\target\x86_64-pc-windows-msvc\release`），再从仓库根目录运行：

```powershell
.\tools\release\package-portable.ps1 `
  -BinaryPath .\src-tauri\target\x86_64-pc-windows-msvc\release\rust-yu-tauri.exe
```

脚本生成 `dist\portable\rust-yu-portable\` 和同名 ZIP。目录中包含 EXE、`portable.flag` 和说明文件；第一次启动会在 EXE 同级创建 `data\`。便携数据根目录统一供以下内容使用：

- SQLite 程序缓存和图标缓存；
- 日志、删除前备份、安装监控快照和卸载报告/导出文件；
- 启动过程中不创建 Rust Yu 的管理员计划任务，也不依赖安装目录注册表配置。

便携版必须放在用户可写的本地目录。启动器会拒绝把 `data\` 解析为符号链接或普通文件，并用独立的实例互斥体命名空间隔离同一用户下的安装版。图标缓存同时受 Tauri `$RESOURCE/data/icon-cache/**/*` 资产范围保护。

## Scoop 包（便携 GUI）

先使用 Tauri CLI 构建包含内嵌前端的 x64 release 可执行文件（不要仅运行不带 `custom-protocol` 的 `cargo build --release`）：

```powershell
Set-Location .\src-tauri
npx tauri build --target x86_64-pc-windows-msvc --no-bundle
```

再从仓库根目录运行 Scoop 打包脚本：

```powershell
.\tools\release\package-scoop.ps1
```

脚本会校验 EXE 的 PE 架构为 AMD64（`0x8664`），并输出：

- `dist\scoop\rust-yu-<version>-windows-x64.zip`（含 `rust-yu-tauri.exe`、`portable.flag`、`rust-yu.ps1` 和 `README.txt`）及 `.sha256` 校验文件；
- `dist\scoop\install-local.ps1` 与 `dist\scoop\README.txt`：将整个 `dist\scoop\` 目录复制到另一台 Windows 10/11 机器后，执行 `.\install-local.ps1` 即可通过 Scoop 离线安装；
- `bucket\rust-yu.json`：面向 `jasoft/rust_yu` 的 GitHub Release Scoop 清单（推送该清单并上传对应 Release ZIP 后，可在任意机器执行 `scoop bucket add rust-yu https://github.com/jasoft/rust_yu` 和 `scoop install rust-yu`）。

由于 `bootstrap.rs` 拒绝便携版 `data\` 为符号链接或 Junction，Scoop 清单不使用 `persist`，而是通过 `post_install` 与 `pre_uninstall` 钩子在真实目录 `$dir\data` 与 `$persist_dir\data` 之间自动迁移数据。命令行 shim 通过 `rust-yu.ps1` 调用 `Start-Process`，以正常触发 UAC 提权，避免直接 shim `requireAdministrator` EXE 产生错误 `740`。

如果目标 Windows 10 机器未预装 Microsoft Edge WebView2 Runtime，可先执行 `scoop install extras/webview2` 或 `winget install Microsoft.EdgeWebView2Runtime`。

## 架构和兼容性

- 发布目标：Windows 10/11 x64（`x86_64-pc-windows-msvc`）。ARM64 开发机只作为运行和测试环境，不作为发布目标。
- Rust Yu 的卸载、注册表和系统集成功能仍需要管理员令牌；便携不等于绕过 UAC。
- 在发布前运行 `tools\release\Test-Package-Portable.ps1` 和 `tools\release\Test-Publish-Release.ps1`。
- 在 Parallels Windows ARM 开发机上，先确保 x64 MSVC linker (`link.exe`) 在 `PATH` 中，再运行 `cargo build -p rust-yu-tauri --release`；随后运行 Tauri 的 NSIS 打包命令。仓库配置会自动选择 `x86_64-pc-windows-msvc`，不能依赖当前主机架构推断发布架构。

## 数据恢复和迁移

安装版与便携版故意不自动互相复制数据，避免把旧机器的备份或路径快照静默带入新环境。用户需要迁移时，应在应用内导出报告；备份会话应通过恢复中心在同一数据根目录中使用。

### 卸载记录与 leftover 恢复

- 卸载记录来自已完成或失败的真实 `UninstallJob` 快照，程序名取自该任务的 `InstalledProgram`，不会用演示名称补位。
- 每个成功清理结果保存其实际 `backup_id`；卸载记录只按这个 ID 关联备份，不根据相似名称或路径猜测。
- 文件、目录和注册表项在删除前写入持久化备份。记录详情中的“恢复 leftover”与“备份与恢复”页面调用同一条恢复路径，均采用只创建、不覆盖策略。
- 删除卸载报告只删除报告副本，不会顺带删除备份载荷。没有 `backup_id` 的旧报告、跳过清理的任务和不支持备份的系统集成项不会伪装成可恢复。
