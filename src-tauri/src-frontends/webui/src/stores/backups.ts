import { t } from "../i18n/index.ts";
import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import type {
  BackupRestoreResult,
  BackupSession,
  BackupSessionInfo,
  CommandError,
} from "../types";

interface BackupsState {
  sessions: BackupSessionInfo[];
  detailsById: Record<string, BackupSession>;
  loading: boolean;
  detailLoadingId: string | null;
  restoringId: string | null;
  deletingId: string | null;
  error: string | null;
  notice: string | null;
  load: () => Promise<void>;
  loadDetail: (sessionId: string) => Promise<BackupSession | null>;
  restore: (sessionId: string) => Promise<BackupRestoreResult | null>;
  remove: (sessionId: string) => Promise<number | null>;
  clearMessages: () => void;
}

function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object" && "message" in error) {
    return String((error as CommandError).message);
  }
  return String(error);
}

function formatFreedBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

export const useBackupsStore = create<BackupsState>((set, get) => ({
  sessions: [],
  detailsById: {},
  loading: false,
  detailLoadingId: null,
  restoringId: null,
  deletingId: null,
  error: null,
  notice: null,

  load: async () => {
    set({ loading: true, error: null });
    try {
      const sessions = await invoke<BackupSessionInfo[]>("list_backup_sessions");
      set({ sessions, loading: false });
    } catch (error) {
      set({ loading: false, error: errorMessage(error) });
    }
  },

  loadDetail: async (sessionId) => {
    set({ detailLoadingId: sessionId, error: null });
    try {
      const detail = await invoke<BackupSession>("get_backup_session", { sessionId });
      set((state) => ({
        detailLoadingId: null,
        detailsById: { ...state.detailsById, [sessionId]: detail },
      }));
      return detail;
    } catch (error) {
      set({ detailLoadingId: null, error: errorMessage(error) });
      return null;
    }
  },

  restore: async (sessionId) => {
    set({ restoringId: sessionId, error: null, notice: null });
    try {
      const result = await invoke<BackupRestoreResult>("restore_backup_session", { sessionId });
      set((state) => ({
        restoringId: null,
        detailsById: { ...state.detailsById, [sessionId]: result.session },
        notice: result.success
          ? t("stores.backups.message_001", { value0: result.restored_count })
          : t("stores.backups.message_002", { value0: result.failed_count }),
      }));
      await get().load();
      return result;
    } catch (error) {
      set({ restoringId: null, error: errorMessage(error) });
      return null;
    }
  },

  remove: async (sessionId) => {
    set({ deletingId: sessionId, error: null, notice: null });
    try {
      const freed = await invoke<number>("delete_backup_session", { sessionId });
      set((state) => {
        const nextDetails = { ...state.detailsById };
        delete nextDetails[sessionId];
        return {
          deletingId: null,
          detailsById: nextDetails,
          notice: t("backups.delete.success", { value0: formatFreedBytes(freed) }),
        };
      });
      await get().load();
      return freed;
    } catch (error) {
      set({ deletingId: null, error: errorMessage(error) });
      return null;
    }
  },

  clearMessages: () => set({ error: null, notice: null }),
}));
