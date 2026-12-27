import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { useProgramsStore } from "../src/stores/programs";
import type { CleanResult, Trace } from "../src/types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const mockedInvoke = vi.mocked(invoke);

const trace: Trace = {
  id: "trace-1",
  program_name: "Demo App",
  trace_type: "file",
  path: "C:\\Program Files\\Demo App\\leftover.log",
  exists: true,
  size: 128,
  confidence: "medium",
  confidence_score: 60,
  confidence_reason: "exact_name_standard_location",
  description: "用户已复核的残留",
};

const result: CleanResult = {
  trace_id: trace.id,
  path: trace.path,
  success: true,
  error: null,
  bytes_freed: trace.size,
};

const protectedTrace: Trace = {
  ...trace,
  id: "trace-protected",
  path: "SYSTEM\\Protected",
};

describe("programs store reviewed cleanup", () => {
  beforeEach(() => {
    mockedInvoke.mockReset();
    useProgramsStore.setState({
      traces: [trace],
      selectedTraces: new Set([trace.id]),
      cleanResults: [],
      error: null,
    });
  });

  it("explicitly requests user-reviewed authorization for analysis cleanup", async () => {
    mockedInvoke.mockImplementation((command: string) => {
      if (command === "clean_traces") return Promise.resolve([result]);
      if (command === "list_programs") return Promise.resolve({ programs: [], total: 0 });
      return Promise.resolve(null);
    });

    const results = await useProgramsStore.getState().cleanTraces(true);

    expect(mockedInvoke).toHaveBeenCalledWith("clean_traces", {
      options: {
        traces: [trace],
        confirm: true,
        preview: false,
        reviewed: true,
      },
    });
    expect(results).toEqual([result]);
    expect(useProgramsStore.getState().cleanResults).toEqual([result]);
    expect(useProgramsStore.getState().error).toBeNull();
  });

  it("returns an empty result and keeps the backend error visible", async () => {
    mockedInvoke.mockRejectedValue({ message: "admin required" });

    const results = await useProgramsStore.getState().cleanTraces(true);

    expect(results).toEqual([]);
    expect(useProgramsStore.getState().error).toBe("admin required");
  });

  it("lets deep analysis submit its local review selection", async () => {
    useProgramsStore.setState({
      traces: [trace, protectedTrace],
      selectedTraces: new Set(),
    });
    mockedInvoke.mockImplementation((command: string) => {
      if (command === "clean_traces") return Promise.resolve([result]);
      if (command === "list_programs") return Promise.resolve({ programs: [], total: 0 });
      return Promise.resolve(null);
    });

    await useProgramsStore.getState().cleanTraces(true, new Set([trace.id]));

    expect(mockedInvoke).toHaveBeenCalledWith("clean_traces", {
      options: {
        traces: [trace],
        confirm: true,
        preview: false,
        reviewed: true,
      },
    });
    expect(mockedInvoke).toHaveBeenCalledWith("list_programs", {
      options: {
        source: "all",
        search: undefined,
        refresh: true,
      },
    });
  });

  it("keeps failure results without refreshing programs when nothing is removed", async () => {
    const failedResult: CleanResult = {
      trace_id: trace.id,
      path: trace.path,
      success: false,
      error: "backup failed",
      bytes_freed: 0,
    };
    mockedInvoke.mockResolvedValue([failedResult]);

    const results = await useProgramsStore.getState().cleanTraces(true, new Set([trace.id]));

    expect(results).toEqual([failedResult]);
    expect(useProgramsStore.getState().cleanResults).toEqual([failedResult]);
    expect(mockedInvoke).not.toHaveBeenCalledWith("list_programs", expect.anything());
  });

  it("removes a deleted uninstall registry root immediately and blocks stale list overwrites", async () => {
    const keyPath = "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\ChoicePro";
    const choiceProgram = {
      id: `registry:${keyPath}`,
      name: "Choice",
      publisher: "Eastmoney",
      version: "8.6",
      install_date: null,
      last_used: null,
      is_broken_installation: true,
      install_location: null,
      uninstall_string: null,
      quiet_uninstall_string: null,
      uninstall_registry_key_path: keyPath,
      install_source: "registry" as const,
      uninstall_kind: "legacy" as const,
      size: null,
      icon_path: null,
      icon_cache_path_32: null,
      icon_cache_path_large: null,
      size_last_updated_at: null,
      icon_data_url: null,
      icon_data_url_32: null,
      icon_data_url_48: null,
      estimated_size: null,
      display_version: null,
      url_info_about: null,
      help_link: null,
      install_date_source: "unknown",
      install_date_confidence: "unknown",
      icon_source: "unknown",
      icon_confidence: "unknown",
      size_source: "unknown",
      size_confidence: "unknown",
      metadata_confidence: "unknown",
    };
    const rootTrace: Trace = {
      ...trace,
      id: "trace-root",
      trace_type: "registry_key",
      path: keyPath,
    };

    let resolveStaleList!: (value: unknown) => void;
    const staleListPromise = new Promise((resolve) => {
      resolveStaleList = resolve;
    });

    useProgramsStore.setState({
      programs: [choiceProgram],
      selectedProgram: choiceProgram,
      traces: [rootTrace],
      selectedTraces: new Set([rootTrace.id]),
    });

    let listCalls = 0;
    mockedInvoke.mockImplementation((command: string) => {
      if (command === "list_programs") {
        listCalls += 1;
        // 第 1 次是删除前发起的慢查询；第 2 次是删除后触发的刷新，真实系统里已不含 Choice。
        if (listCalls === 1) return staleListPromise;
        return Promise.resolve({
          programs: [],
          cache: { cache_hit: false, cache_valid: true, refreshed: true, schema_version: 10, generated_at: null, reason: null },
        });
      }
      if (command === "clean_traces") {
        return Promise.resolve([{ trace_id: rootTrace.id, path: keyPath, success: true, error: null, bytes_freed: 0 }]);
      }
      return Promise.resolve(null);
    });

    const staleLoad = useProgramsStore.getState().loadPrograms({ refresh: false });
    await useProgramsStore.getState().cleanTraces(true, new Set([rootTrace.id]));

    // 删除完成后无需等待慢速全量刷新，内存列表和选中项应立刻移除。
    expect(useProgramsStore.getState().programs).toEqual([]);
    expect(useProgramsStore.getState().selectedProgram).toBeNull();

    // 此前发起的旧列表查询即使稍后返回，也不能把已删除的程序写回。
    resolveStaleList({ programs: [choiceProgram], cache: { cache_hit: true, cache_valid: true, refreshed: false, schema_version: 10, generated_at: null, reason: null } });
    await staleLoad;

    expect(useProgramsStore.getState().programs).toEqual([]);
  });
});
