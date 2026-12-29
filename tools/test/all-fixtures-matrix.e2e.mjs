import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

const ALL_FIXTURES = [
  {
    id: "xplorer-msi",
    programName: "Xplorer",
    installedKeys: [
      "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{93CA8C7C-F9B0-4FA3-B0EE-7DFDE701112A}",
      "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{93CA8C7C-F9B0-4FA3-B0EE-7DFDE701112A}",
    ],
  },
  {
    id: "legacy-inno",
    programName: "RustYu Legacy Test App",
    installedKeys: [
      "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\rust_yu_legacy_test_app_is1",
      "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\rust_yu_legacy_test_app_is1",
    ],
  },
  {
    id: "inno-dirty",
    programName: "RustYu Dirty Traces Test App",
    installedKeys: [
      "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\rust_yu_dirty_traces_is1",
      "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\rust_yu_dirty_traces_is1",
    ],
  },
  {
    id: "deep-nsis-machine",
    programName: "RustYu Deep Scan Machine",
    installedKeys: [
      "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustYuDeepScanMachine",
    ],
  },
  {
    id: "deep-nsis-user",
    programName: "RustYu Deep Scan User",
    installedKeys: [
      "HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustYuDeepScanUser",
    ],
  },
  {
    id: "deep-nsis-sparse",
    programName: "RustYu Deep Scan Sparse",
    installedKeys: [
      "HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustYuDeepScanSparse",
    ],
  },
  {
    id: "leftover-machine",
    programName: "RustYu Leftover Machine Fixture",
    installedKeys: [
      "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustYuLeftoverMachine",
    ],
  },
  {
    id: "leftover-user",
    programName: "RustYu Leftover User Fixture",
    installedKeys: [
      "HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustYuLeftoverUser",
    ],
  },
  {
    id: "leftover-sparse",
    programName: "RustYu Shared Helper",
    installedKeys: [
      "HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustYuLeftoverSparse",
    ],
  },
];

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const psDriverPath = path.join(__dirname, "Run-AllFixturesMatrixE2E.ps1");
const options = parseArguments(process.argv.slice(2));
const selectedFixtures = options.fixtureIds.map((id) => {
  const match = ALL_FIXTURES.find((item) => item.id === id);
  assert.ok(match, `Unknown fixture id: ${id}`);
  return match;
});

const endpoint = `http://127.0.0.1:${options.port}`;
const evidence = {
  endpoint,
  mode: options.mode,
  selectedFixtures: selectedFixtures.map((f) => f.id),
  startedAt: new Date().toISOString(),
  rounds: {},
};

await mkdir(options.artifacts, { recursive: true });

let browser;
try {
  browser = await connectToWebView(endpoint, options.startupTimeoutMs);
  const page = await findRustYuPage(browser, options.startupTimeoutMs);
  page.setDefaultTimeout(30_000);

  await page.waitForFunction(() => "__TAURI_INTERNALS__" in window);
  await screenshot(page, "00-initial-apps.png");
  await enableDeveloperMode(page);

  if (options.mode === "single" || options.mode === "both") {
    evidence.rounds.single = await runSingleRound(page, selectedFixtures);
  }

  if (options.mode === "both") {
    // 两轮之间原地精确清理残留（不重启 Tauri），确保批量卸载面对的是干净重装状态。
    runFixturesOnlyCleanup();
  }

  if (options.mode === "batch" || options.mode === "both") {
    evidence.rounds.batch = await runBatchRound(page, selectedFixtures);
  }

  evidence.completedAt = new Date().toISOString();
  evidence.success = true;
  await writeEvidence();
  await page.close().catch(() => undefined);
} catch (error) {
  evidence.completedAt = new Date().toISOString();
  evidence.success = false;
  evidence.error = error instanceof Error ? `${error.name}: ${error.message}\n${error.stack ?? ""}` : String(error);
  await writeEvidence();
  throw error;
} finally {
  await browser?.close().catch(() => undefined);
}

async function runSingleRound(page, fixtures) {
  const round = { startedAt: new Date().toISOString(), installResults: [], results: [] };
  round.installResults = await installFixtures(page, fixtures, "single");
  await screenshot(page, "single-00-installed.png");

  await page.getByTestId("nav-apps").click();
  await refreshProgramList(page);

  for (const [index, fixture] of fixtures.entries()) {
    const startedAt = Date.now();
    try {
      const result = await uninstallFixtureSingle(page, fixture, index + 1);
      round.results.push({ ...result, status: "passed", durationMs: Date.now() - startedAt });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      await screenshot(page, `single-error-${slug(fixture.id)}.png`).catch(() => undefined);
      round.results.push({
        id: fixture.id,
        programName: fixture.programName,
        status: "failed",
        error: message,
        durationMs: Date.now() - startedAt,
      });
      // 若向导仍打开，尽力关闭后继续跑剩余夹具以收集完整矩阵报告。
      await recoverToAppsPage(page);
    }
  }

  round.completedAt = new Date().toISOString();
  const failed = round.results.filter((r) => r.status === "failed");
  round.passedCount = round.results.length - failed.length;
  round.failedCount = failed.length;
  await writeEvidence();
  if (failed.length > 0 && options.mode === "single") {
    throw new Error(`单独卸载矩阵有 ${failed.length} 项失败：${failed.map((f) => f.id).join(", ")}`);
  }
  return round;
}

async function runBatchRound(page, fixtures) {
  const round = {
    startedAt: new Date().toISOString(),
    installResults: [],
    selected: [],
    rows: [],
    postInstallMissingKeys: [],
    remainingInstalledKeys: [],
    remainingPrograms: [],
  };
  await page.getByTestId("nav-developer").click();
  await page.getByTestId("developer-tools").waitFor({ state: "visible" });
  round.installResults = await installFixtures(page, fixtures, "batch");
  await screenshot(page, "batch-00-installed.png");

  // 安装完成后直接核验 Windows ARP 注册表键，确保每个 fixture 确实已安装到位。
  round.postInstallMissingKeys = fixtures
    .filter((fixture) => !fixture.installedKeys.some((key) => registryKeyExists(key)))
    .map((fixture) => ({ id: fixture.id, checkedKeys: fixture.installedKeys }));
  if (round.postInstallMissingKeys.length > 0) {
    await writeEvidence();
    throw new Error(`批量阶段安装后缺少 ARP 注册表键：${JSON.stringify(round.postInstallMissingKeys)}`);
  }

  await page.getByTestId("nav-apps").click();
  await refreshProgramList(page);

  // 清空可能残留的批量选择。
  const dismissBtn = page.locator(".apps-batch-bar .batch-dismiss");
  if ((await dismissBtn.count()) > 0 && (await dismissBtn.isEnabled())) {
    await dismissBtn.click();
  }

  const search = page.getByTestId("program-search");
  for (const fixture of fixtures) {
    await search.fill(fixture.programName);
    const row = await findProgramRow(page, fixture.programName);
    const checkbox = row.locator('input[type="checkbox"]').first();
    await checkbox.waitFor({ state: "visible", timeout: 15_000 });
    if (!(await checkbox.isChecked())) {
      await checkbox.click();
    }
    assert.equal(await checkbox.isChecked(), true, `${fixture.programName} checkbox must be checked`);
    round.selected.push(fixture.id);
  }
  await search.fill("");
  await screenshot(page, "batch-01-selected.png");

  const runBarBtn = page.locator(".apps-batch-bar .batch-run");
  await runBarBtn.waitFor({ state: "visible" });
  await runBarBtn.click();

  const modal = page.locator(".batch-uninstall-modal");
  await modal.waitFor({ state: "visible" });
  await screenshot(page, "batch-02-preview.png");

  const startBtn = modal.locator("footer .primary-button");
  assert.equal(await startBtn.isEnabled(), true, "批量卸载启动按钮必须可用");
  await startBtn.click();

  const outcomeSummary = modal.getByTestId("batch-outcome-summary");
  // 全量 9 个夹具串行执行卸载 + 残留扫描，预算给足 30 分钟。
  await outcomeSummary.waitFor({ state: "visible", timeout: 1_800_000 });
  await screenshot(page, "batch-03-complete.png");

  round.summaryText = await outcomeSummary.innerText();
  round.rows = await modal.locator(".batch-row").evaluateAll((nodes) =>
    nodes.map((node) => ({
      statusText: node.querySelector(".batch-status")?.textContent?.trim() ?? "",
      statusClass: node.querySelector(".batch-status")?.className ?? "",
      name: node.querySelector("strong")?.textContent?.trim() ?? "",
      message: node.querySelector("small")?.textContent?.trim() ?? "",
      error: node.querySelector("em")?.textContent?.trim() ?? "",
      trailing: node.querySelector("b")?.textContent?.trim() ?? "",
      hasResidueAction: Boolean(node.querySelector(".batch-row-actions")),
    })),
  );

  // 关闭弹窗并强制刷新程序列表，校验卸载结果既反映在队列汇总也真实落盘到系统。
  await modal.locator("footer .secondary-button").click();
  await modal.waitFor({ state: "hidden", timeout: 15_000 }).catch(() => undefined);

  await refreshProgramList(page);
  await screenshot(page, "batch-04-after-refresh.png");

  const failedRows = round.rows.filter((r) => !r.statusClass.includes("completed") || r.statusClass.includes("failed") || r.statusClass.includes("cancelled"));
  round.passedCount = round.rows.length - failedRows.length;
  round.failedCount = failedRows.length;

  // 逐项核验 Windows ARP 卸载键已清除（与 developer.rs installed_keys 一致）。
  round.remainingInstalledKeys = fixtures.flatMap((fixture) =>
    fixture.installedKeys
      .filter((key) => registryKeyExists(key))
      .map((key) => ({ id: fixture.id, key })),
  );

  // 逐项核验刷新后的已安装程序列表中不再出现已卸载夹具。
  for (const fixture of fixtures) {
    await search.fill(fixture.programName);
    await new Promise((resolve) => setTimeout(resolve, 200));
    const names = await page.locator(".rdg-row .program-grid-name-cell").allTextContents();
    const stillVisible = names.some((name) => name.trim().toLowerCase() === fixture.programName.toLowerCase());
    if (stillVisible) {
      round.remainingPrograms.push({ id: fixture.id, programName: fixture.programName });
    }
  }
  await search.fill("");

  round.completedAt = new Date().toISOString();
  await writeEvidence();

  assert.equal(round.rows.length, fixtures.length, "批量卸载队列行数必须等于选中夹具数量");
  assert.equal(
    round.failedCount,
    0,
    `批量卸载有 ${round.failedCount} 项未完成或失败：${JSON.stringify(failedRows)}`,
  );
  assert.deepEqual(
    round.remainingInstalledKeys,
    [],
    `批量卸载后仍有夹具 ARP 卸载键残留：${JSON.stringify(round.remainingInstalledKeys)}`,
  );
  assert.deepEqual(
    round.remainingPrograms,
    [],
    `批量卸载刷新后仍有夹具出现在程序列表中：${JSON.stringify(round.remainingPrograms)}`,
  );
  return round;
}

async function enableDeveloperMode(page) {
  const devNav = page.getByTestId("nav-developer");
  if (await devNav.isVisible().catch(() => false)) {
    await devNav.click();
    await page.getByTestId("developer-tools").waitFor({ state: "visible" });
    return;
  }
  await page.getByTestId("nav-settings").click();
  const toggle = page.getByTestId("developer-mode-toggle");
  await toggle.waitFor({ state: "visible" });
  if ((await toggle.getAttribute("aria-checked")) !== "true") await toggle.click();
  await devNav.click();
  await page.getByTestId("developer-tools").waitFor({ state: "visible" });
}

async function installFixtures(page, fixtures, roundLabel) {
  const fixtureCatalog = page.getByTestId("developer-fixture");
  await waitFor(async () => (await fixtureCatalog.count()) >= fixtures.length, 30_000, `${roundLabel} fixture catalog`);

  if (fixtures.length === ALL_FIXTURES.length) {
    await page.getByTestId("developer-install-all").click();
  } else {
    // 先全部取消勾选，再只勾选本次选中的夹具。
    const allCards = await fixtureCatalog.all();
    for (const card of allCards) {
      if ((await card.isEnabled()) && (await card.getAttribute("aria-pressed")) === "true") {
        await card.click();
      }
    }
    for (const fixture of fixtures) {
      const card = page.locator(`[data-testid="developer-fixture"][data-fixture-id="${fixture.id}"]`);
      assert.equal(await card.isEnabled(), true, `${fixture.id} installer must be available`);
      await card.click();
      assert.equal(await card.getAttribute("aria-pressed"), "true", `${fixture.id} must be selected`);
    }
    await page.locator(".developer-fixtures footer .primary-button").click();
  }

  await page.getByTestId("developer-confirm-install").click();

  // 安装全部 9 个夹具最长可能需要 ~12 分钟（单个超时 300s）。
  for (const fixture of fixtures) {
    const result = page.locator(
      `[data-testid="developer-fixture"][data-fixture-id="${fixture.id}"] [data-testid="developer-fixture-result"]`,
    );
    await waitFor(async () => {
      if ((await result.count()) !== 1) return false;
      const status = await result.getAttribute("data-status");
      return ["installed", "reboot_required", "failed"].includes(status ?? "");
    }, 600_000, `${roundLabel} ${fixture.id} installation result`);
  }

  const results = await Promise.all(
    fixtures.map(async (fixture) => {
      const result = page.locator(
        `[data-testid="developer-fixture"][data-fixture-id="${fixture.id}"] [data-testid="developer-fixture-result"]`,
      );
      return { fixture_id: fixture.id, status: await result.getAttribute("data-status") };
    }),
  );

  const failed = results.filter((r) => r.status === "failed");
  if (failed.length > 0) {
    await screenshot(page, `${roundLabel}-install-failed.png`);
    throw new Error(`${roundLabel} 阶段有夹具安装失败：${JSON.stringify(failed)}`);
  }
  return results;
}

async function uninstallFixtureSingle(page, fixture, artifactIndex) {
  const search = page.getByTestId("program-search");
  await search.fill(fixture.programName);
  const row = await findProgramRow(page, fixture.programName);
  await row.locator(".program-grid-name-cell").click();
  await page.getByTestId("program-uninstall").click();

  const workflow = page.getByTestId("uninstall-workflow");
  await workflow.waitFor({ state: "visible" });
  assert.equal(await workflow.getAttribute("data-workflow-stage"), "confirm");
  await page.getByTestId("workflow-start").click();

  const scan = page.getByTestId("workflow-scan");
  await scan.waitFor({ state: "visible", timeout: 420_000 });
  assert.equal(await workflow.getAttribute("data-workflow-stage"), "scan");
  assert.equal(await page.getByTestId("workflow-uninstall").count(), 0);
  assert.equal(await page.getByTestId("workflow-cleanup").count(), 0);

  const uninstallerRow = page.getByTestId("workflow-uninstaller-row");
  await uninstallerRow.waitFor({ state: "visible" });
  const uninstallerState = (await uninstallerRow.getAttribute("data-state")) ?? "";
  if (uninstallerState === "failed") {
    const errorText = await page.locator(".uninstall-error").first().textContent().catch(() => "");
    throw new Error(`${fixture.programName} 卸载器执行失败：${errorText?.trim() ?? "（无详情）"}`);
  }

  await waitFor(
    async () => (await scan.getAttribute("data-scan-status")) === "complete",
    900_000,
    `${fixture.programName} residue scan`,
  );

  // 确保扫描结束后不会自动跳转，必须等待人工点击“下一步”。
  await new Promise((resolve) => setTimeout(resolve, 1_200));
  assert.equal(await workflow.getAttribute("data-workflow-stage"), "scan", "scan results must wait for explicit Next");
  assert.equal(await page.getByTestId("workflow-scan-next").count(), 1);
  await screenshot(page, `single-${String(artifactIndex).padStart(2, "0")}-${slug(fixture.id)}-scan.png`);

  await page.getByTestId("workflow-scan-next").click();
  await waitFor(
    async () => ["review", "complete"].includes((await workflow.getAttribute("data-workflow-stage")) ?? ""),
    30_000,
    `${fixture.programName} post-scan stage`,
  );

  let reviewCount = 0;
  let reviewRows = [];
  if ((await workflow.getAttribute("data-workflow-stage")) === "review") {
    const review = page.getByTestId("workflow-review");
    const traceRows = review.locator(".trace-row");
    reviewCount = await traceRows.count();
    reviewRows = await traceRows.evaluateAll((nodes) =>
      nodes.map((node) => {
        const checkbox = node.querySelector('input[type="checkbox"]');
        const confidence = node.querySelector(".confidence");
        return {
          path: node.querySelector(".trace-name small")?.textContent?.trim() ?? "",
          selected: checkbox instanceof HTMLInputElement && checkbox.checked,
          confidenceClass: confidence?.className ?? "",
          confidenceText: confidence?.textContent?.trim() ?? "",
        };
      }),
    );

    if (fixture.id === "legacy-inno") {
      const installPrefix = "C:\\Program Files\\RustYu Legacy Test App\\";
      const installRows = reviewRows.filter((r) => r.path.startsWith(installPrefix));
      assert.ok(installRows.length > 0, "Legacy fixture must expose install-directory residues");
      const appDataRows = reviewRows.filter((r) => r.path.includes("\\AppData\\"));
      assert.ok(appDataRows.length > 0, "Legacy fixture must expose LocalAppData residue");
    }

    if (fixture.id === "inno-dirty") {
      // 服务与计划任务尚不支持配置级备份恢复，不得再默认勾选。
      const serviceOrTaskRows = reviewRows.filter(
        (r) => r.path.startsWith("service://") || r.path.startsWith("task://"),
      );
      assert.ok(
        serviceOrTaskRows.every((r) => !r.selected),
        `service/task traces must not be selected by default: ${JSON.stringify(serviceOrTaskRows)}`,
      );
    }

    await screenshot(page, `single-${String(artifactIndex).padStart(2, "0")}-${slug(fixture.id)}-review.png`);
    const clean = page.getByTestId("workflow-clean");
    if (await clean.isEnabled()) {
      await clean.click();
      await page.getByTestId("workflow-confirm-clean").click();
    } else {
      await page.getByTestId("workflow-skip-cleanup").click();
    }

    // 若清理后因个别项目安全拒删仍停留在复核页，等待“清理中”消失后点跳过以完成闭环并留证。
    const skipBtn = page.getByTestId("workflow-skip-cleanup");
    await waitFor(
      async () => {
        const stage = await workflow.getAttribute("data-workflow-stage");
        if (stage === "complete") return true;
        const cleaning = (await page.getByTestId("workflow-review-cleaning").count()) > 0;
        return stage === "review" && !cleaning && (await skipBtn.isEnabled());
      },
      420_000,
      `${fixture.programName} cleanup completion or review retry`,
    );
    if ((await workflow.getAttribute("data-workflow-stage")) === "review") {
      await screenshot(page, `single-${String(artifactIndex).padStart(2, "0")}-${slug(fixture.id)}-review-after-clean.png`);
      await skipBtn.click();
    }
  }

  await page.getByTestId("workflow-complete").waitFor({ state: "visible", timeout: 420_000 });
  const summary = await page.getByTestId("workflow-complete").locator(".summary-grid").innerText();
  await screenshot(page, `single-${String(artifactIndex).padStart(2, "0")}-${slug(fixture.id)}-complete.png`);
  await page.getByTestId("workflow-done").click();
  await page.getByTestId("program-search").waitFor({ state: "visible" });
  return { id: fixture.id, programName: fixture.programName, reviewCount, reviewRows, summary };
}

async function recoverToAppsPage(page) {
  const closeBtn = page.getByTestId("workflow-close");
  if ((await closeBtn.count()) > 0 && (await closeBtn.isEnabled())) {
    await closeBtn.click().catch(() => undefined);
  }
  const doneBtn = page.getByTestId("workflow-done");
  if ((await doneBtn.count()) > 0 && (await doneBtn.isVisible())) {
    await doneBtn.click().catch(() => undefined);
  }
  await page.getByTestId("nav-apps").click().catch(() => undefined);
  await page.getByTestId("program-search").waitFor({ state: "visible", timeout: 15_000 }).catch(() => undefined);
}

async function refreshProgramList(page) {
  const refreshButton = page.locator(".apps-page .header-actions .icon-button").first();
  await refreshButton.click();
  await page.waitForFunction(
    () => {
      const button = document.querySelector(".apps-page .header-actions .icon-button");
      return button instanceof HTMLButtonElement && !button.disabled;
    },
    null,
    { timeout: 300_000 },
  );
}

async function findProgramRow(page, name) {
  const row = page.locator(".rdg-row", { hasText: name }).first();
  try {
    await row.waitFor({ state: "visible", timeout: 90_000 });
    return row;
  } catch {
    const diagnostics = await page.evaluate(() => ({
      rowCount: document.querySelectorAll(".rdg-row").length,
      firstRows: [...document.querySelectorAll(".rdg-row")]
        .slice(0, 5)
        .map((node) => node.textContent?.replace(/\s+/g, " ").trim().slice(0, 60) ?? ""),
      searchValue: document.querySelector('[data-testid="program-search"]')?.value ?? null,
    }));
    throw new Error(`未找到程序行 ${name}，页面诊断：${JSON.stringify(diagnostics)}`);
  }
}

function registryKeyExists(keyPath) {
  const res = spawnSync("reg.exe", ["query", keyPath, "/reg:64"], {
    encoding: "utf8",
    windowsHide: true,
    timeout: 15_000,
  });
  return res.status === 0;
}

function runFixturesOnlyCleanup() {
  const res = spawnSync(
    "pwsh.exe",
    ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", psDriverPath, "-FixturesOnlyCleanup", "-SkipElevation"],
    { encoding: "utf8", timeout: 180_000 },
  );
  if (res.status !== 0) {
    throw new Error(`两轮间清理 fixtures 失败（exit ${res.status}）：${res.stderr || res.stdout}`);
  }
}

async function connectToWebView(url, timeoutMs) {
  let lastError;
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      return await chromium.connectOverCDP(url);
    } catch (error) {
      lastError = error;
      await new Promise((resolve) => setTimeout(resolve, 750));
    }
  }
  throw new Error(`WebView2 CDP endpoint did not become ready within ${timeoutMs} ms: ${lastError}`);
}

async function findRustYuPage(connectedBrowser, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    for (const context of connectedBrowser.contexts()) {
      for (const page of context.pages()) {
        if (await page.getByTestId("nav-apps").count().catch(() => 0)) return page;
      }
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error("Connected to WebView2, but the Rust Yu page was not found");
}

async function waitFor(predicate, timeoutMs, description) {
  const deadline = Date.now() + timeoutMs;
  let lastError;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) return;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error(`Timed out waiting for ${description}${lastError ? `: ${lastError}` : ""}`);
}

async function screenshot(page, filename) {
  await page.screenshot({ path: path.join(options.artifacts, filename), fullPage: true });
}

async function writeEvidence() {
  await writeFile(path.join(options.artifacts, "evidence.json"), `${JSON.stringify(evidence, null, 2)}\n`, "utf8");
}

function slug(value) {
  return value.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

function parseArguments(args) {
  const parsed = {
    mode: "both",
    fixtureIds: ALL_FIXTURES.map((f) => f.id),
    port: 9223,
    artifacts: path.resolve("target/test-logs/all-fixtures-matrix"),
    startupTimeoutMs: 120_000,
  };
  for (let index = 0; index < args.length; index += 1) {
    const value = args[index];
    if (value === "--mode") parsed.mode = String(args[++index]).toLowerCase();
    else if (value === "--fixtures") parsed.fixtureIds = String(args[++index]).split(",").map((s) => s.trim()).filter(Boolean);
    else if (value === "--port") parsed.port = Number(args[++index]);
    else if (value === "--artifacts") parsed.artifacts = path.resolve(args[++index]);
    else if (value === "--startup-timeout-ms") parsed.startupTimeoutMs = Number(args[++index]);
    else throw new Error(`Unknown argument: ${value}`);
  }
  assert.ok(["single", "batch", "both"].includes(parsed.mode), "--mode must be single, batch, or both");
  assert.ok(parsed.fixtureIds.length > 0, "--fixtures must not be empty");
  assert.ok(Number.isInteger(parsed.port) && parsed.port > 0 && parsed.port < 65536, "--port must be a valid TCP port");
  assert.ok(Number.isFinite(parsed.startupTimeoutMs) && parsed.startupTimeoutMs > 0, "--startup-timeout-ms must be positive");
  return parsed;
}
