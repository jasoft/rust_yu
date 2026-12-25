import { getLanguage, t } from "../i18n/index.ts";
import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  ExternalLink,
  Info,
  Loader2,
  RefreshCw,
  ShieldCheck,
} from "lucide-react";
import { useHealthStore } from "../stores/health";
import type { HealthSeverity, ProgramHealth } from "../types";

const isTauri = () => "__TAURI_INTERNALS__" in window;

// 统计卡同时是筛选器：顶部数字与下方列表必须指向同一批数据，避免两套口径对不上。
type HealthFilter = "all" | "review" | "startup";

export function HealthCenter() {
  const report = useHealthStore((state) => state.report);
  const loading = useHealthStore((state) => state.loading);
  const error = useHealthStore((state) => state.error);
  const load = useHealthStore((state) => state.load);
  const [filter, setFilter] = useState<HealthFilter>("all");

  useEffect(() => {
    if (isTauri()) void load();
  }, [load]);

  // 缺失报告时不能直接用 ?? []：每次渲染都会生成新数组，让下面的 useMemo 永远失效。
  const programs = useMemo(() => report?.programs ?? [], [report]);
  const averageScore = useMemo(() => {
    if (programs.length === 0) return 0;
    return Math.round(programs.reduce((sum, item) => sum + item.score, 0) / programs.length);
  }, [programs]);
  const startupCount = programs.reduce((sum, item) => sum + item.startup_entry_count, 0);
  const updateHints = programs.filter((item) => item.update_hint);
  const visiblePrograms = useMemo(() => {
    if (filter === "review") return programs.filter((item) => item.status === "review");
    if (filter === "startup") return programs.filter((item) => item.startup_entry_count > 0);
    return programs;
  }, [filter, programs]);

  return (
    <section className="page health-center">
      <HealthHeader loading={loading} onRefresh={() => void load()} />
      {/* 免责声明只在页头出现一次：原型要求合并原先每行重复的提示。 */}
      <div className="health-disclaimer card-surface">
        <ShieldCheck size={17} />
        <span>{t("components.healthcenter.message_003")}</span>
      </div>
      {!isTauri() && (
        <div className="health-runtime-note card-surface">
          <Info size={17} />
          <div>
            <strong>{t("components.healthcenter.message_001")}</strong>
            <p>{t("components.healthcenter.message_002")}</p>
          </div>
        </div>
      )}
      {error && <div className="health-notice error"><AlertTriangle size={15} /><span>{error}</span></div>}
      {report ? (
        <>
          <div className="health-summary">
            <HealthStat
              label={t("components.healthcenter.message_004")}
              value={`${averageScore}/100`}
              tone={averageScore >= 70 ? "success" : "warning"}
              active={filter === "all"}
              onSelect={() => setFilter("all")}
            />
            <HealthStat
              label={t("components.healthcenter.message_005")}
              value={report.review_count}
              tone={report.review_count > 0 ? "warning" : "success"}
              active={filter === "review"}
              onSelect={() => setFilter("review")}
            />
            <HealthStat
              label={t("components.healthcenter.message_006")}
              value={startupCount}
              active={filter === "startup"}
              onSelect={() => setFilter("startup")}
            />
            <HealthStat label={t("components.healthcenter.message_007")} value={updateHints.length} />
          </div>
          {report.warnings.length > 0 && (
            <div className="health-warning-list">
              {report.warnings.map((warning) => <p key={warning}><AlertTriangle size={14} />{warning}</p>)}
            </div>
          )}
          <div className="health-list card-surface">
            <header>
              <div>
                <strong>{t("components.healthcenter.message_008")}</strong>
                <span>{report.total_programs}  {t("components.healthcenter.message_009")} {formatDate(report.evaluated_at)}</span>
              </div>
              <span className="health-count-pill">{visiblePrograms.length}  {t("components.healthcenter.message_010")}</span>
            </header>
            <div className="health-list-body">
              {visiblePrograms.length === 0 ? (
                <HealthEmpty text={programs.length === 0 ? t("components.healthcenter.message_011") : t("health.filter.empty")} />
              ) : visiblePrograms.map((item) => <HealthRow key={item.program_id} item={item} />)}
            </div>
          </div>
        </>
      ) : loading ? (
        <div className="health-loading card-surface"><Loader2 className="spinning" size={22} /><span>{t("components.healthcenter.message_019")}</span></div>
      ) : null}
    </section>
  );
}

function HealthHeader({ loading, onRefresh }: { loading: boolean; onRefresh: () => void }) {
  return (
    <div className="section-header health-header">
      <div>
        <h1><Activity size={20} />{t("app.message_033")}</h1>
        <p>{t("components.healthcenter.message_021")}</p>
      </div>
      <button type="button" className="icon-button" title={t("components.healthcenter.message_022")} onClick={onRefresh} disabled={!isTauri() || loading}>
        <RefreshCw className={loading ? "spinning" : ""} size={17} />
      </button>
    </div>
  );
}

function HealthRow({ item }: { item: ProgramHealth }) {
  const topFinding = item.findings[0];
  return (
    <article className="health-row">
      <div className={`health-score ${scoreTone(item.score)}`}><strong>{item.score}</strong></div>
      <div className="health-row-main">
        <div className="health-row-title">
          <span className="health-row-name">{item.program_name}</span>
          {item.version && <span className="health-row-version">{t("health.row.version", { value0: item.version })}</span>}
          <span className={`health-tag ${item.status === "healthy" ? "green" : "amber"}`}>
            {item.status === "healthy" ? t("components.healthcenter.message_024") : t("components.healthcenter.message_005")}
          </span>
          {item.startup_entry_count > 0 && (
            <span className="health-tag blue">{t("health.row.startup", { value0: item.startup_entry_count })}</span>
          )}
        </div>
        <div className="health-row-facts">
          <span>{item.publisher ?? t("app.message_016")}</span>
          <span>{item.last_used ? t("components.healthcenter.message_028", { value0: formatDate(item.last_used) }) : t("components.healthcenter.message_029")}</span>
        </div>
        {topFinding && (
          <p className={`health-finding ${topFinding.severity}`}>
            <FindingIcon severity={topFinding.severity} />{topFinding.title}：{topFinding.detail}
          </p>
        )}
        {item.findings.length > 1 && (
          <small className="health-more-findings">{t("components.healthcenter.message_031")} {item.findings.length - 1}  {t("components.healthcenter.message_032")}</small>
        )}
      </div>
      {item.update_hint && (
        <a className="health-update-link" href={item.update_hint.url} target="_blank" rel="noreferrer" title={item.update_hint.message}>
          <ExternalLink size={14} />{t("components.healthcenter.message_033")}
        </a>
      )}
    </article>
  );
}

function HealthStat({ label, value, tone, active, onSelect }: { label: string; value: number | string; tone?: "success" | "warning"; active?: boolean; onSelect?: () => void }) {
  const content = <><span>{label}</span><strong className={tone ?? ""}>{value}</strong></>;
  if (!onSelect) return <div className="health-stat card-surface">{content}</div>;
  return (
    <button type="button" className={`health-stat card-surface ${active ? "active" : ""}`} onClick={onSelect} aria-pressed={active}>
      {content}
    </button>
  );
}

function HealthEmpty({ text }: { text: string }) {
  return <div className="health-empty"><CheckCircle2 size={22} /><strong>{text}</strong></div>;
}

function FindingIcon({ severity }: { severity: HealthSeverity }) {
  return severity === "info" ? <Info size={14} /> : <AlertTriangle size={14} />;
}

// 分数环用三档颜色区分：>=85 良好、>=70 需关注、其余需复核；颜色与文字标签双编码。
function scoreTone(score: number): "good" | "warn" | "bad" {
  if (score >= 85) return "good";
  if (score >= 70) return "warn";
  return "bad";
}

function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.valueOf()) ? value : date.toLocaleString(getLanguage());
}
