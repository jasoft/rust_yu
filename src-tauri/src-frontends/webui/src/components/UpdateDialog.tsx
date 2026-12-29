import { CheckCircle2, Download, Loader2, RefreshCw, ShieldCheck, TriangleAlert, X } from "lucide-react";
import { t } from "../i18n/index.ts";
import { useUpdaterStore } from "../stores/updater";

function formatFileSize(bytes: number | null | undefined): string {
  if (!bytes || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function UpdateDialog() {
  const {
    status,
    dialogOpen,
    updateInfo,
    progress,
    downloadResult,
    error,
    downloadUpdate,
    applyAndRestart,
    closeDialog,
  } = useUpdaterStore();

  if (!dialogOpen || !updateInfo) return null;

  const isBusy =
    status === "downloading" ||
    status === "verifying" ||
    status === "extracting" ||
    status === "applying";

  const percent = progress?.percent ?? 0;
  const phaseLabel =
    status === "downloading"
      ? t("updater.phase.downloading")
      : status === "verifying"
        ? t("updater.phase.verifying")
        : status === "extracting"
          ? t("updater.phase.extracting")
          : status === "applying"
            ? t("updater.phase.applying")
            : status === "ready"
              ? t("updater.phase.ready")
              : status === "error"
                ? t("updater.phase.error")
                : t("updater.phase.available");

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="update-dialog-title"
      data-testid="update-dialog"
    >
      <section className="update-modal card-surface" onMouseDown={(event) => event.stopPropagation()}>
        <header className="update-modal-header">
          <div className="update-modal-title">
            <span className="update-modal-icon">
              {status === "ready" ? (
                <CheckCircle2 size={20} />
              ) : status === "error" ? (
                <TriangleAlert size={20} />
              ) : (
                <Download size={20} />
              )}
            </span>
            <div>
              <h2 id="update-dialog-title">{t("updater.dialog.title")}</h2>
              <p>
                {t("updater.dialog.version_diff", {
                  value0: updateInfo.current_version,
                  value1: updateInfo.latest_version,
                })}
              </p>
            </div>
          </div>
          <button
            type="button"
            className="update-modal-close"
            aria-label={t("updater.action.later")}
            disabled={status === "applying"}
            onClick={closeDialog}
          >
            <X size={16} />
          </button>
        </header>

        <div className="update-modal-body">
          <div className="update-meta-row">
            <span>{phaseLabel}</span>
            {updateInfo.asset_size != null && (
              <small>{formatFileSize(updateInfo.asset_size)}</small>
            )}
          </div>

          {(isBusy || status === "ready") && (
            <div className="update-progress-wrap">
              <div className="update-progress-track" role="progressbar" aria-valuenow={percent} aria-valuemin={0} aria-valuemax={100}>
                <div
                  className={`update-progress-fill${status === "ready" ? " ready" : ""}`}
                  style={{ width: `${Math.max(4, Math.min(100, percent))}%` }}
                />
              </div>
              <div className="update-progress-detail">
                <span>
                  {progress
                    ? `${formatFileSize(progress.downloaded_bytes)} / ${formatFileSize(progress.total_bytes ?? updateInfo.asset_size)}`
                    : ""}
                </span>
                <strong>{`${percent}%`}</strong>
              </div>
            </div>
          )}

          {status === "ready" && downloadResult && (
            <div className="update-status-banner ready">
              <ShieldCheck size={16} />
              <span>
                {downloadResult.verified_sha256
                  ? t("updater.verified.sha256")
                  : t("updater.verified.pe_only")}
              </span>
            </div>
          )}

          {status === "error" && error && (
            <div className="update-status-banner error" role="alert">
              <TriangleAlert size={16} />
              <span>{t("updater.error.detail", { value0: error })}</span>
            </div>
          )}

          {!updateInfo.can_auto_update && status === "available" && (
            <div className="update-status-banner error">
              <TriangleAlert size={16} />
              <span>{t("updater.error.no_asset")}</span>
            </div>
          )}

          {updateInfo.release_notes.trim().length > 0 && (
            <div className="update-notes-section">
              <h3>{t("updater.dialog.release_notes")}</h3>
              <pre className="update-notes">{updateInfo.release_notes.trim()}</pre>
            </div>
          )}
        </div>

        <footer className="update-modal-footer">
          <button
            type="button"
            className="secondary-button"
            disabled={status === "applying"}
            onClick={closeDialog}
          >
            {t("updater.action.later")}
          </button>

          {status === "ready" ? (
            <button
              type="button"
              className="primary-button"
              data-testid="update-restart-button"
              onClick={() => void applyAndRestart()}
            >
              <RefreshCw size={15} />
              {t("updater.action.restart_now")}
            </button>
          ) : status === "error" && updateInfo.can_auto_update ? (
            <button
              type="button"
              className="primary-button"
              onClick={() => void downloadUpdate()}
            >
              <Download size={15} />
              {t("updater.action.retry")}
            </button>
          ) : status === "available" && updateInfo.can_auto_update ? (
            <button
              type="button"
              className="primary-button"
              onClick={() => void downloadUpdate()}
            >
              <Download size={15} />
              {t("updater.action.download_now")}
            </button>
          ) : isBusy ? (
            <button type="button" className="primary-button" disabled>
              <Loader2 size={15} className="spinning" />
              {phaseLabel}
            </button>
          ) : null}
        </footer>
      </section>
    </div>
  );
}
