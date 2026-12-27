import { invoke } from "@tauri-apps/api/core";

export type FrontendLogLevel = "debug" | "info" | "warn" | "error";

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/**
 * 把前端关键流转与异常上报到 Tauri 后端日志文件，使前后端共享同一条时间线，
 * 避免仅靠截图无法复现现场的问题。浏览器预览模式或调用失败时静默忽略。
 */
export function reportFrontendLog(
  level: FrontendLogLevel,
  category: string,
  message: string,
  context?: Record<string, unknown>,
): void {
  if (!isTauriRuntime()) return;
  void invoke("log_frontend_event", {
    event: {
      level,
      category,
      message,
      context: context ?? null,
    },
  }).catch(() => undefined);
}

let globalListenersInstalled = false;

export function installGlobalErrorLogging(): void {
  if (globalListenersInstalled || typeof window === "undefined") return;
  globalListenersInstalled = true;

  window.addEventListener("error", (event) => {
    reportFrontendLog("error", "window.error", event.message || "Unhandled window error", {
      filename: event.filename,
      lineno: event.lineno,
      colno: event.colno,
    });
  });

  window.addEventListener("unhandledrejection", (event) => {
    const reason = event.reason instanceof Error
      ? `${event.reason.name}: ${event.reason.message}`
      : String(event.reason);
    reportFrontendLog("error", "window.unhandledrejection", reason);
  });
}
