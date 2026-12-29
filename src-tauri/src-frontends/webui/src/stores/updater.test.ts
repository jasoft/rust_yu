import { beforeEach, describe, expect, it, vi } from "vitest";
import type { UpdateCheckResult, UpdateDownloadResult } from "../types";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { useUpdaterStore } from "./updater";

const newerRelease: UpdateCheckResult = {
  has_update: true,
  current_version: "0.1.3",
  latest_version: "0.1.4",
  release_name: "v0.1.4",
  release_url: "https://github.com/jasoft/rust_yu/releases/tag/v0.1.4",
  release_notes: "Fix bugs",
  published_at: "2026-12-29T00:00:00Z",
  asset_name: "rust-yu-0.1.4-windows-x64.exe",
  asset_size: 4096,
  asset_kind: "exe",
  download_url: "https://github.com/jasoft/rust_yu/releases/download/v0.1.4/rust-yu-0.1.4-windows-x64.exe",
  sha256_url: "https://github.com/jasoft/rust_yu/releases/download/v0.1.4/rust-yu-0.1.4-windows-x64.exe.sha256",
  sha256_digest: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  can_auto_update: true,
};

const downloadDone: UpdateDownloadResult = {
  version: "0.1.4",
  exe_path: "C:\\Temp\\rust-yu-update\\0.1.4\\rust-yu-0.1.4-windows-x64.exe",
  sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  verified_sha256: true,
};

describe("useUpdaterStore", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    useUpdaterStore.setState({
      status: "idle",
      dialogOpen: false,
      dismissedVersion: null,
      updateInfo: null,
      progress: null,
      downloadResult: null,
      error: null,
      lastCheckedAt: null,
    });
  });

  it("opens dialog and auto-downloads when a newer release is found", async () => {
    invokeMock
      .mockResolvedValueOnce(newerRelease)
      .mockResolvedValueOnce(downloadDone);

    await useUpdaterStore.getState().checkForUpdates({ silent: true, autoDownload: true });

    const state = useUpdaterStore.getState();
    expect(state.dialogOpen).toBe(true);
    expect(state.status).toBe("ready");
    expect(state.downloadResult?.exe_path).toBe(downloadDone.exe_path);
    expect(invokeMock).toHaveBeenNthCalledWith(1, "check_for_updates");
    expect(invokeMock).toHaveBeenNthCalledWith(2, "download_update", {
      request: {
        version: "0.1.4",
        download_url: newerRelease.download_url,
        asset_name: newerRelease.asset_name,
        asset_kind: "exe",
        expected_sha256: newerRelease.sha256_digest,
        sha256_url: newerRelease.sha256_url,
      },
    });
  });

  it("marks up-to-date when already on latest version", async () => {
    invokeMock.mockResolvedValueOnce({
      ...newerRelease,
      has_update: false,
      latest_version: "0.1.3",
      can_auto_update: false,
    });

    await useUpdaterStore.getState().checkForUpdates({ silent: false, autoDownload: true });

    const state = useUpdaterStore.getState();
    expect(state.status).toBe("up-to-date");
    expect(state.dialogOpen).toBe(false);
  });

  it("does not reopen dialog on silent check after dismissing the same version", async () => {
    useUpdaterStore.setState({ dismissedVersion: "0.1.4" });
    invokeMock.mockResolvedValueOnce(newerRelease);

    await useUpdaterStore.getState().checkForUpdates({ silent: true, autoDownload: true });

    const state = useUpdaterStore.getState();
    expect(state.dialogOpen).toBe(false);
    expect(state.status).toBe("available");
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });
});
