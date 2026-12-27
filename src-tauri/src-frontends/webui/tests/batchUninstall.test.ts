import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { useBatchUninstallStore } from "../src/stores/batchUninstall";
import type {
  InstalledProgram,
  Trace,
  UninstallJob,
  UninstallJobResponse,
} from "../src/types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const mockedInvoke = vi.mocked(invoke);

function program(id: string): InstalledProgram {
  return {
    id,
    name: `Demo ${id}`,
    publisher: "Rust Yu Test",
    version: "1.0.0",
    install_date: null,
    last_used: null,
    is_broken_installation: false,
    install_location: `C:\\Program Files\\Demo ${id}`,
    uninstall_string: `C:\\Program Files\\Demo ${id}\\uninstall.exe`,
    quiet_uninstall_string: null,
    uninstall_registry_key_path: `HKLM\\Software\\Demo ${id}`,
    install_source: "registry",
    uninstall_kind: "legacy",
    size: 1024,
    icon_path: null,
    icon_cache_path_32: null,
    icon_cache_path_large: null,
    size_last_updated_at: null,
    icon_data_url: null,
    icon_data_url_32: null,
    icon_data_url_48: null,
    estimated_size: 1024,
    display_version: "1.0.0",
    url_info_about: null,
    help_link: null,
    install_date_source: "test",
    install_date_confidence: "high",
    icon_source: "none",
    icon_confidence: "low",
    size_source: "test",
    size_confidence: "high",
    metadata_confidence: "high",
  };
}

function makeTrace(programName: string, id: string): Trace {
  return {
    id,
    program_name: programName,
    trace_type: "file",
    path: `C:\\Program Files\\${programName}\\leftover.log`,
    exists: true,
    size: 2048,
    confidence: "high",
    description: "测试残留",
  };
}

function makeJob(
  installed: InstalledProgram,
  jobId: string,
  phase: UninstallJob["phase"],
  traces: Trace[] = [],
): UninstallJobResponse {
  const completed = phase === "completed";
  return {
    job: {
      snapshot: {
        job_id: jobId,
        program: installed,
        fingerprint: "test-fingerprint",
        route: "legacy",
        traces,
        selected_trace_ids: [],
      },
      phase,
      next_sequence: 1,
      events: [],
      residue_review: { traces, default_selected_ids: [] },
      outcome: completed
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

describe("batch uninstall queue", () => {
  beforeEach(() => {
    mockedInvoke.mockReset();
    useBatchUninstallStore.getState().reset();
  });

  it("runs each program through an independent job in serial order and skips residues", async () => {
    const first = program("first");
    const second = program("second");
    const firstTrace = makeTrace(first.name, "trace-first");
    const jobs = new Map<string, number>();

    mockedInvoke.mockImplementation(async (command, args) => {
      const payload = args as { request?: { program_id?: string; job_id?: string } } | undefined;
      if (command === "plan_uninstall") {
        const id = payload?.request?.program_id ?? "";
        const jobId = `job-${id}`;
        jobs.set(jobId, (jobs.get(jobId) ?? 0) + 1);
        return makeJob(id === first.id ? first : second, jobId, "planned");
      }
      if (command === "execute_uninstall") {
        const jobId = payload?.request?.job_id ?? "";
        return jobId === "job-first"
          ? makeJob(first, jobId, "awaiting_cleanup_confirmation", [firstTrace])
          : makeJob(second, jobId, "completed");
      }
      if (command === "finish_uninstall") {
        return makeJob(first, payload?.request?.job_id ?? "job-first", "completed", [firstTrace]);
      }
      throw new Error(`unexpected command: ${command}`);
    });

    await useBatchUninstallStore.getState().startQueue([first, second]);

    expect(mockedInvoke.mock.calls.map(([command]) => command)).toEqual([
      "plan_uninstall",
      "execute_uninstall",
      "finish_uninstall",
      "plan_uninstall",
      "execute_uninstall",
    ]);
    expect(jobs.size).toBe(2);
    expect(useBatchUninstallStore.getState().items.map((item) => item.status)).toEqual(["completed", "completed"]);
    expect(useBatchUninstallStore.getState().items[0].traces_found).toBe(1);
    expect(useBatchUninstallStore.getState().active).toBe(false);
  });

  it("isolates a failed item and continues with the next item", async () => {
    const first = program("broken");
    const second = program("healthy");
    mockedInvoke.mockImplementation(async (command, args) => {
      const payload = args as { request?: { program_id?: string; job_id?: string } } | undefined;
      if (command === "plan_uninstall") {
        if (payload?.request?.program_id === first.id) {
          throw { code: "uninstaller_failed", message: "测试卸载器失败" };
        }
        return makeJob(second, "job-healthy", "planned");
      }
      if (command === "execute_uninstall") return makeJob(second, "job-healthy", "completed");
      throw new Error(`unexpected command: ${command}`);
    });

    await useBatchUninstallStore.getState().startQueue([first, second]);

    const items = useBatchUninstallStore.getState().items;
    expect(items[0].status).toBe("failed");
    expect(items[0].error).toBe("测试卸载器失败");
    expect(items[1].status).toBe("completed");
  });

  it("pauses on a coordinator conflict and can resume the queued item", async () => {
    const target = program("conflict");
    let conflicted = true;
    mockedInvoke.mockImplementation(async (command, args) => {
      const payload = args as { request?: { job_id?: string } } | undefined;
      if (command === "plan_uninstall" && conflicted) {
        conflicted = false;
        throw { code: "job_conflict", message: "已有卸载任务正在执行" };
      }
      if (command === "plan_uninstall") return makeJob(target, "job-conflict", "planned");
      if (command === "execute_uninstall") return makeJob(target, payload?.request?.job_id ?? "job-conflict", "completed");
      throw new Error(`unexpected command: ${command}`);
    });

    await useBatchUninstallStore.getState().startQueue([target]);
    expect(useBatchUninstallStore.getState().paused).toBe(true);
    expect(useBatchUninstallStore.getState().items[0].status).toBe("queued");

    useBatchUninstallStore.getState().resumeQueue();
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(useBatchUninstallStore.getState().items[0].status).toBe("completed");
    expect(useBatchUninstallStore.getState().active).toBe(false);
  });

  it("dismisses planned job and skips execute_uninstall when cancelled during planning", async () => {
    const first = program("first");
    const second = program("second");
    let resolvePlan!: (value: UninstallJobResponse) => void;
    const calls: string[] = [];

    mockedInvoke.mockImplementation((command) => {
      calls.push(command);
      if (command === "plan_uninstall") {
        return new Promise<UninstallJobResponse>((resolve) => {
          resolvePlan = resolve;
        });
      }
      return Promise.resolve(null);
    });

    const running = useBatchUninstallStore.getState().startQueue([first, second]);
    await new Promise((resolve) => setTimeout(resolve, 10));
    useBatchUninstallStore.getState().cancelQueue();
    resolvePlan(makeJob(first, "job-first", "planned"));
    await running;

    expect(calls).toEqual(["plan_uninstall", "dismiss_uninstall"]);
    expect(useBatchUninstallStore.getState().items.map((item) => item.status)).toEqual([
      "cancelled",
      "cancelled",
    ]);
    expect(useBatchUninstallStore.getState().currentJobId).toBeNull();
  });

  it("dismisses coordinator job after execute_uninstall throws so next item does not deadlock", async () => {
    const first = program("first");
    const second = program("second");
    let activeJobId: string | null = null;
    const calls: string[] = [];

    mockedInvoke.mockImplementation(async (command, args) => {
      const payload = args as { request?: { program_id?: string; job_id?: string } } | undefined;
      calls.push(command);
      if (command === "plan_uninstall") {
        if (activeJobId) throw { code: "job_conflict", message: "已有未完成的卸载任务" };
        const id = payload?.request?.program_id ?? "";
        activeJobId = `job-${id}`;
        return makeJob(id === first.id ? first : second, activeJobId, "planned");
      }
      if (command === "execute_uninstall") {
        if (payload?.request?.job_id === "job-first") {
          throw { code: "job_not_found", message: "未找到指定程序" };
        }
        activeJobId = null;
        return makeJob(second, payload?.request?.job_id ?? "", "completed");
      }
      if (command === "dismiss_uninstall") {
        if (payload?.request?.job_id === activeJobId) activeJobId = null;
        return null;
      }
      throw new Error(`unexpected command: ${command}`);
    });

    await useBatchUninstallStore.getState().startQueue([first, second]);

    expect(calls).toEqual([
      "plan_uninstall",
      "execute_uninstall",
      "dismiss_uninstall",
      "plan_uninstall",
      "execute_uninstall",
    ]);
    const items = useBatchUninstallStore.getState().items;
    expect(items[0].status).toBe("failed");
    expect(items[0].error).toBe("未找到指定程序");
    expect(items[0].message).toBeNull();
    expect(items[1].status).toBe("completed");
  });

  it("requests backend cancellation when cancelled during execute_uninstall", async () => {
    const first = program("first");
    let resolveExecute!: (value: UninstallJobResponse) => void;
    const calls: string[] = [];

    mockedInvoke.mockImplementation((command) => {
      calls.push(command);
      if (command === "plan_uninstall") return Promise.resolve(makeJob(first, "job-first", "planned"));
      if (command === "execute_uninstall") {
        return new Promise<UninstallJobResponse>((resolve) => {
          resolveExecute = resolve;
        });
      }
      return Promise.resolve(null);
    });

    const running = useBatchUninstallStore.getState().startQueue([first]);
    await new Promise((resolve) => setTimeout(resolve, 10));
    useBatchUninstallStore.getState().cancelQueue();
    resolveExecute(makeJob(first, "job-first", "cancelled"));
    await running;

    expect(calls).toContain("cancel_uninstall");
    expect(useBatchUninstallStore.getState().currentJobId).toBeNull();
  });

  it("updates remaining traces and freed bytes after manual residue review cleanup", () => {
    const first = program("first");
    const traceA = makeTrace(first.name, "trace-a");
    const traceB = makeTrace(first.name, "trace-b");
    useBatchUninstallStore.setState({
      items: [
        {
          program: first,
          status: "completed",
          job_id: "job-first",
          job: null,
          message: "已完成主体卸载，保留 2 项残留待审核",
          error: null,
          traces_found: 2,
          traces: [traceA, traceB],
          bytes_freed: 0,
        },
      ],
    });

    useBatchUninstallStore.getState().applyResidueCleanup(first.id, new Set(["trace-a"]), 2048);
    const updated = useBatchUninstallStore.getState().items[0];
    expect(updated.traces_found).toBe(1);
    expect(updated.traces.map((trace) => trace.id)).toEqual(["trace-b"]);
    expect(updated.bytes_freed).toBe(2048);
  });
});
