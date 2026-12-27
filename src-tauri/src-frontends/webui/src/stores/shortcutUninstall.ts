import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import type {
  CommandError,
  ContextMenuStatus,
  ShortcutUninstallResolution,
} from "../types";

interface ShortcutUninstallState {
  contextMenuEnabled: boolean;
  contextMenuLoading: boolean;
  resolving: boolean;
  resolution: ShortcutUninstallResolution | null;
  error: string | null;
  loadContextMenu: () => Promise<void>;
  setContextMenuEnabled: (enabled: boolean) => Promise<void>;
  resolveStartupTarget: (shortcutPath: string) => Promise<ShortcutUninstallResolution | null>;
  clearResolution: () => void;
}

function extractErrorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object" && "message" in error) {
    return String((error as CommandError).message);
  }
  return String(error);
}

export const useShortcutUninstallStore = create<ShortcutUninstallState>((set) => ({
  contextMenuEnabled: false,
  contextMenuLoading: false,
  resolving: false,
  resolution: null,
  error: null,

  loadContextMenu: async () => {
    try {
      const status = await invoke<ContextMenuStatus>("get_shortcut_uninstall_context_menu");
      set({ contextMenuEnabled: status.enabled, error: null });
    } catch (error) {
      set({ error: extractErrorMessage(error) });
    }
  },

  setContextMenuEnabled: async (enabled) => {
    set({ contextMenuLoading: true, error: null });
    try {
      const status = await invoke<ContextMenuStatus>("set_shortcut_uninstall_context_menu", { enabled });
      set({ contextMenuEnabled: status.enabled, contextMenuLoading: false });
    } catch (error) {
      set({ contextMenuLoading: false, error: extractErrorMessage(error) });
    }
  },

  resolveStartupTarget: async (shortcutPath) => {
    set({ resolving: true, resolution: null, error: null });
    try {
      const resolution = await invoke<ShortcutUninstallResolution>(
        "resolve_shortcut_uninstall_target",
        { shortcutPath },
      );
      set({ resolution, resolving: false });
      return resolution;
    } catch (error) {
      set({ resolving: false, error: extractErrorMessage(error) });
      return null;
    }
  },

  clearResolution: () => set({ resolution: null, error: null, resolving: false }),
}));
