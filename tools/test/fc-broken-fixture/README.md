# FC 损坏应用残留夹具（FC红白机2400个游戏合集 珍藏版）

用于反复测试 Rust Yu 对"损坏安装"（安装目录已丢失、仅剩卸载注册表键）的
卸载残留清理流程。清理成功后注册表键会被删除，届时运行 `Restore` 即可还原
现场重新测试。

## 现场构成

- 注册表键：`HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\{68C12A6E-6C3C-4E2A-B299-155F8CBB86F6}_is1`（22 个值，含中文 DisplayName）
- 安装目录：`E:\FCgames\`（已不存在，unins000.exe 缺失，因此应用呈现为"损坏"状态）
- 备份文件：`fc-broken-app.reg`（UTF-16 .reg，中文无损；已实测 删除→恢复→删除→恢复 循环）

## 用法

```powershell
# 查看当前状态（无需提权）
pwsh Fc-BrokenApp-Fixture.ps1 -Action Status

# 刷新备份（把当前注册表键重新导出到 fc-broken-app.reg，无需提权）
pwsh Fc-BrokenApp-Fixture.ps1 -Action Backup

# 模拟"清理成功"（删除注册表键；删除前强制要求备份文件存在，自动 UAC）
pwsh Fc-BrokenApp-Fixture.ps1 -Action Remove

# 还原现场（导入 fc-broken-app.reg，自动 UAC）
pwsh Fc-BrokenApp-Fixture.ps1 -Action Restore
```

## 已知问题（2026-10-24 已修复）

对该应用执行"卸载残留清理"时流程显示正常，但注册表键从未被删除，重新扫描
仍会出现全部残留项。根因：`src/modules/cleaner/mod.rs` 在删除前调用
`scanner::scope::is_protected_shared_path()` 做共享区域保护，而
`scope.rs` 中的 `contains_sequence(["microsoft", "windows"])` 规则会命中
所有标准卸载键路径（`...\Microsoft\Windows\CurrentVersion\Uninstall\...`），
导致清理在删除前即被跳过，备份会话停留在 `prepared` 状态。

修复：`scope.rs` 新增 `is_specific_uninstall_entry()` 特例——注册表路径且位于
`...\CurrentVersion\Uninstall\<具体应用键>` 时放行；Uninstall 根自身与
Run/RunOnce 等共享分支继续保护。回归测试：
`scope::tests::specific_uninstall_entries_are_cleanable_but_shared_branches_stay_protected`
与 `cleaner::tests::reviewed_cleanup_removes_stale_uninstall_registry_entry`。
已用本夹具实测：清理后 `reg query` 确认键真实消失，备份会话状态转为
`partially_cleaned`（item `delete_succeeded`），`Restore` 可完整还原。

## 应用自身备份

Rust Yu 每次清理前生成的备份会话（`%APPDATA%\rust-yu\backups\`）中，
`7da99a76-...` 与 `f1122827-...`（2026-10-24 11:25 两次清理尝试）已包含
该键的完整内容，可作为第二道恢复来源；本目录的 .reg 文件是独立于应用的
离线副本。
