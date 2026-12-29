// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { InstalledProgram, Trace, UninstallJob, UninstallJobResponse } from "../src/types";

const tauriMocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  return {
    invoke: vi.fn(),
    listen: vi.fn(async (eventName: string, handler: (event: { payload: unknown }) => void) => {
      if (!listeners.has(eventName)) listeners.set(eventName, new Set());
      listeners.get(eventName)!.add(handler);
      return () => {
        listeners.get(eventName)?.delete(handler);
      };
    }),
    emit(eventName: string, payload: unknown) {
      for (const handler of listeners.get(eventName) ?? []) {
        handler({ payload });
      }
    },
    clearListeners() {
      listeners.clear();
    },
  };
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: tauriMocks.invoke,
  isTauri: () => "__TAURI_INTERNALS__" in window,
  convertFileSrc: (path: string) => `asset://${path}`,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: tauriMocks.listen,
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    minimize: vi.fn(),
    toggleMaximize: vi.fn(),
    close: vi.fn(),
    startDragging: vi.fn(),
    onDragDropEvent: vi.fn(async () => () => {}),
  }),
}));

import App from "../src/App";
import { t } from "../src/i18n";
import { useProgramsStore } from "../src/stores/programs";
import { useBatchUninstallStore } from "../src/stores/batchUninstall";

function makeProgram(id: string, name: string, overrides: Partial<InstalledProgram> = {}): InstalledProgram {
  return {
    id,
    name,
    publisher: "Rust Yu Test",
    version: "1.0.0",
    install_date: "20260810",
    last_used: null,
    is_broken_installation: false,
    install_location: `C:\\Program Files\\${name}`,
    uninstall_string: `"C:\\Program Files\\${name}\\unins000.exe" /VERYSILENT`,
    quiet_uninstall_string: `"C:\\Program Files\\${name}\\unins000.exe" /VERYSILENT`,
    uninstall_registry_key_path: `HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${id}`,
    install_source: "registry",
    uninstall_kind: "legacy",
    size: 4096,
    icon_path: null,
    icon_cache_path_32: null,
    icon_cache_path_large: null,
    size_last_updated_at: null,
    icon_data_url: null,
    icon_data_url_32: null,
    icon_data_url_48: null,
    estimated_size: 4096,
    display_version: "1.0.0",
    url_info_about: null,
    help_link: null,
    install_date_source: "registry",
    install_date_confidence: "high",
    icon_source: "none",
    icon_confidence: "low",
    size_source: "registry",
    size_confidence: "high",
    metadata_confidence: "high",
    ...overrides,
  };
}

function makeJob(program: InstalledProgram, jobId: string, phase: UninstallJob["phase"], traces: Trace[] = []): UninstallJobResponse {
  return {
    job: {
      snapshot: {
        job_id: jobId,
        program,
        fingerprint: `fp-${jobId}`,
        route: "legacy",
        traces,
        selected_trace_ids: [],
      },
      phase,
      next_sequence: 1,
      events: [],
      residue_review: { traces, default_selected_ids: [] },
      cleanup_results: [],
      outcome: phase === "completed"
        ? {
            success: true,
            message: "卸载完成",
            exit_code: 0,
            reboot_required: false,
            traces_found: traces.length,
            traces_cleaned: 0,
            bytes_freed: 0,
          }
        : null,
    },
  };
}

class FakeResizeObserver {
  private callback: ResizeObserverCallback;
  constructor(callback: ResizeObserverCallback) {
    this.callback = callback;
  }
  observe(target: Element) {
    this.callback(
      [
        {
          target,
          contentRect: { width: 800, height: 500, top: 0, left: 0, bottom: 500, right: 800, x: 0, y: 0, toJSON: () => ({}) },
          borderBoxSize: [{ blockSize: 500, inlineSize: 800 }],
          contentBoxSize: [{ blockSize: 500, inlineSize: 800 }],
          devicePixelContentBoxSize: [{ blockSize: 500, inlineSize: 800 }],
        } as ResizeObserverEntry,
      ],
      this as unknown as ResizeObserver,
    );
  }
  unobserve() {}
  disconnect() {}
}

describe("batch uninstall UI regressions", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => { store.set(key, String(value)); },
      removeItem: (key: string) => { store.delete(key); },
      clear: () => { store.clear(); },
    });
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 800 });
    Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, value: 500 });
    Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 800 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, value: 500 });
    tauriMocks.invoke.mockReset();
    tauriMocks.clearListeners();
    useBatchUninstallStore.setState({
      items: [],
      active: false,
      paused: false,
      cancelRequested: false,
      currentJobId: null,
      error: null,
    });
    useProgramsStore.setState({
      programs: [],
      loading: false,
      error: null,
      searchQuery: "",
      sourceFilter: "all",
      selectedProgram: null,
      viewMode: "list",
      traces: [],
      scanCoverage: [],
      tracesLoading: false,
      metadataLoading: false,
      selectedTraces: new Set(),
      cleanResults: [],
      uninstallResult: null,
      uninstalling: false,
      uninstallCancelling: false,
      uninstallJob: null,
    });
  });

  afterEach(() => {
    cleanup();
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  });

  it("does not hijack single uninstall wizard when batch queue emits progress events or fails", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const appA = makeProgram("reg-a", "Alpha App");
    const appB = makeProgram("reg-b", "Beta App");
    const traceA: Trace = {
      id: "trace-a1",
      program_name: appA.name,
      trace_type: "file",
      path: "C:\\Program Files\\Alpha App\\leftover.log",
      exists: true,
      size: 1024,
      confidence: "high",
      description: "日志残留",
    };

    tauriMocks.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === "list_programs") return { programs: [appA, appB], cache: { hit: true, stale: false, cached_at: null } };
      if (command === "warmup_program_metadata") return {};
      if (command === "get_force_uninstall_context_menu") return false;
      if (command === "get_force_uninstall_startup_target") return null;
      if (command === "log_frontend_event") return null;
      if (command === "plan_uninstall") {
        const req = (args as { request: { program_id: string } }).request;
        const p = req.program_id === "reg-a" ? appA : appB;
        tauriMocks.emit("uninstall-job-progress", { job_id: `job-${p.id}`, sequence: 1, phase: "planned", payload: { type: "planned" } });
        return makeJob(p, `job-${p.id}`, "planned");
      }
      if (command === "execute_uninstall") {
        const req = (args as { request: { job_id: string } }).request;
        tauriMocks.emit("uninstall-job-progress", { job_id: req.job_id, sequence: 2, phase: "running_uninstaller", payload: { type: "uninstaller_started", command_summary: "run" } });
        if (req.job_id === "job-reg-b") {
          tauriMocks.emit("uninstall-job-progress", { job_id: req.job_id, sequence: 3, phase: "failed", payload: { type: "finished", success: false, message: "卸载器失败" } });
          throw { code: "uninstaller_failed", message: "卸载器失败" };
        }
        return makeJob(appA, req.job_id, "awaiting_cleanup_confirmation", [traceA]);
      }
      if (command === "finish_uninstall") {
        const req = (args as { request: { job_id: string } }).request;
        return makeJob(appA, req.job_id, "completed", [traceA]);
      }
      return null;
    });

    const view = render(<App />);
    await waitFor(() => expect(view.getAllByRole("checkbox").length).toBe(3));

    // 表头第 0 个 checkbox 是全选当前列表
    fireEvent.click(view.getAllByRole("checkbox")[0]);
    fireEvent.click(view.container.querySelector(".apps-batch-bar .batch-run")!);
    await act(async () => {
      fireEvent.click(view.container.querySelector(".batch-uninstall-modal footer .primary-button")!);
    });
    await waitFor(() => expect(useBatchUninstallStore.getState().active).toBe(false));

    expect(view.container.querySelector('[data-testid="uninstall-workflow"]')).toBeNull();
    expect(view.container.querySelector("aside.sidebar")?.getAttribute("aria-hidden")).toBe("false");

    // 失败项不再重复显示两遍相同错误
    const brokenRow = view.container.querySelectorAll(".batch-row")[1];
    expect(brokenRow.querySelector("em")?.textContent).toBe("卸载器失败");
    expect(brokenRow.querySelector("small")).toBeNull();

    // 5 列统计严格相加等于总数
    const counts = [...view.container.querySelectorAll(".batch-summary strong")].map((el) => Number(el.textContent));
    expect(counts).toEqual([2, 0, 1, 1, 0]);
  }, 20000);

  it("keeps queue entry visible when paused on conflict and refreshes list after resume", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const appA = makeProgram("reg-a", "Alpha App");
    let refreshCount = 0;
    let firstPlan = true;

    tauriMocks.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === "list_programs") {
        const opts = (args as { options?: { refresh?: boolean } })?.options;
        if (opts?.refresh) refreshCount += 1;
        return { programs: [appA], cache: { hit: true, stale: false, cached_at: null } };
      }
      if (command === "warmup_program_metadata") return {};
      if (command === "get_force_uninstall_context_menu") return false;
      if (command === "get_force_uninstall_startup_target") return null;
      if (command === "plan_uninstall") {
        if (firstPlan) {
          firstPlan = false;
          throw { code: "job_conflict", message: "已有未完成的卸载任务" };
        }
        return makeJob(appA, "job-reg-a", "planned");
      }
      if (command === "execute_uninstall") return makeJob(appA, "job-reg-a", "completed");
      return null;
    });

    const view = render(<App />);
    await waitFor(() => expect(view.getAllByRole("checkbox").length).toBe(2));
    const initialRefresh = refreshCount;

    fireEvent.click(view.getAllByRole("checkbox")[1]);
    fireEvent.click(view.container.querySelector(".apps-batch-bar .batch-run")!);
    await act(async () => {
      fireEvent.click(view.container.querySelector(".batch-uninstall-modal footer .primary-button")!);
    });
    await waitFor(() => expect(useBatchUninstallStore.getState().paused).toBe(true));

    // 隐藏弹窗后顶部“查看队列”仍可见
    fireEvent.click(view.container.querySelector(".batch-uninstall-modal > header button")!);
    const viewQueueLabel = t("apps.batch.view_queue");
    const headerQueueBtn = [...view.container.querySelectorAll(".header-actions button")].find((btn) =>
      btn.textContent?.includes(viewQueueLabel),
    );
    expect(headerQueueBtn).toBeTruthy();

    fireEvent.click(headerQueueBtn!);
    await act(async () => {
      fireEvent.click(view.container.querySelector(".batch-uninstall-modal footer .primary-button")!);
    });
    await waitFor(() => expect(useBatchUninstallStore.getState().items[0]?.status).toBe("completed"));
    await waitFor(() => expect(refreshCount).toBeGreaterThan(initialRefresh));
  }, 20000);

  it("shows selected mock apps in preview mode and marks broken apps as skipped in Tauri mode", async () => {
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
    const preview = render(<App />);
    await waitFor(() => expect(preview.getAllByRole("checkbox").length).toBeGreaterThanOrEqual(3));
    fireEvent.click(preview.getAllByRole("checkbox")[1]);
    fireEvent.click(preview.getAllByRole("checkbox")[2]);
    fireEvent.click(preview.container.querySelector(".apps-batch-bar .batch-run")!);
    expect(preview.container.querySelectorAll(".batch-preview-list > div").length).toBe(2);
    cleanup();

    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const brokenApp = makeProgram("reg-broken", "Broken App", { is_broken_installation: true });
    const goodApp = makeProgram("reg-good", "Good App");
    tauriMocks.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === "list_programs") return { programs: [brokenApp, goodApp], cache: { hit: true, stale: false, cached_at: null } };
      if (command === "warmup_program_metadata") return {};
      if (command === "get_force_uninstall_context_menu") return false;
      if (command === "get_force_uninstall_startup_target") return null;
      if (command === "plan_uninstall") {
        const req = (args as { request: { program_id: string } }).request;
        return makeJob(goodApp, `job-${req.program_id}`, "planned");
      }
      if (command === "execute_uninstall") return makeJob(goodApp, "job-reg-good", "completed");
      return null;
    });

    const view = render(<App />);
    await waitFor(() => expect(view.getAllByRole("checkbox").length).toBe(3));
    fireEvent.click(view.getAllByRole("checkbox")[0]);
    fireEvent.click(view.container.querySelector(".apps-batch-bar .batch-run")!);
    expect(view.container.querySelectorAll(".batch-broken-badge").length).toBe(1);
    await act(async () => {
      fireEvent.click(view.container.querySelector(".batch-uninstall-modal footer .primary-button")!);
    });
    await waitFor(() => expect(useBatchUninstallStore.getState().active).toBe(false));
    expect(useBatchUninstallStore.getState().items.map((item) => item.program.id)).toEqual(["reg-good"]);
  }, 20000);

  it("shows uninstalled size, freed space, backup notice, and returns to batch modal after manual residue review", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const appA = makeProgram("reg-a", "Alpha App", { size: 5 * 1024 * 1024 });
    const highTrace: Trace = {
      id: "trace-high",
      program_name: appA.name,
      trace_type: "file",
      path: "C:\\Program Files\\Alpha App\\leftover.log",
      exists: true,
      size: 2048,
      confidence: "high",
      description: "日志残留",
    };
    const medTrace: Trace = {
      id: "trace-med",
      program_name: appA.name,
      trace_type: "appdata",
      path: "C:\\Users\\Demo\\AppData\\Local\\Alpha App\\config.json",
      exists: true,
      size: 1024,
      confidence: "medium",
      description: "配置残留",
    };

    tauriMocks.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === "list_programs") return { programs: [appA], cache: { hit: true, stale: false, cached_at: null } };
      if (command === "warmup_program_metadata") return {};
      if (command === "get_force_uninstall_context_menu") return false;
      if (command === "get_force_uninstall_startup_target") return null;
      if (command === "log_frontend_event") return null;
      if (command === "list_backup_sessions") return [];
      if (command === "plan_uninstall") return makeJob(appA, "job-reg-a", "planned");
      if (command === "execute_uninstall") {
        const res = makeJob(appA, "job-reg-a", "awaiting_cleanup_confirmation", [highTrace, medTrace]);
        res.job.residue_review.default_selected_ids = ["trace-high"];
        return res;
      }
      if (command === "clean_uninstall_residues") {
        const res = makeJob(appA, "job-reg-a", "completed", [highTrace, medTrace]);
        res.job.cleanup_results = [{
          trace_id: "trace-high",
          path: highTrace.path,
          success: true,
          error: null,
          bytes_freed: 2048,
          backup_id: "backup-1",
        }];
        res.job.outcome = {
          success: true,
          message: "卸载完成，已清理 1 项残留",
          exit_code: 0,
          reboot_required: false,
          traces_found: 2,
          traces_cleaned: 1,
          bytes_freed: 2048,
        };
        return res;
      }
      if (command === "clean_traces") {
        const req = (args as { options: { traces: Trace[] } }).options;
        return req.traces.map((trace) => ({
          trace_id: trace.id,
          path: trace.path,
          success: true,
          error: null,
          bytes_freed: trace.size ?? 0,
          backup_id: "backup-2",
        }));
      }
      return null;
    });

    const view = render(<App />);
    await waitFor(() => expect(view.getAllByRole("checkbox").length).toBe(2));
    fireEvent.click(view.getAllByRole("checkbox")[1]);
    fireEvent.click(view.container.querySelector(".apps-batch-bar .batch-run")!);
    await act(async () => {
      fireEvent.click(view.container.querySelector(".batch-uninstall-modal footer .primary-button")!);
    });
    await waitFor(() => expect(view.container.querySelector('[data-testid="batch-outcome-summary"]')).toBeTruthy());

    const summaryText = view.container.querySelector('[data-testid="batch-outcome-summary"]')?.textContent ?? "";
    expect(summaryText).toContain("5.00 MB");
    expect(summaryText).toContain("2.00 KB");
    expect(summaryText).toContain(t("apps.batch.summary_residues_value", { value0: 2, value1: 1 }));
    expect(view.container.querySelector('[data-testid="batch-backup-notice"]')?.textContent).toContain(
      t("apps.batch.backup_notice_with_count", { value0: 1 }),
    );

    // 点击审核残留，删完后点“返回批量结果”，不得跳出批量卸载弹窗
    fireEvent.click(view.container.querySelector(".batch-residue-link.primary")!);
    await waitFor(() => expect(view.container.querySelector('[data-testid="analysis-review"]')).toBeTruthy());
    fireEvent.click(view.container.querySelector('[data-testid="analysis-review"] .trace-row input[type="checkbox"]')!);
    fireEvent.click(view.container.querySelector('[data-testid="analysis-clean"]')!);
    await waitFor(() => expect(view.container.querySelector('[data-testid="analysis-confirm-clean"]')).toBeTruthy());
    await act(async () => {
      fireEvent.click(view.container.querySelector('[data-testid="analysis-confirm-clean"]')!);
    });
    await waitFor(() => expect(view.container.querySelector('[data-testid="analysis-done"]')).toBeTruthy());
    expect(view.container.querySelector('[data-testid="analysis-done"]')?.textContent).toContain(
      t("apps.batch.back_to_batch"),
    );

    fireEvent.click(view.container.querySelector('[data-testid="analysis-done"]')!);
    await waitFor(() => expect(view.container.querySelector(".batch-uninstall-modal")).toBeTruthy());
    expect(view.container.querySelector('[data-testid="batch-backup-notice"]')?.textContent).toContain(
      t("apps.batch.backup_notice_with_count", { value0: 2 }),
    );

    // 点击“前往备份与恢复”直达备份中心
    fireEvent.click(view.container.querySelector('[data-testid="batch-open-backups"]')!);
    await waitFor(() => expect(view.container.querySelector(".backup-center")).toBeTruthy());
  }, 20000);
});
