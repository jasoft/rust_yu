import { t } from "../i18n/index.ts";
import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import type {
  BatchUninstallItem,
  CommandError,
  InstalledProgram,
  UninstallJob,
  UninstallJobResponse,
} from "../types";

interface BatchUninstallState {
  items: BatchUninstallItem[];
  active: boolean;
  paused: boolean;
  cancelRequested: boolean;
  currentJobId: string | null;
  error: string | null;
  startQueue: (programs: InstalledProgram[]) => Promise<void>;
  pauseQueue: () => void;
  resumeQueue: () => Promise<void>;
  cancelQueue: () => void;
  applyResidueCleanup: (
    programId: string,
    cleanedIds: ReadonlySet<string>,
    bytesFreed: number,
    backupIds?: string[],
  ) => void;
  reset: () => void;
}

interface QueueError {
  code: string | null;
  message: string;
}

const wait = (milliseconds: number) => new Promise<void>((resolve) => setTimeout(resolve, milliseconds));

function describeError(error: unknown): QueueError {
  if (typeof error === "string") return { code: null, message: error };
  if (error && typeof error === "object") {
    const candidate = error as Partial<CommandError>;
    return {
      code: candidate.code ? String(candidate.code) : null,
      message: candidate.message ? String(candidate.message) : String(error),
    };
  }
  return { code: null, message: String(error) };
}

function createItem(program: InstalledProgram): BatchUninstallItem {
  return {
    program,
    status: "queued",
    job_id: null,
    job: null,
    message: null,
    error: null,
    program_bytes: program.size ?? program.estimated_size ?? 0,
    traces_found: 0,
    traces_cleaned: 0,
    traces: [],
    bytes_freed: 0,
    backup_session_ids: [],
  };
}

function extractBackupIds(job: UninstallJob): string[] {
  const ids = new Set<string>();
  for (const result of job.cleanup_results) {
    if (result.backup_id) ids.add(result.backup_id);
  }
  return [...ids];
}

function computeRemainingTraces(job: UninstallJob) {
  const cleanedIds = new Set(
    job.cleanup_results.filter((result) => result.success).map((result) => result.trace_id),
  );
  // 后端在全部成功清理所选高置信度项后会直接进入 completed，
  // snapshot.traces 中仍包含原候选列表，必须剔除已成功清理的项。
  const source = job.residue_review.traces.length > 0
    ? job.residue_review.traces
    : job.snapshot.traces;
  return source.filter((trace) => !cleanedIds.has(trace.id));
}

function jobMessage(job: UninstallJob): string {
  return job.outcome?.message ?? (job.phase === "failed" ? t("stores.batchuninstall.message_001") : t("stores.batchuninstall.message_002"));
}

export const useBatchUninstallStore = create<BatchUninstallState>((set, get) => {
  const patchItem = (programId: string, patch: Partial<BatchUninstallItem>) => {
    set((state) => ({
      items: state.items.map((item) =>
        item.program.id === programId ? { ...item, ...patch } : item,
      ),
    }));
  };

  const cancelQueuedItems = (message: string) => {
    set((state) => ({
      items: state.items.map((item) =>
        item.status === "queued"
          ? { ...item, status: "cancelled", message, error: null }
          : item,
      ),
    }));
  };

  const dismissJobQuietly = async (jobId: string | null) => {
    if (!jobId) return;
    try {
      await invoke("dismiss_uninstall", { request: { job_id: jobId } });
    } catch {
      // 任务可能已进入终态或已被协调器释放；尽力清理只为避免非终态残留阻塞后续项。
    }
  };

  const pauseForConflict = (programId: string, error: QueueError) => {
    patchItem(programId, { status: "queued", message: null, error: null });
    set({
      active: false,
      paused: true,
      currentJobId: null,
      error: t("stores.batchuninstall.message_003", { value0: error.message }),
    });
  };

  const stopForAdministratorError = (programId: string, error: QueueError) => {
    patchItem(programId, { status: "failed", message: null, error: error.message });
    cancelQueuedItems(t("stores.batchuninstall.message_004"));
    set({ active: false, paused: false, currentJobId: null, error: error.message });
  };

  const finishItemFromJob = (programId: string, job: UninstallJob, message?: string) => {
    const remaining = computeRemainingTraces(job);
    const outcome = job.outcome;
    const completed = job.phase === "completed";
    const tracesCleaned = outcome?.traces_cleaned ?? job.cleanup_results.filter((r) => r.success).length;
    const tracesFound = Math.max(
      outcome?.traces_found ?? 0,
      tracesCleaned + remaining.length,
    );
    const bytesFreed = outcome?.bytes_freed ?? job.cleanup_results
      .filter((r) => r.success)
      .reduce((sum, r) => sum + r.bytes_freed, 0);
    const backupSessionIds = extractBackupIds(job);

    let resolvedMessage = message ?? jobMessage(job);
    if (completed && !message) {
      if (tracesFound === 0) {
        resolvedMessage = t("apps.batch.item_clean_zero");
      } else if (tracesCleaned > 0 && remaining.length === 0) {
        resolvedMessage = t("apps.batch.item_auto_cleaned_all", { value0: tracesCleaned });
      } else if (tracesCleaned > 0 && remaining.length > 0) {
        resolvedMessage = t("apps.batch.item_auto_cleaned_partial", {
          value0: tracesFound,
          value1: tracesCleaned,
          value2: remaining.length,
        });
      } else {
        resolvedMessage = t("stores.batchuninstall.message_008", { value0: remaining.length });
      }
    }

    patchItem(programId, {
      status: completed ? "completed" : "failed",
      job_id: job.snapshot.job_id,
      job,
      // 失败项仅将具体原因放在 error 字段，避免UI在同一行重复渲染两遍相同文本。
      message: completed ? resolvedMessage : null,
      error: completed ? null : resolvedMessage,
      traces_found: tracesFound,
      traces_cleaned: tracesCleaned,
      traces: remaining,
      bytes_freed: bytesFreed,
      backup_session_ids: backupSessionIds,
    });
  };

  const runQueue = async () => {
    // 每个程序重新走现有的 plan -> execute -> finish 命令，因此每项拥有独立
    // job_id、指纹核验和报告；队列本身只负责串行调度，不把多个删除操作并发化。
    for (const queuedItem of get().items) {
      if (get().cancelRequested) {
        cancelQueuedItems(t("stores.batchuninstall.message_005"));
        break;
      }

      while (get().paused && !get().cancelRequested) await wait(120);
      if (get().cancelRequested) {
        cancelQueuedItems(t("stores.batchuninstall.message_005"));
        break;
      }

      const current = get().items.find((item) => item.program.id === queuedItem.program.id);
      if (!current || current.status !== "queued") continue;

      patchItem(current.program.id, { status: "planning", error: null, message: null });
      let planned: UninstallJobResponse;
      try {
        planned = await invoke<UninstallJobResponse>("plan_uninstall", {
          request: { program_id: current.program.id },
        });
      } catch (error) {
        const details = describeError(error);
        if (details.code === "job_conflict") {
          pauseForConflict(current.program.id, details);
          return;
        }
        if (details.code === "admin_required") {
          stopForAdministratorError(current.program.id, details);
          return;
        }
        patchItem(current.program.id, { status: "failed", message: null, error: details.message });
        continue;
      }

      const jobId = planned.job.snapshot.job_id;
      // plan_uninstall 等待期间若用户已点击取消，必须立即释放刚创建的计划，
      // 严禁继续调用 execute_uninstall 卸载程序。
      if (get().cancelRequested) {
        await dismissJobQuietly(jobId);
        patchItem(current.program.id, {
          status: "cancelled",
          job_id: jobId,
          job: planned.job,
          message: t("stores.batchuninstall.message_005"),
          error: null,
        });
        cancelQueuedItems(t("stores.batchuninstall.message_005"));
        break;
      }

      set({ currentJobId: jobId });
      patchItem(current.program.id, {
        status: "running",
        job_id: jobId,
        job: planned.job,
        message: t("stores.batchuninstall.message_007"),
      });

      let executed: UninstallJobResponse;
      try {
        executed = await invoke<UninstallJobResponse>("execute_uninstall", {
          request: { job_id: jobId, timeout_secs: 120 },
        });
      } catch (error) {
        set({ currentJobId: null });
        const details = describeError(error);
        if (details.code === "job_conflict") {
          pauseForConflict(current.program.id, details);
          return;
        }
        // execute_uninstall 若在进入终态前抛错，需主动释放协调器槽位，
        // 避免后续所有队列项永久陷入 job_conflict 死锁。
        await dismissJobQuietly(jobId);
        patchItem(current.program.id, { status: "failed", message: null, error: details.message });
        continue;
      }

      let job = executed.job;
      if (job.phase === "failed" || job.phase === "cancelled") {
        set({ currentJobId: null });
        finishItemFromJob(current.program.id, job);
        continue;
      }

      if (job.phase === "awaiting_cleanup_confirmation") {
        // 批量模式自动化流水线：卸载 -> 扫描残留 -> 自动备份并清理高置信度非关键残留 -> 下一个。
        // 后端 cleaner::clean_reviewed_traces 会在删除前强制完成可恢复备份并校验完整性；
        // 中/低置信度与受保护项仍保留在汇总中，供用户需要时人工复核，不中断队列。
        const totalFound = job.residue_review.traces.length;
        const autoCleanIds = job.residue_review.default_selected_ids;

        if (!get().cancelRequested && autoCleanIds.length > 0) {
          patchItem(current.program.id, {
            status: "cleaning",
            traces_found: totalFound,
            traces: job.residue_review.traces,
            job,
            message: t("apps.batch.auto_cleaning", { value0: totalFound, value1: autoCleanIds.length }),
          });
          try {
            const cleaned = await invoke<UninstallJobResponse>("clean_uninstall_residues", {
              request: {
                job_id: job.snapshot.job_id,
                selection: { trace_ids: autoCleanIds, confirm: true },
              },
            });
            job = cleaned.job;
          } catch (error) {
            set({ currentJobId: null });
            const details = describeError(error);
            if (details.code === "job_conflict") {
              pauseForConflict(current.program.id, details);
              return;
            }
            await dismissJobQuietly(job.snapshot.job_id);
            patchItem(current.program.id, { status: "failed", message: null, error: details.message });
            continue;
          }
        }

        if (job.phase === "awaiting_cleanup_confirmation") {
          patchItem(current.program.id, {
            traces_found: Math.max(totalFound, job.residue_review.traces.length),
            traces: computeRemainingTraces(job),
            job,
            message: t("stores.batchuninstall.message_008", { value0: computeRemainingTraces(job).length }),
          });
          try {
            const finished = await invoke<UninstallJobResponse>("finish_uninstall", {
              request: { job_id: job.snapshot.job_id },
            });
            job = finished.job;
          } catch (error) {
            set({ currentJobId: null });
            const details = describeError(error);
            if (details.code === "job_conflict") {
              pauseForConflict(current.program.id, details);
              return;
            }
            await dismissJobQuietly(job.snapshot.job_id);
            patchItem(current.program.id, { status: "failed", message: null, error: details.message });
            continue;
          }
        }
      }

      set({ currentJobId: null });
      finishItemFromJob(current.program.id, job);
    }

    if (get().cancelRequested) cancelQueuedItems(t("stores.batchuninstall.message_005"));
    set({ active: false, paused: false, currentJobId: null });
  };

  return {
    items: [],
    active: false,
    paused: false,
    cancelRequested: false,
    currentJobId: null,
    error: null,

    startQueue: async (programs) => {
      if (programs.length === 0 || get().active) return;
      set({
        items: programs.map(createItem),
        active: true,
        paused: false,
        cancelRequested: false,
        currentJobId: null,
        error: null,
      });
      await runQueue();
    },

    pauseQueue: () => {
      if (get().active) set({ paused: true });
    },

    resumeQueue: async () => {
      if (get().active) {
        set({ paused: false, error: null });
        return;
      }
      if (get().items.some((item) => item.status === "queued")) {
        set({ active: true, paused: false, cancelRequested: false, error: null });
        await runQueue();
      }
    },

    cancelQueue: () => {
      if (get().active) {
        const runningJobId = get().currentJobId;
        set({ cancelRequested: true, paused: false });
        if (runningJobId) {
          // 尝试通知后端中断可取消的残留扫描阶段；若正处于原厂卸载器阶段，
          // 后端会安全忽略或拒绝，队列会在当前项完成后停止后续项。
          void invoke("cancel_uninstall", { request: { job_id: runningJobId } }).catch(() => undefined);
        }
      } else {
        cancelQueuedItems(t("stores.batchuninstall.message_005"));
        set({ paused: false, cancelRequested: true, currentJobId: null });
      }
    },

    applyResidueCleanup: (programId, cleanedIds, bytesFreed, backupIds = []) => {
      set((state) => ({
        items: state.items.map((item) => {
          if (item.program.id !== programId) return item;
          const remainingTraces = item.traces.filter((trace) => !cleanedIds.has(trace.id));
          const removedCount = item.traces.length - remainingTraces.length;
          const totalCleaned = item.traces_cleaned + removedCount;
          const mergedBackups = [...new Set([...item.backup_session_ids, ...backupIds])];
          return {
            ...item,
            traces: remainingTraces,
            traces_cleaned: totalCleaned,
            backup_session_ids: mergedBackups,
            bytes_freed: item.bytes_freed + bytesFreed,
            message: remainingTraces.length > 0
              ? t("apps.batch.item_auto_cleaned_partial", {
                  value0: item.traces_found,
                  value1: totalCleaned,
                  value2: remainingTraces.length,
                })
              : t("apps.batch.item_auto_cleaned_all", { value0: totalCleaned }),
          };
        }),
      }));
    },

    reset: () => {
      if (get().active) return;
      set({
        items: [],
        active: false,
        paused: false,
        cancelRequested: false,
        currentJobId: null,
        error: null,
      });
    },
  };
});
