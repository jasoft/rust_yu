import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import type {
  CommandError,
  DownloadUpdateRequest,
  UpdateCheckResult,
  UpdateDownloadProgress,
  UpdateDownloadResult,
} from "../types";

export type UpdateStatus =
  | "idle"
  | "checking"
  | "up-to-date"
  | "available"
  | "downloading"
  | "verifying"
  | "extracting"
  | "ready"
  | "applying"
  | "error";

interface CheckOptions {
  silent?: boolean;
  autoDownload?: boolean;
}

interface UpdaterState {
  status: UpdateStatus;
  dialogOpen: boolean;
  dismissedVersion: string | null;
  updateInfo: UpdateCheckResult | null;
  progress: UpdateDownloadProgress | null;
  downloadResult: UpdateDownloadResult | null;
  error: string | null;
  lastCheckedAt: number | null;
  checkForUpdates: (options?: CheckOptions) => Promise<void>;
  downloadUpdate: () => Promise<void>;
  applyAndRestart: () => Promise<void>;
  setProgress: (progress: UpdateDownloadProgress) => void;
  openDialog: () => void;
  closeDialog: () => void;
}

function extractErrorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object" && "message" in error) {
    return String((error as CommandError).message);
  }
  return String(error);
}

export const useUpdaterStore = create<UpdaterState>((set, get) => ({
  status: "idle",
  dialogOpen: false,
  dismissedVersion: null,
  updateInfo: null,
  progress: null,
  downloadResult: null,
  error: null,
  lastCheckedAt: null,

  checkForUpdates: async (options) => {
    const silent = options?.silent ?? false;
    const autoDownload = options?.autoDownload ?? true;
    const currentStatus = get().status;
    if (
      currentStatus === "checking" ||
      currentStatus === "downloading" ||
      currentStatus === "verifying" ||
      currentStatus === "extracting" ||
      currentStatus === "applying"
    ) {
      return;
    }

    set({ status: "checking", error: null });
    try {
      const result = await invoke<UpdateCheckResult>("check_for_updates");
      const dismissed = get().dismissedVersion === result.latest_version;
      set({
        updateInfo: result,
        lastCheckedAt: Date.now(),
        progress: null,
      });

      if (!result.has_update) {
        set({ status: "up-to-date" });
        return;
      }

      // 静默检查且本次已忽略该版本时不重复弹框；手动检查始终弹框。
      const shouldOpen = !silent || !dismissed;
      set({
        status: "available",
        dialogOpen: shouldOpen,
        downloadResult: null,
      });

      if (shouldOpen && autoDownload && result.can_auto_update) {
        await get().downloadUpdate();
      }
    } catch (error) {
      const message = extractErrorMessage(error);
      if (silent) {
        // 启动静默检查失败（如离线/限流）不打扰用户，仅记录状态。
        set({ status: "idle", error: message });
      } else {
        set({ status: "error", error: message });
      }
    }
  },

  downloadUpdate: async () => {
    const info = get().updateInfo;
    if (!info || !info.download_url || !info.asset_name || !info.asset_kind) {
      return;
    }

    set({
      status: "downloading",
      dialogOpen: true,
      error: null,
      progress: {
        phase: "downloading",
        downloaded_bytes: 0,
        total_bytes: info.asset_size,
        percent: 0,
      },
    });

    const request: DownloadUpdateRequest = {
      version: info.latest_version,
      download_url: info.download_url,
      asset_name: info.asset_name,
      asset_kind: info.asset_kind,
      expected_sha256: info.sha256_digest,
      sha256_url: info.sha256_url,
    };

    try {
      const downloadResult = await invoke<UpdateDownloadResult>("download_update", { request });
      set({
        status: "ready",
        downloadResult,
        progress: {
          phase: "ready",
          downloaded_bytes: info.asset_size ?? 0,
          total_bytes: info.asset_size,
          percent: 100,
        },
      });
    } catch (error) {
      set({
        status: "error",
        error: extractErrorMessage(error),
      });
    }
  },

  applyAndRestart: async () => {
    const result = get().downloadResult;
    if (!result) return;
    set({ status: "applying", error: null });
    try {
      await invoke("apply_update_and_restart", { downloadedExePath: result.exe_path });
    } catch (error) {
      set({
        status: "error",
        error: extractErrorMessage(error),
      });
    }
  },

  setProgress: (progress) => {
    const statusMap: Record<UpdateDownloadProgress["phase"], UpdateStatus> = {
      downloading: "downloading",
      verifying: "verifying",
      extracting: "extracting",
      ready: "ready",
      error: "error",
    };
    set({
      progress,
      status: statusMap[progress.phase] ?? get().status,
    });
  },

  openDialog: () => set({ dialogOpen: true }),

  closeDialog: () => {
    const latest = get().updateInfo?.latest_version ?? null;
    set({
      dialogOpen: false,
      dismissedVersion: latest,
    });
  },
}));
