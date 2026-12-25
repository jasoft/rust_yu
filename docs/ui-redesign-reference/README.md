# Rust Yu 界面重设计参考（实测截图 + 逆向规格）

> 采样日期：2026-12-25 · 版本 `0.1.3` · 采样环境：Windows 11 x64、DPI 缩放 200%、窗口 2800×1760
> 采样方式：启动 debug 版 `rust-yu-tauri.exe`，通过 UI Automation + 窗口截图逐页操作；卸载流程使用 `.resources/Xplorer_0.3.1_x64.msi` 真实安装后完整走完。
> 全部截图位于 [`screenshots/`](./screenshots)，共 23 张，均为真实桌面原生窗口截图（非浏览器预览、非设计稿）。
>
> **2026-12-25 修复记录**：本文档发现的两个 UI 缺陷已修复并复测——「证据与策略」死入口已删除（侧栏 14 → 13 项），`npm run dev` 已绑定 `127.0.0.1`。原缺陷截图保留供对照，修复后状态见 §5 与 §7 A.1。

---

## 1. 这次采样到底做了什么

1. `msiexec /i Xplorer_0.3.1_x64.msi /qn` 安装测试夹具，ARP 键 `HKLM\...\Uninstall\{93CA8C7C-F9B0-4FA3-B0EE-7DFDE701112A}` 写入成功。
2. 打开 Rust Yu，刷新列表 → 搜索 `Xplorer` → 选中 → 进入卸载向导，逐步截图。
3. 走完 确认 → 卸载与扫描 → （复核被跳过）→ 完成，并在「卸载记录」中确认任务已落库。
4. 卸载后校验：ARP 键消失、`C:\Program Files\Xplorer\` 目录消失，说明这是真实卸载而不是演示模式。
5. 逐个点击侧栏 14 个入口截图，用于建立页面清单。

因此本目录的截图可以直接当作「当前实现的真实基线」，重设计后可以逐张对比。

---

## 2. 复现环境（踩过的坑）

debug 版 Tauri 不内嵌前端资源，而是连 `tauri.conf.json` 里的 `devUrl` = `http://localhost:11000`。两个必须注意的点：

- **必须先起 Vite，否则窗口显示 `localhost 拒绝连接`。** 这不是程序缺陷。
- **（已修复）`npm run dev` 曾经只监听 IPv6 `::1`，WebView2 走 IPv4 `127.0.0.1`，仍然连不上。** 现在 `vite.config.ts` 的 `server.host` 已显式设为 `127.0.0.1`，`dev` 与 `dev:preview` 都能被桌面窗口访问。

```powershell
cd src-tauri\src-frontends\webui
npm run dev                  # 已绑定 127.0.0.1:11000（旧版本需用 dev:preview）

# 另开一个提权终端（GUI 带 requireAdministrator 清单）
.\target\x86_64-pc-windows-msvc\debug\rust-yu-tauri.exe
```

另外：MSI 安装需要管理员权限，普通权限下 `msiexec` 会返回 `1603 / Error 1925`。

---

## 3. 设计令牌（`src/index.css:3-29`）

当前是一套 Fluent Light 语义变量，重设计应当**继续复用**而不是另起一套：

| 令牌 | 值 | 用途 |
|---|---|---|
| `--blue` | `#0878ec` | 主色 |
| `--blue-strong` | `#0067d8` | 主色按压/描边 |
| `--blue-soft` | `#e9f4ff` | 主色浅底 |
| `--surface` | `rgba(255,255,255,.92)` | 卡片面 |
| `--surface-soft` | `#f7f9fc` | 次级面 |
| `--sidebar` | `rgba(244,248,252,.9)` + `blur(22px) saturate(120%)` | 侧栏 |
| `--border` | `#d9e1ea` | 主描边 |
| `--border-soft` | `#e9eef3` | 分隔线 |
| `--text` | `#17212b` | 正文 |
| `--muted` | `#687786` | 次要文字 |
| `--faint` | `#8e9aa6` | 提示文字 |
| `--shadow` | `0 10px 30px rgba(42,64,84,.12), 0 1px 3px rgba(42,64,84,.1)` | 外框 |

字号阶梯：`caption 11 / secondary 12 / body 14 / subtitle 16 / title 24 / display 32`（已与 Win11 Fluent 对齐）。

**字体**：`Segoe UI Variable` → `Segoe UI` → `Microsoft YaHei UI`；等宽区域硬编码 `Consolas, "Cascadia Mono", monospace`（散落在约 10 处，建议提成 `--font-mono`）。

背景是全局径向渐变：`radial-gradient(circle at 15% 10%, #fafdff 0, #eef5fa 42%, #e8f0f6 100%)`。

---

## 4. 布局骨架（实测尺寸）

```
┌──────────────────────────────────────────────┐
│ titlebar 48px（仅非 Tauri 环境渲染）          │
├─────────┬────────────────────────────────────┤
│ sidebar │ workspace                          │
│ 182px   │ flex:1, bg rgba(255,255,255,.78)    │
│         │ page padding 20/24/18              │
└─────────┴────────────────────────────────────┘
```

| 元素 | 规格 |
|---|---|
| `.app-frame` | `min 800×600`、1px `rgba(187,200,213,.92)` 边框、无圆角 |
| `.sidebar` | `182px` 固定，`padding 14px 10px 12px`，右侧 1px 分隔 |
| `.nav-button` | 高 `40px`、圆角 `7px`、`gap 11px`、图标 17px、文字 14px |
| 导航选中态 | 底 `#e4f1fd`、字 `#0869c9` 600 字重、左侧 3×21px 蓝色竖条 |
| 导航默认态 | 字 `#4d5c69`，hover 底 `rgba(225,234,242,.82)` |
| 主列表布局 | `grid: minmax(0,1fr) 205px`，gap 14px |
| 过滤胶囊 | 高 `31px`、圆角 `16px`、选中 `#eef7ff` + `#80bdf6` 描边 |
| 主/次/危险按钮 | 高 `38px`、最小宽 `116px`、圆角 `7px`；主按钮 `linear-gradient(#1689ee,#0878df)` |
| 数据表 | react-data-grid，字号 14px，行高约 90px（含双行副标题） |
| 断点 | **只有一处** `@media (max-width:900px)` → 侧栏 146px、详情栏 178px、字号 13px |

---

## 5. 页面清单与截图

侧栏是 **13 个平铺入口**（11 个在上，设置/关于固定底部；开发者工具由设置里的开关动态插入）。原第 9 项「证据与策略」已于 2026-12-25 删除，见 §7 A.1。

| # | 入口 | 页面职责（截图实测文案） | 截图 |
|---|---|---|---|
| 1 | 已安装应用 | 列表 + 右侧详情；顶部 `批量卸载 / 强制卸载 / 刷新`；来源胶囊 `全部335 / 注册表207 / MSI44 / 商店84`；表列 `选择/名称/大小/最后使用时间/安装日期`；页脚 `显示 335 个应用` | [01](./screenshots/01-installed-apps.png) · [02 搜索](./screenshots/02-installed-apps-search.png) |
| 2 | 软件健康 | 4 张统计卡 `平均健康分 80/100 · 需要复核 70 · 启用自启动 76 · 手动更新入口 110`；左侧评分列表（环形分数 + 状态标签 + 检查更新）；右侧「怎么解读」说明栏 | [20](./screenshots/20-health.png) |
| 3 | 自启动管理 | 双 Tab `逐项管理 / 按软件暂停`；统计 `全部项目 258 · 已启用 164 · 已禁用 67 · 目标异常 27`；搜索 + 来源 + 状态 + `显示系统项(142)`；左侧表格 + 右侧详情 | [21](./screenshots/21-startup.png) |
| 4 | 系统清理 | 规则库 `260730`，`检测到 236 / 4075 条规则`；`选择推荐项 / 清空`；规则行列表 | [22](./screenshots/22-system-clean.png) |
| 5 | 文件粉碎 | 顶部免责声明（SSD/TRIM/快照/云副本不可绝对擦除）；`待处理目标 0 个选择`、`添加文件/添加文件夹`；3 档擦除方式卡；`安全分析` | [23](./screenshots/23-file-shredder.png) |
| 6 | 备份与恢复 | 统计 `备份会话 15 · 可恢复项目 85 · 失败待处理 7 · 保护数据量 277.1 KB`；「只创建、不覆盖」策略条；会话列表 | [24](./screenshots/24-backup.png) |
| 7 | 软件残留 | 「安全清理边界」条；目标软件选择器；统计 `发现残留/已选择/选中数据量/受保护`；`清理选中项` | [25](./screenshots/25-residues.png) |
| 8 | 安装监控 | 创建会话表单（已安装程序 / 会话类型 / 有效期 / 额外文件目录 / 额外注册表键）；`生成范围预览` → `开始记录安装前快照`；会话列表 | [26](./screenshots/26-install-monitor.png) |
| 9 | 卸载记录 | 统计 `历史报告 1 · 失败项目 0 · 读取警告 0 · 证据格式 ZIP·JSON·CSV·REG`；任务列表；右侧「选择历史任务」空态 | [16](./screenshots/16-uninstall-history.png) |
| 10 | 浏览器插件 | 按浏览器分卡（`Google Chrome · 2 个配置文件 · 21 个扩展 · 正在运行`）；「缓存与临时文件」可勾选项带体积（399 MB / 634 MB …） | [27](./screenshots/27-browser-plugins.png) |
| 11 | 工具箱 | `8 / 8 个工具` 卡片网格，每卡含一句能力 + 一句安全边界；顶部声明「只负责导航和搜索」 | [28](./screenshots/28-toolbox.png) |
| 12 | 设置 | 显示语言（每种语言独立文件、切换后刷新）；开发者模式开关；「清理安全规则」3 条不可关闭的编号规则 | [29](./screenshots/29-settings.png) |
| 13 | 关于 | 版本卡 `Rust Yu v0.1.3`；三条承诺（安全优先 / 本机处理 / Windows x64）；技术栈 `Tauri v2 · Rust · React` | [30](./screenshots/30-about.png) |

> 原第 9 项「证据与策略」点击后侧栏高亮、主区却回落成「已安装应用」，已于 2026-12-25 删除。修复前现象见 [90-defect-evidence-nav.png](./screenshots/90-defect-evidence-nav.png)，修复后侧栏见 [92-nav-after-evidence-removal.png](./screenshots/92-nav-after-evidence-removal.png)。

---

## 6. 卸载向导逐步解析（重设计的重点目标）

向导是覆盖在应用内的独立层，进入后**整个侧栏被禁用**（`uninstallFlowActive` → `disabled`），只有底部 `停止卸载流程` 能退出。

### 6.1 外壳

- 顶部：盾牌图标 + `卸载向导` / 副标题 `正在处理：Xplorer`；右上角 `第 N / 4 阶段`。
- 步骤条：4 节点 `确认 / 卸载与扫描 / 复核 / 完成`，节点间一条横线；已完成＝绿色对勾，当前＝蓝色实心编号，未来＝灰色空圈。

### 6.2 阶段 1 · 确认（[截图](./screenshots/10-uninstall-1-confirm.png)）

标题 `确认卸载`、副标题 `请在继续前检查卸载范围和安全选项`。内容是一张**居中窄卡片（约 470px）**，自上而下：

1. 程序行：图标 + `Xplorer` / `Justin Maximillian Kimlim · 13 MB`
2. 琥珀色风险横幅：`检测到中等风险` + 一句解释
3. 「风险影响」表：程序文件将被删除（中等）/ 注册表项将被修改（中等）/ 可能影响其他程序（低）/ 个人数据影响（无）
4. 两张「自动执行」条：保存卸载前程序记录、卸载后扫描残留
5. 底部 `取消` + `开始卸载`

**问题**：卡片只占视口宽度的约 17%，两侧大片空白；风险等级用中文文字（中等/低/无）而非色彩编码，扫读成本高。

### 6.3 阶段 2 · 卸载与扫描（[进度](./screenshots/11-uninstall-2-progress.png) · [扫描中](./screenshots/12-uninstall-2-scanning.png) · [扫描完成](./screenshots/13-uninstall-2-scan-result.png)）

左侧大环形进度（`0` → `分析中` → 完成），右侧「卸载与扫描进度」面板固定 4 行：

| 区块 | 副标题 | 进行中 | 完成 |
|---|---|---|---|
| 程序文件 | `C:\Program Files\Xplorer\` / 安装目录、缓存与快捷方式 | 正在扫描… 探测中 | 已完成 · N 项 |
| 用户数据 | `%APPDATA% · %LOCALAPPDATA%` / 配置、缓存与用户级数据 | 同上 | 同上 |
| 注册表 | `HKCU · HKLM\Software` / 卸载项、设置与文件关联 | 同上 | 同上 |
| 系统集成 | 服务 · 任务 · 驱动 / 仅检查明确关联的系统项 | 同上 | 同上 |

底部两组：`扫描统计`（扫描区域 4/4、发现项目、预计大小、扫描策略＝保守匹配）+ `扫描引擎实时日志`（等宽字体，按时间戳滚动）。

实测耗时约 12 秒（4 个区域），期间无骨架屏，靠环形进度 + 日志维持「在动」的感觉。

### 6.4 阶段 3 · 复核 —— **实测被跳过**

本次扫描发现 0 项残留，点「下一步：查看结果」后**直接跳到第 4/4 阶段**，步骤条上的「复核」显示为已完成但用户从未看到该页。0 结果时跳过是合理的，但步骤条与右上角计数会让人误以为漏看了一页。

### 6.5 阶段 4 · 完成（[截图](./screenshots/14-uninstall-4-complete.png)）

大号绿色对勾圆环 + `Xplorer 已成功卸载`；4 张统计卡 `扫描发现 0 项 / 已清理 0 项 / 保留跳过 0 项 / 释放空间 0 B`；「扫描与清理报告」面板（`展开完整报告` + 时间戳日志）；底部 `查看完整报告` + `完成`。

### 6.6 收尾

点「完成」回到已安装应用列表（[截图](./screenshots/15-uninstall-back-to-list.png)），「卸载记录」中新增一条 `Xplorer 2026/12/25 13:39:54 · df656d8b 成功`。

---

## 7. 现存问题清单（都是实测证据，不是推测）

### A. 功能性缺陷

1. **（已修复）「证据与策略」曾是死入口。** 原先 `navItems` 里有 `{ id: "evidence" }`，`NavKey` 类型也包含它，但渲染分支没有 `activeNav === "evidence"`，于是 fallthrough 到默认的 `AppsStage`：侧栏高亮「证据与策略」，主区却显示「已安装应用」（见 [90-defect-evidence-nav.png](./screenshots/90-defect-evidence-nav.png)）。已从 `navItems` 与 `NavKey` 中删除该项，并同步移除 `app.message_039` 翻译键；`tests/softwareInformationArchitecture.test.mjs` 里的 `removes the ambiguous evidence-and-policy destination` 正是锁定这个决策的既有测试。实机复测：侧栏 13 项且无「证据与策略」，见 [92-nav-after-evidence-removal.png](./screenshots/92-nav-after-evidence-removal.png)。
2. **反向不一致**：`activeNav === "inventory"` 有完整渲染分支（`App.tsx:745`，软件清单对比），但 `navItems` 里没有对应入口，只能从「工具箱」进。

### B. 信息架构

3. 13 个平铺入口没有分组，且「清理/卸载」相关占了 5 个（系统清理、软件残留、备份与恢复、安装监控、卸载记录），语义互相重叠，用户难以判断该去哪。
4. 开发者模式开关会让侧栏**动态多出一项**，造成布局跳变。
5. 「已安装应用」同时承担两种完全不同的任务：浏览管理（列表 + 详情栏）和卸载向导（近全屏流程），进入向导后侧栏整体禁用，无法中途去查别的页面。

### C. 视觉与布局

6. 详情栏硬编码 `205px`，窗口取最小值 800px 时表格可用宽度不足 500px，`大小` 列被截断成 `38 ME…`，并出现横向滚动条（见 [01](./screenshots/01-installed-apps.png) 右上表头）。
7. **侧栏在最小窗口尺寸下被裁切（已实测，且删掉死入口后依然存在）。** 把窗口缩到 `tauri.conf.json` 声明的下限 800×600（DPI 200% → 物理 1600×1200），UI Automation 报出「关于」按钮 `y=1218`、`bottom=1298`，而窗口高度只有 `1200`；`.app-frame` 是 `overflow: hidden`，所以「关于」被切掉且无法滚动到。删除「证据与策略」后该按钮仅上移 88px（原 `y=1306`），仍超出视口——说明根因是侧栏总高超过最小窗口高度，不是某一个入口造成的。证据：[91-defect-sidebar-overflow.png](./screenshots/91-defect-sidebar-overflow.png)（修复前）。
8. **每一行都挂一枚绿色「可分析」胶囊**，零信息量、纯噪声，还和真正的状态标签抢注意力。
9. 四种语义共用同一套绿色：`可分析` / `已启用` / `状态良好` / `成功`。没有图例，也没有色彩区分。
10. 「软件健康」首屏是空转圈（`正在读取程序、自启动和本机使用缓存…`）超过 10 秒，无骨架屏、无局部先出（[20](./screenshots/20-health.png)）。
11. 「系统清理」的空态文字 `没有发现可清理内容` 与仍然可点的 `选择推荐项 / 清空` 并存，操作与状态矛盾。
12. 卸载向导阶段 1 的卡片宽度只占视口约 17%，信息被挤在中间一条，两侧完全空置。

### D. 代码结构（直接决定重设计成本）

13. `App.tsx` **2173 行**，同时容纳 `AppsStage`、`Sidebar`、`SettingsPage`、`AboutPage` 以及注册表值表格。
14. 全部样式在单个 `index.css`（445 行、151 KB，多数规则挤在超长单行里），无法按组件隔离，也无法做 diff review。
15. **没有共享的页面基元**：页头各写各的（`StartupManager.tsx:88`、`HealthCenter.tsx:43` 各自 `<h1>`），统计卡各写各的（`health-stat`、`report-stat`、`stat`），空态/横幅同样重复。违反项目「通用功能必须抽成公共类和函数」的约定，也是重设计时最大的返工来源。
16. 只有 1 个断点（900px）；窗口上限未约束，2800px 宽度下所有栅格被等比拉长。
17. i18n 键是不可读的流水号（`app.message_032` … `app.message_044` 就是侧栏 13 项），共 1178 个键 / 2 种语言；改动文案时无法从键名判断影响面。
18. 进度条宽度用内联样式现算（`FileShredderPage.tsx:70`、`DeveloperToolsPage.tsx:252`）。

---

## 8. 给重设计的落地建议

**必须保留的行为约束**（这些是产品安全模型，不是视觉偏好）：

- 分析（dry-run）→ 确认 → 执行 → 复核，这条顺序在卸载、清理、粉碎、自启动四类流程里都不能合并。
- 未确认归属的项目默认保留；清理前必须备份，备份失败即中止。
- 界面文字 100% 走 i18n，中英两份键与占位符完全一致（`test:i18n` 会校验）。
- 复用现有 Fluent Light 令牌，不引入第二套深色主题。
- 管理权限边界、UAC 提权入口保持不变。

**建议的结构性改造**（按收益排序）：

1. ~~先补 `evidence` 页或直接删掉该入口~~ —— 已按既定决策删除（见 §7 A.1）。下一步应处理 §7 C.7 的侧栏最小高度裁切。
2. 抽出 4 个基元组件：`PageHeader`（图标+标题+副标题+右侧动作）、`StatCard`、`EmptyState`、`Banner(severity)`。现有 14 个页面有 12 个在重复实现它们。
3. 侧栏收敛到 6-7 个一级项并分组，例如：`应用`（已安装/健康/自启动）、`清理`（系统清理/残留/粉碎）、`证据`（备份/安装监控/卸载记录/证据与策略）、`工具`（插件/工具箱），设置与关于固定底部。
4. 详情栏从固定 205px 改为可拖拽或按断点切换为抽屉，并给表格做列优先级（窄屏先隐藏「最后使用时间」）。
5. 去掉全行重复的「可分析」胶囊，把空间留给真实状态（失效安装、目标异常、已启用/已禁用）。
6. 给向导阶段 1 的卡片加最大宽度约束（如 `min(720px, 100%)`），并把风险等级改成色块 + 文字双编码。
7. 拆 `App.tsx`：页面级组件移入 `components/pages/`，样式按组件拆分或引入 CSS Modules，至少让新样式不再追加到那个 151 KB 的单文件里。
8. i18n 键名改为语义化命名（`nav.apps`、`nav.health`…），可与第 2 步一并迁移。

---

## 9. 截图索引

```
screenshots/
├── 01-installed-apps.png            已安装应用（默认首屏）
├── 02-installed-apps-search.png     搜索 Xplorer 后的单结果态
├── 10-uninstall-1-confirm.png       向导 1/4 确认卸载
├── 11-uninstall-2-progress.png      向导 2/4 卸载启动
├── 12-uninstall-2-scanning.png      向导 2/4 四区域扫描中
├── 13-uninstall-2-scan-result.png   向导 2/4 扫描完成（0 项）
├── 14-uninstall-4-complete.png      向导 4/4 卸载完成
├── 15-uninstall-back-to-list.png    完成后回到列表
├── 16-uninstall-history.png         卸载记录（含本次任务）
├── 20-health.png                    软件健康（完整数据态）
├── 21-startup.png                   自启动管理
├── 22-system-clean.png              系统清理
├── 23-file-shredder.png             文件粉碎
├── 24-backup.png                    备份与恢复
├── 25-residues.png                  软件残留
├── 26-install-monitor.png           安装监控
├── 27-browser-plugins.png           浏览器插件
├── 28-toolbox.png                   工具箱
├── 29-settings.png                  设置
├── 30-about.png                     关于
├── 90-defect-evidence-nav.png       缺陷证据（修复前）：证据与策略 → 渲染成已安装应用
├── 91-defect-sidebar-overflow.png   缺陷证据：最小窗口 800×600 下「关于」被裁切
└── 92-nav-after-evidence-removal.png 修复后：侧栏 13 项，已无「证据与策略」
```
