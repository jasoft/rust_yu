import { getLanguage, t } from "../i18n/index.ts";
import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Info,
  Loader2,
  RefreshCw,
  RotateCcw,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useBackupsStore } from "../stores/backups";
import type { BackupItemKind, BackupItemState, BackupSession, BackupSessionInfo, BackupSessionStatus } from "../types";

const isTauri = () => "__TAURI_INTERNALS__" in window;

const statusMeta: Record<BackupSessionStatus, { label: string; className: string }> = {
  prepared: { label: t("components.backupcenter.message_001"), className: "prepared" },
  partially_cleaned: { label: t("components.backupcenter.message_002"), className: "ready" },
  restored: { label: t("components.backupcenter.message_003"), className: "restored" },
  restore_failed: { label: t("components.backupcenter.message_004"), className: "failed" },
};

const kindLabel: Record<BackupItemKind, string> = {
  file: t("backups.kind.file"),
  directory: t("backups.kind.directory"),
  registry_key: t("backups.kind.registry_key"),
  registry_value: t("backups.kind.registry_value"),
};

const itemStateLabel: Record<BackupItemState, string> = {
  ready: t("backups.item_state.ready"),
  missing: t("backups.item_state.missing"),
  backup_failed: t("backups.item_state.backup_failed"),
  delete_succeeded: t("backups.item_state.delete_succeeded"),
  delete_failed: t("backups.item_state.delete_failed"),
  restored: t("backups.item_state.restored"),
  restore_failed: t("backups.item_state.restore_failed"),
};

function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.valueOf()) ? value : date.toLocaleString(getLanguage());
}

export function BackupCenter() {
  const {
    sessions,
    detailsById,
    loading,
    detailLoadingId,
    restoringId,
    deletingId,
    error,
    notice,
    load,
    loadDetail,
    restore,
    remove,
    clearMessages,
  } = useBackupsStore();
  const [expandedIds, setExpandedIds] = useState<Set<string>>(new Set());

  useEffect(() => {
    if (isTauri()) void load();
  }, [load]);

  const restorableCount = sessions.reduce((total, session) => total + session.restorable_count, 0);
  const failedCount = sessions.reduce((total, session) => total + session.failed_count, 0);
  const totalBytes = sessions.reduce((total, session) => total + session.bytes, 0);

  const handleRestore = (session: BackupSessionInfo) => {
    if (!window.confirm(t("components.backupcenter.message_005", { value0: session.reason, value1: session.restorable_count }))) return;
    void restore(session.id);
  };

  const handleDelete = (session: BackupSessionInfo) => {
    if (!window.confirm(t("backups.delete.confirm", { value0: session.reason }))) return;
    void remove(session.id);
  };

  const handleToggleDetails = (sessionId: string) => {
    const nextExpanded = !expandedIds.has(sessionId);
    setExpandedIds((current) => {
      const next = new Set(current);
      if (nextExpanded) next.add(sessionId);
      else next.delete(sessionId);
      return next;
    });
    if (nextExpanded && !detailsById[sessionId]) {
      void loadDetail(sessionId);
    }
  };

  return (
    <section className="page backup-center">
      <div className="section-header backup-header">
        <div>
          <h1><Archive size={20} />{t("app.message_036")}</h1>
          <p>{t("components.backupcenter.message_007")}</p>
        </div>
        <button type="button" className="icon-button" title={t("components.backupcenter.message_008")} onClick={() => void load()} disabled={!isTauri() || loading || restoringId !== null || deletingId !== null}>
          <RefreshCw className={loading ? "spinning" : ""} size={17} />
        </button>
      </div>

      {!isTauri() ? (
        <div className="backup-runtime-note card-surface"><Info size={17} /><div><strong>{t("components.backupcenter.message_009")}</strong><p>{t("components.backupcenter.message_010")}</p></div></div>
      ) : (
        <>
          <div className="backup-summary">
            <BackupStat label={t("components.backupcenter.message_011")} value={sessions.length} />
            <BackupStat label={t("components.backupcenter.message_012")} value={restorableCount} tone="success" />
            <BackupStat label={t("components.backupcenter.message_013")} value={failedCount} tone={failedCount > 0 ? "warning" : undefined} />
            <BackupStat label={t("components.backupcenter.message_014")} value={formatBytes(totalBytes)} />
          </div>

          {error && <div className="backup-notice error"><AlertTriangle size={15} /><span>{error}</span><button type="button" onClick={clearMessages}>{t("app.message_031")}</button></div>}
          {notice && !error && <div className="backup-notice success"><CheckCircle2 size={15} /><span>{notice}</span><button type="button" onClick={clearMessages}>{t("app.message_031")}</button></div>}

          <div className="backup-safety-note card-surface"><ShieldCheck size={16} /><span>{t("components.backupcenter.message_017")}</span></div>

          <div className="backup-list card-surface">
            {loading && sessions.length === 0 ? (
              <div className="backup-empty"><Loader2 className="spinning" size={20} />{t("components.backupcenter.message_018")}</div>
            ) : sessions.length === 0 ? (
              <div className="backup-empty"><Archive size={27} /><strong>{t("components.backupcenter.message_019")}</strong><span>{t("components.backupcenter.message_020")}</span></div>
            ) : sessions.map((session) => (
              <BackupCard
                key={session.id}
                session={session}
                detail={detailsById[session.id]}
                expanded={expandedIds.has(session.id)}
                detailLoading={detailLoadingId === session.id}
                busy={restoringId === session.id}
                deleting={deletingId === session.id}
                onToggleDetails={() => handleToggleDetails(session.id)}
                onRestore={() => handleRestore(session)}
                onDelete={() => handleDelete(session)}
              />
            ))}
          </div>
        </>
      )}
    </section>
  );
}

// 会话默认压成单行，按需展开查看备份内的每个文件/注册表项，并支持恢复或删除。
function BackupCard({
  session,
  detail,
  expanded,
  detailLoading,
  busy,
  deleting,
  onToggleDetails,
  onRestore,
  onDelete,
}: {
  session: BackupSessionInfo;
  detail?: BackupSession;
  expanded: boolean;
  detailLoading: boolean;
  busy: boolean;
  deleting: boolean;
  onToggleDetails: () => void;
  onRestore: () => void;
  onDelete: () => void;
}) {
  const status = statusMeta[session.status];
  const canRestore = session.restorable_count > 0 && session.status !== "restored";
  return (
    <article className="backup-card">
      <div className="backup-card-main">
        <div className="backup-card-icon"><Archive size={17} /></div>
        <div className="backup-card-copy">
          <div className="backup-card-title">
            <strong>{session.reason}</strong>
            <span className={`backup-status ${status.className}`}>{status.label}</span>
          </div>
          <small>
            {formatDate(session.created_at)} {t("components.backupcenter.message_021")} {session.id.slice(0, 8)}
            {" · "}{t("components.backupcenter.message_022")} {session.item_count}  {t("app.message_167")}
            {" · "}{t("components.backupcenter.message_024")} {session.restorable_count}  {t("app.message_167")}
            {" · "}{t("components.backupcenter.message_026")} {formatBytes(session.bytes)}
          </small>
        </div>
        <div className="backup-card-actions">
          <button type="button" className="secondary-button compact-button" disabled={busy || deleting} onClick={onToggleDetails}>
            {expanded ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
            {expanded ? t("backups.action.hide_details") : t("backups.action.show_details")}
          </button>
          <button type="button" className="secondary-button compact-button" disabled={!canRestore || busy || deleting} onClick={onRestore}>
            {busy ? <Loader2 className="spinning" size={13} /> : <RotateCcw size={13} />}
            {busy ? t("components.backupcenter.message_031") : session.status === "restore_failed" ? t("components.backupcenter.message_032") : t("components.backupcenter.message_033")}
          </button>
          <button type="button" className="secondary-button compact-button backup-delete-button" disabled={busy || deleting} onClick={onDelete}>
            {deleting ? <Loader2 className="spinning" size={13} /> : <Trash2 size={13} />}
            {deleting ? t("backups.action.deleting") : t("backups.action.delete")}
          </button>
        </div>
      </div>
      {session.failed_count > 0 && (
        <p className="backup-card-note"><AlertTriangle size={13} />{t("app.message_108")} {session.failed_count}  {t("app.message_167")} · {t("components.backupcenter.message_029")}</p>
      )}
      {expanded && (
        <div className="backup-detail-panel">
          {detailLoading ? (
            <div className="backup-detail-status"><Loader2 className="spinning" size={14} />{t("backups.detail.loading")}</div>
          ) : !detail || detail.items.length === 0 ? (
            <div className="backup-detail-status">{t("backups.detail.empty")}</div>
          ) : (
            <div className="backup-detail-list">
              {detail.items.map((item) => (
                <div className="backup-detail-item" key={item.trace_id}>
                  <span className={`backup-kind-badge ${item.kind}`}>{kindLabel[item.kind]}</span>
                  <span className="backup-detail-copy">
                    <code>{item.original_path}</code>
                    {item.error && <em>{item.error}</em>}
                  </span>
                  <span className={`backup-item-state ${item.state}`}>{itemStateLabel[item.state]}</span>
                  <b>{formatBytes(item.bytes)}</b>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </article>
  );
}

function BackupStat({ label, value, tone }: { label: string; value: number | string; tone?: "success" | "warning" }) {
  return <div className="backup-stat card-surface"><span>{label}</span><strong className={tone ?? ""}>{value}</strong></div>;
}