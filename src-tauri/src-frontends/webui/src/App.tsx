import { getLanguage, setLanguage, supportedLanguages, t, type Language } from "./i18n/index.ts";
import { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AppWindow,
  Archive,
  Box,
  Check,
  CheckCircle2,
  ChevronDown,
  CircleHelp,
  Database,
  FileCode2,
  FileText,
  FileWarning,
  Folder,
  FolderOpen,
  Grid2X2,
  Info,
  ListChecks,
  Loader2,
  Maximize2,
  Minus,
  Pause,
  Package,
  Play,
  RefreshCw,
  RotateCcw,
  Search,
  Settings,
  ShieldCheck,
  Sparkles,
  SquareActivity,
  Trash2,
  TriangleAlert,
  Wrench,
  X,
  Zap,
} from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getProgramIconSources } from "./lib/icon";
import { formatWindowsDate } from "./lib/date";
import { completedSuccessfully, selectAvailableItem, selectRecommendedIds, shouldFinalizeSkippedCleanupLocally } from "./lib/appWorkflow";
import {
  countProgramsBySource,
  filterPrograms,
  hasUsableUninstallCommand,
  matchesProgramSource,
  programSourceOptions,
  type ProgramSourceFilter,
} from "./lib/programFilters";
import { useProgramsStore } from "./stores/programs";
import { useTauriEvent } from "./hooks/useTauriEvent";
import { useForceUninstallStore } from "./stores/forceUninstall";
import { useShortcutUninstallStore } from "./stores/shortcutUninstall";
import { useBatchUninstallStore } from "./stores/batchUninstall";
import { useUpdaterStore } from "./stores/updater";
import { StartupManager } from "./components/StartupManager";
import { CleanerPage } from "./components/CleanerPage";
import { FileShredderPage } from "./components/FileShredderPage";
import { BackupCenter } from "./components/BackupCenter";
import { InstallMonitorManager } from "./components/InstallMonitorManager";
import { ReportCenter } from "./components/ReportCenter";
import { HealthCenter } from "./components/HealthCenter";
import { BrowserPluginsPage } from "./components/BrowserPluginsPage";
import { ToolboxPage } from "./components/ToolboxPage";
import { CleanupSafetyRules } from "./components/CleanupSafetyRules";
import { SoftwareInventoryComparison } from "./components/SoftwareInventoryComparison";
import { TracePanel } from "./components/TracePanel";
import { AboutPage } from "./components/AboutPage";
import { UpdateDialog } from "./components/UpdateDialog";
import { DeveloperToolsPage } from "./components/DeveloperToolsPage";
import { getDeveloperModeEnabled, setDeveloperModeEnabled } from "./lib/developerMode";
import { getUninstallFailureMessage } from "./components/uninstall/uninstallFeedback";
import {
  nextStageAfterScan,
  stageForBackendPhase,
  uninstallWorkflowSteps,
  type UninstallWorkflowStage,
} from "./components/uninstall/uninstallWorkflow";
import {
  analysisWorkflowSteps,
  isAnalysisWorkflowStage,
  type AnalysisWorkflowStage,
} from "./components/analysis/analysisWorkflow";
import {
  formatTraceType,
  formatUninstallEventLog,
  summarizeTraces,
  traceCategory,
} from "./components/uninstall/uninstallReport";
import { activeCoverageCount, scanAreaLabel, scanStatusLabel } from "./lib/scanCoverage";
import type {
  BatchUninstallItem,
  CleanResult,
  InstalledProgram,
  MetadataWarmupProgress,
  RegistryValueDetail,
  ScanCoverage,
  Trace,
  UninstallJobEvent,
  UninstallJob,
  UpdateDownloadProgress,
} from "./types";
import {
  DataGrid,
  type Column,
  type ColumnWidths,
} from "react-data-grid";

type Stage = UninstallWorkflowStage | AnalysisWorkflowStage;
type ScanStatus = "uninstalling" | "verifying" | "scanning" | "complete";
type ScanMode = "uninstall" | "deep-analysis";
type NavKey = "apps" | "health" | "startup" | "cleaner" | "shredder" | "backups" | "traces" | "monitor" | "inventory" | "reports" | "plugins" | "tools" | "developer" | "settings" | "about";

export interface UiProgram {
  id: string;
  name: string;
  publisher: string;
  version: string;
  size: string;
  installed: string;
  lastUsed: string;
  location: string;
  icon: string;
  iconClass: string;
  source?: InstalledProgram;
}

const mockPrograms: UiProgram[] = [
  { id: "chrome", name: "Google Chrome", publisher: "Google LLC", version: "126.0", size: "1.12 GB", installed: "2025/05/10", lastUsed: "2025/08/16", location: "C:\\Program Files\\Google\\Chrome", icon: "G", iconClass: "chrome" },
  { id: "7zip", name: "7-Zip 24.09", publisher: "Igor Pavlov", version: "24.09", size: "5.52 MB", installed: "2025/05/18", lastUsed: "2025/08/15", location: "C:\\Program Files\\7-Zip", icon: "7z", iconClass: "sevenzip" },
  { id: "vc", name: "Microsoft Visual C++ 2015–2022", publisher: "Microsoft Corporation", version: "14.42", size: "20.5 MB", installed: "2025/04/22", lastUsed: "2025/07/29", location: "C:\\Program Files\\Microsoft Visual Studio", icon: "++", iconClass: "visual" },
  { id: "edge", name: "Microsoft Edge", publisher: "Microsoft Corporation", version: "126.0", size: "654 MB", installed: "2025/05/11", lastUsed: "2025/08/17", location: "C:\\Program Files (x86)\\Microsoft\\Edge", icon: "e", iconClass: "edge" },
  { id: "notepad", name: "Notepad++ (64-bit x64)", publisher: "Notepad++ Team", version: "8.6.7", size: "16.0 MB", installed: "2025/05/04", lastUsed: "2025/08/12", location: "C:\\Program Files\\Notepad++", icon: "N", iconClass: "notepad" },
  { id: "terminal", name: "Windows Terminal", publisher: "Microsoft Corporation", version: "1.20", size: "74.1 MB", installed: "2025/05/06", lastUsed: "2025/08/10", location: "C:\\Program Files\\WindowsApps", icon: ">_", iconClass: "terminal" },
  { id: "discord", name: "Discord", publisher: "Discord Inc.", version: "1.0", size: "106 MB", installed: "2025/04/30", lastUsed: "2025/08/14", location: "C:\\Users\\Admin\\AppData\\Local\\Discord", icon: "D", iconClass: "discord" },
  { id: "everything", name: "Everything 1.4.1.1026 (x64)", publisher: "voidtools", version: "1.4.1", size: "3.14 MB", installed: "2025/05/03", lastUsed: "2025/08/09", location: "C:\\Program Files\\Everything", icon: "Q", iconClass: "everything" },
  ...Array.from({ length: 70 }, (_, index): UiProgram => {
    const row = index + 1;
    const names = ["Rust Yu Preview Utility", "Windows SDK Components", "Acme Document Suite", "Contoso Media Tools", "Northwind Data Client"];
    const publishers = ["Rust Yu Team", "Microsoft Corporation", "Acme Software Ltd.", "Contoso Labs", "Northwind Systems"];
    const name = row % 10 === 0
      ? `Enterprise Integration Toolkit ${row} - Windows x64 Preview Edition`
      : `${names[index % names.length]} ${row}`;
    const publisher = row % 8 === 0
      ? "East China Software Services (Preview)"
      : publishers[index % publishers.length];
    const month = String((row % 12) + 1).padStart(2, "0");
    const day = String((row % 27) + 1).padStart(2, "0");
    return {
      id: `preview-${row}`,
      name,
      publisher,
      version: `1.${row}.0`,
      size: row % 4 === 0 ? `${(row * 37) % 900 + 100} MB` : `${(row * 13) % 4 + 1}.${row % 10} GB`,
      installed: `2025/${month}/${day}`,
      lastUsed: row % 9 === 0 ? "—" : `2025/08/${String(18 - (row % 17)).padStart(2, "0")}`,
      location: `C:\\Program Files\\RustYuPreview\\Package-${row}`,
      icon: publishers[index % publishers.length].slice(0, 2).toUpperCase(),
      iconClass: "generic",
    };
  }),
];

function mockPathSegment(name: string) {
  return name.replace(/[<>:"/\\|?*]+/g, " ").replace(/\s+/g, " ").trim() || "Application";
}

function mockInstallRoot(program: UiProgram) {
  return program.location && program.location !== "—" ? program.location : `C:\\Program Files\\${mockPathSegment(program.name)}`;
}

function createMockTraces(program: UiProgram): Trace[] {
  const root = mockInstallRoot(program);
  const segment = mockPathSegment(program.name);
  return [
    { id: "t1", program_name: program.name, trace_type: "file", path: `${root}\\`, exists: true, size: 5_570_560, confidence: "high", description: t("app.message_001") },
    { id: "t2", program_name: program.name, trace_type: "appdata", path: `%APPDATA%\\${segment}\\`, exists: true, size: 3_276_800, confidence: "high", description: t("app.message_002") },
    { id: "t3", program_name: program.name, trace_type: "appdata", path: `%LOCALAPPDATA%\\${segment}\\`, exists: true, size: 1_310_720, confidence: "medium", description: t("app.message_003") },
    { id: "t4", program_name: program.name, trace_type: "file", path: `%TEMP%\\${segment}\\`, exists: true, size: 430_080, confidence: "low", description: t("app.message_004") },
    { id: "t5", program_name: program.name, trace_type: "shortcut", path: `%PROGRAMDATA%\\Microsoft\\Windows\\Start Menu\\Programs\\${segment}.lnk`, exists: true, size: 379_000, confidence: "medium", description: t("app.message_005") },
    { id: "t6", program_name: program.name, trace_type: "registry_key", path: `HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\${segment}.exe`, exists: true, size: 3_200, confidence: "high", description: t("app.message_006") },
    { id: "t7", program_name: program.name, trace_type: "registry_key", path: `HKCU\\Software\\${segment}`, exists: true, size: 196_000, confidence: "medium", description: t("app.message_007") },
    { id: "t8", program_name: program.name, trace_type: "registry_key", path: `HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.${segment.toLowerCase()}`, exists: true, size: 56_000, confidence: "low", description: t("app.message_008") },
  ];
}

function createMockUninstallLogs(program: UiProgram) {
  const root = mockInstallRoot(program);
  const segment = mockPathSegment(program.name);
  return [
    formatLocalLog(t("app.message_009")),
    formatLocalLog(t("app.message_010")),
    formatLocalLog(t("app.message_011", { value0: `${root}\\Uninstall.exe` })),
    formatLocalLog(t("app.message_012")),
    formatLocalLog(t("app.message_013", { value0: `${root}\\${segment}.exe` })),
    formatLocalLog(t("app.message_014", { value0: `${root}\\${segment}-manager.exe` })),
    formatLocalLog(t("app.message_015", { value0: `${root}\\${segment}.chm` })),
  ];
}

function createMockAnalysisLogs() {
  return [
    formatLocalLog(t("app.message_017")),
    formatLocalLog(t("app.message_018")),
    formatLocalLog(t("app.message_019")),
    formatLocalLog(t("app.message_020")),
  ];
}

function getInitialStage(): Stage {
  const value = new URLSearchParams(window.location.search).get("stage");
  if (value === "progress" || value === "uninstall") return "scan";
  if (value === "cleanup") return "review";
  return value === "confirm" || value === "scan" || value === "review" || value === "complete" ? value : "apps";
}

function getInitialScanStatus(): ScanStatus {
  const value = new URLSearchParams(window.location.search).get("scanStatus");
  return value === "uninstalling" || value === "verifying" || value === "scanning" ? value : "complete";
}

function isTauriRuntime() {
  return "__TAURI_INTERNALS__" in window;
}

function toPreviewInstalledProgram(program: UiProgram): InstalledProgram {
  return program.source ?? {
    id: program.id,
    name: program.name,
    publisher: program.publisher,
    version: program.version,
    install_date: null,
    last_used: null,
    is_broken_installation: false,
    install_location: program.location === "—" ? null : program.location,
    uninstall_string: `"${program.location}\\uninstall.exe"`,
    quiet_uninstall_string: null,
    uninstall_registry_key_path: null,
    install_source: "registry",
    uninstall_kind: "legacy",
    size: null,
    icon_path: null,
    icon_cache_path_32: null,
    icon_cache_path_large: null,
    size_last_updated_at: null,
    icon_data_url: null,
    icon_data_url_32: null,
    icon_data_url_48: null,
    estimated_size: null,
    display_version: program.version,
    url_info_about: null,
    help_link: null,
    install_date_source: "preview",
    install_date_confidence: "low",
    icon_source: "none",
    icon_confidence: "low",
    size_source: "preview",
    size_confidence: "low",
    metadata_confidence: "low",
  };
}

function toUiProgram(program: InstalledProgram): UiProgram {
  return {
    id: program.id,
    name: program.name,
    publisher: program.publisher ?? t("app.message_016"),
    version: program.display_version ?? program.version ?? "—",
    size: formatBytes(program.size ?? program.estimated_size),
    installed: formatWindowsDate(program.install_date) ?? t("app.message_067"),
    lastUsed: formatWindowsDate(program.last_used) ?? t("app.message_067"),
    location: program.install_location ?? "—",
    icon: program.name.slice(0, 2).toUpperCase(),
    iconClass: "generic",
    source: program,
  };
}

function formatBytes(bytes: number | null | undefined) {
  if (bytes === null || bytes === undefined) return "—";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 10 || unit === 0 ? 0 : 2)} ${units[unit]}`;
}

function formatLocalLog(message: string) {
  return `[${new Date().toLocaleTimeString(getLanguage(), { hour12: false })}] ${message}`;
}

export default function App() {
  const [stage, setStage] = useState<Stage>(getInitialStage);
  const [activeNav, setActiveNav] = useState<NavKey>("apps");
  const [developerModeEnabled, setDeveloperMode] = useState(getDeveloperModeEnabled);
  const [selectedId, setSelectedId] = useState("7zip");
  const [query, setQuery] = useState("");
  const [logs, setLogs] = useState<string[]>([]);
  const [traces, setTraces] = useState<Trace[]>([]);
  const [selectedTraceIds, setSelectedTraceIds] = useState<Set<string>>(new Set());
  const [cleanConfirm, setCleanConfirm] = useState(false);
  const [cleanupPending, setCleanupPending] = useState(false);
  const [skipCleanupFailure, setSkipCleanupFailure] = useState<string | null>(null);
  const [cleanResults, setCleanResults] = useState<CleanResult[]>([]);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [manualScanPending, setManualScanPending] = useState(false);
  const [scanMode, setScanMode] = useState<ScanMode>("uninstall");
  const [scanStatus, setScanStatus] = useState<ScanStatus>(
    () => (!isTauriRuntime() && getInitialStage() === "scan" ? getInitialScanStatus() : "uninstalling"),
  );
  const programs = useProgramsStore((state) => state.programs);
  const loading = useProgramsStore((state) => state.loading);
  const metadataLoading = useProgramsStore((state) => state.metadataLoading);
  const error = useProgramsStore((state) => state.error);
  const sourceFilter = useProgramsStore((state) => state.sourceFilter);
  const scannedTraces = useProgramsStore((state) => state.traces);
  const scannedCoverage = useProgramsStore((state) => state.scanCoverage);
  const tracesLoading = useProgramsStore((state) => state.tracesLoading);
  const loadPrograms = useProgramsStore((state) => state.loadPrograms);
  const reloadPrograms = useProgramsStore((state) => state.reloadPrograms);
  const removeProgramsByIds = useProgramsStore((state) => state.removeProgramsByIds);
  const removeProgramsByRegistryKeys = useProgramsStore((state) => state.removeProgramsByRegistryKeys);
  const applyMetadataProgress = useProgramsStore((state) => state.applyMetadataProgress);
  const setSearchQuery = useProgramsStore((state) => state.setSearchQuery);
  const setSourceFilter = useProgramsStore((state) => state.setSourceFilter);
  const scanTraces = useProgramsStore((state) => state.scanTraces);
  const cleanTraces = useProgramsStore((state) => state.cleanTraces);
  const planUninstall = useProgramsStore((state) => state.planUninstall);
  const executeUninstall = useProgramsStore((state) => state.executeUninstall);
  const cleanUninstallResidues = useProgramsStore((state) => state.cleanUninstallResidues);
  const finishUninstall = useProgramsStore((state) => state.finishUninstall);
  const cancelUninstall = useProgramsStore((state) => state.cancelUninstall);
  const dismissUninstall = useProgramsStore((state) => state.dismissUninstall);
  const resetUninstall = useProgramsStore((state) => state.resetUninstall);
  const clearError = useProgramsStore((state) => state.clearError);
  const uninstallResult = useProgramsStore((state) => state.uninstallResult);
  const uninstallJob = useProgramsStore((state) => state.uninstallJob);
  const uninstallCancelling = useProgramsStore((state) => state.uninstallCancelling);
  const uninstallFailure = getUninstallFailureMessage(error, uninstallResult);
  const forcePlan = useForceUninstallStore((state) => state.plan);
  const forceResult = useForceUninstallStore((state) => state.result);
  const forceLoading = useForceUninstallStore((state) => state.loading);
  const forceError = useForceUninstallStore((state) => state.error);
  const contextMenuEnabled = useForceUninstallStore((state) => state.contextMenuEnabled);
  const contextMenuLoading = useForceUninstallStore((state) => state.contextMenuLoading);
  const hunterLoading = useForceUninstallStore((state) => state.hunterLoading);
  const planForceTarget = useForceUninstallStore((state) => state.planTarget);
  const cleanForceSelected = useForceUninstallStore((state) => state.cleanSelected);
  const forceCandidates = useForceUninstallStore((state) => state.candidates);
  const forceCandidatesLoading = useForceUninstallStore((state) => state.candidatesLoading);
  const searchForceCandidates = useForceUninstallStore((state) => state.searchCandidates);
  const loadContextMenu = useForceUninstallStore((state) => state.loadContextMenu);
  const setContextMenuEnabled = useForceUninstallStore((state) => state.setContextMenuEnabled);
  const captureHunterTarget = useForceUninstallStore((state) => state.captureHunterTarget);
  const resetForce = useForceUninstallStore((state) => state.reset);
  const shortcutContextMenuEnabled = useShortcutUninstallStore((state) => state.contextMenuEnabled);
  const shortcutContextMenuLoading = useShortcutUninstallStore((state) => state.contextMenuLoading);
  const shortcutResolving = useShortcutUninstallStore((state) => state.resolving);
  const shortcutResolution = useShortcutUninstallStore((state) => state.resolution);
  const shortcutError = useShortcutUninstallStore((state) => state.error);
  const loadShortcutContextMenu = useShortcutUninstallStore((state) => state.loadContextMenu);
  const setShortcutContextMenuEnabled = useShortcutUninstallStore((state) => state.setContextMenuEnabled);
  const resolveShortcutTarget = useShortcutUninstallStore((state) => state.resolveStartupTarget);
  const clearShortcutResolution = useShortcutUninstallStore((state) => state.clearResolution);
  const batchItems = useBatchUninstallStore((state) => state.items);
  const batchActive = useBatchUninstallStore((state) => state.active);
  const batchPaused = useBatchUninstallStore((state) => state.paused);
  const batchError = useBatchUninstallStore((state) => state.error);
  const startBatchQueue = useBatchUninstallStore((state) => state.startQueue);
  const pauseBatchQueue = useBatchUninstallStore((state) => state.pauseQueue);
  const resumeBatchQueue = useBatchUninstallStore((state) => state.resumeQueue);
  const cancelBatchQueue = useBatchUninstallStore((state) => state.cancelQueue);
  const resetBatchQueue = useBatchUninstallStore((state) => state.reset);
  const [batchSelectedIds, setBatchSelectedIds] = useState<Set<string>>(new Set());
  const [batchOpen, setBatchOpen] = useState(false);
  const [reviewingBatchProgramId, setReviewingBatchProgramId] = useState<string | null>(null);
  const [batchReviewProgram, setBatchReviewProgram] = useState<UiProgram | null>(null);
  const [forceOpen, setForceOpen] = useState(false);
  const [startupForceTarget, setStartupForceTarget] = useState<string | null>(null);
  const [shortcutTargetProgram, setShortcutTargetProgram] = useState<UiProgram | null>(null);
  const [brokenDialogProgram, setBrokenDialogProgram] = useState<UiProgram | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    const initialize = async () => {
      await reloadPrograms();
      if (cancelled) return;
    };
    void initialize();
    return () => {
      cancelled = true;
    };
  }, [reloadPrograms]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<MetadataWarmupProgress>("installed-program-metadata-progress", (event) => {
      if (active) applyMetadataProgress(event.payload);
    }).then((cleanup) => {
      if (active) unlisten = cleanup;
      else cleanup();
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [applyMetadataProgress]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    void loadContextMenu();
    void loadShortcutContextMenu();
    void invoke<string | null>("get_force_uninstall_startup_target")
      .then((target) => {
        if (!active || !target) return;
        setStartupForceTarget(target);
        resetForce();
        setForceOpen(true);
      })
      .catch(() => undefined);
    void invoke<string | null>("get_shortcut_uninstall_startup_target")
      .then(async (shortcutPath) => {
        if (!active || !shortcutPath) return;
        setActiveNav("apps");
        const resolution = await resolveShortcutTarget(shortcutPath);
        if (!active || !resolution) return;
        if (resolution.mode === "direct" && resolution.program) {
          const uiProgram = toUiProgram(resolution.program);
          setSelectedId(resolution.program.id);
          if (hasUsableUninstallCommand(resolution.program)) {
            setShortcutTargetProgram(uiProgram);
            setStage("confirm");
          } else {
            setShortcutTargetProgram(null);
            setStage("apps");
            setBrokenDialogProgram(uiProgram);
          }
          return;
        }
        const fallbackQuery = (resolution.search_query ?? resolution.shortcut_name).trim();
        setShortcutTargetProgram(null);
        setStage("apps");
        if (fallbackQuery) {
          setQuery(fallbackQuery);
          setSearchQuery(fallbackQuery);
        }
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [loadContextMenu, loadShortcutContextMenu, resetForce, resolveShortcutTarget, setSearchQuery]);

  useEffect(() => {
    if (!manualScanPending || tracesLoading) return;
    const scanError = useProgramsStore.getState().error;
    setTraces(scannedTraces);
    // 深度分析是只读诊断入口，不绑定卸载任务；扫描结果必须由用户逐项审阅，
    // 不能沿用卸载后高置信度残留的默认勾选策略。
    setSelectedTraceIds(new Set());
    setManualScanPending(false);
    // 扫描失败不能伪装成“完成”；保留错误提示和返回入口。
    setScanStatus(scanError ? "scanning" : "complete");
  }, [manualScanPending, scannedTraces, tracesLoading]);

  useEffect(() => {
    if (programs.length === 0 || programs.some((program) => program.id === selectedId)) return;
    const preferred = programs.find((program) => /7-?zip/i.test(program.name)) ?? programs[0];
    if (preferred) setSelectedId(preferred.id);
  }, [programs, selectedId]);

  useEffect(() => {
    const available = new Set(programs.map((program) => program.id));
    setBatchSelectedIds((current) => {
      const next = new Set([...current].filter((id) => available.has(id)));
      return next.size === current.size ? current : next;
    });
  }, [programs]);

  useEffect(() => {
    if (!import.meta.env.DEV) return;
    const previewStages: Stage[] = ["apps", "confirm", "scan", "review", "complete"];
    const handlePreviewShortcut = (event: KeyboardEvent) => {
      if (!event.ctrlKey || !event.altKey) return;
      const index = Number(event.key) - 1;
      if (index >= 0 && index < previewStages.length) {
        event.preventDefault();
        setStage(previewStages[index]);
        setActiveNav("apps");
      }
    };
    window.addEventListener("keydown", handlePreviewShortcut);
    return () => window.removeEventListener("keydown", handlePreviewShortcut);
  }, []);

  useTauriEvent<UpdateDownloadProgress>("update:download-progress", (payload) => {
    useUpdaterStore.getState().setProgress(payload);
  });

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const timer = window.setTimeout(() => {
      void useUpdaterStore.getState().checkForUpdates({ silent: true, autoDownload: true });
    }, 1500);
    return () => window.clearTimeout(timer);
  }, []);

  useTauriEvent<UninstallJobEvent>("uninstall-job-progress", (payload) => {
    const activeSingleJobId = useProgramsStore.getState().uninstallJob?.snapshot.job_id;
    const isBatchJob = useBatchUninstallStore.getState().items.some(
      (item) => item.job_id === payload.job_id,
    );
    // 只有当前单选卸载向导自己的 job_id 才能推进向导界面；
    // 批量队列复用相同的后端命令，绝不能让它的进度事件劫持主界面。
    if (!activeSingleJobId || isBatchJob || payload.job_id !== activeSingleJobId) return;
    setLogs((current) => [...current, formatUninstallEventLog(payload)]);
    setStage((current) => isAnalysisWorkflowStage(current)
      ? current
      : stageForBackendPhase(current, payload.phase));
    if (payload.phase === "running_uninstaller") {
      setScanStatus("uninstalling");
    } else if (payload.phase === "verifying_removal") {
      setScanStatus("verifying");
    } else if (payload.phase === "scanning_residues") {
      setScanStatus("scanning");
      setLogs((current) => [
        ...current,
        formatLocalLog(t("app.message_017")),
        formatLocalLog(t("app.message_018")),
        formatLocalLog(t("app.message_019")),
        formatLocalLog(t("app.message_020")),
      ]);
    } else if (payload.phase === "awaiting_cleanup_confirmation") {
      setScanStatus("complete");
    } else if (payload.phase === "completed") {
      setScanStatus("complete");
    }
  }, isTauriRuntime());

  const sourcePrograms = isTauriRuntime()
    ? programs
    : mockPrograms.map(toPreviewInstalledProgram);
  const visibleSourcePrograms = isTauriRuntime()
    ? filterPrograms(sourcePrograms, sourceFilter, query)
    : [];
  const allPrograms = isTauriRuntime() ? programs.map(toUiProgram) : mockPrograms;
  const filteredPrograms = isTauriRuntime()
    ? visibleSourcePrograms.map(toUiProgram)
    : matchesProgramSource("registry", sourceFilter)
      ? allPrograms.filter((program) => `${program.name} ${program.publisher}`.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()))
      : [];
  const selectedProgram = selectAvailableItem(
    filteredPrograms,
    selectedId,
  );
  const completedProgram = uninstallJob
    ? toUiProgram(uninstallJob.snapshot.program)
    : selectedProgram;
  const workflowProgram = batchReviewProgram ?? shortcutTargetProgram ?? completedProgram ?? selectedProgram;
  const uninstallFlowActive = activeNav === "apps" && stage !== "apps";
  const activeAnalysisStage = isAnalysisWorkflowStage(stage) ? stage : null;
  const activeUninstallStage = !isAnalysisWorkflowStage(stage) && stage !== "apps" ? stage : null;
  const sourceCounts = isTauriRuntime()
    ? countProgramsBySource(programs)
    : { all: mockPrograms.length, registry: mockPrograms.length, msi: 0, store: 0 };
  const selectedBatchPrograms = sourcePrograms.filter((program) => batchSelectedIds.has(program.id));
  const runnableBatchPrograms = selectedBatchPrograms.filter((program) => hasUsableUninstallCommand(program));
  const batchHasItems = batchItems.length > 0;

  const toggleBatchSelection = (programId: string) => {
    if (batchActive) return;
    setBatchSelectedIds((current) => {
      const next = new Set(current);
      if (next.has(programId)) next.delete(programId);
      else next.add(programId);
      return next;
    });
  };

  const toggleBatchSelectionForVisible = (visibleIds: string[]) => {
    if (batchActive || visibleIds.length === 0) return;
    setBatchSelectedIds((current) => {
      const allSelected = visibleIds.every((id) => current.has(id));
      const next = new Set(current);
      if (allSelected) {
        for (const id of visibleIds) next.delete(id);
      } else {
        for (const id of visibleIds) next.add(id);
      }
      return next;
    });
  };

  const changeDeveloperMode = (enabled: boolean) => {
    setDeveloperModeEnabled(enabled);
    setDeveloperMode(enabled);
    if (!enabled && activeNav === "developer") setActiveNav("settings");
  };

  const openBatchUninstall = () => {
    if (batchActive || batchPaused || batchHasItems) {
      setBatchOpen(true);
      return;
    }
    if (batchSelectedIds.size === 0) return;
    resetBatchQueue();
    setBatchOpen(true);
  };

  const refreshAfterBatchIfNeeded = () => {
    if (!isTauriRuntime()) return;
    const completedIds = useBatchUninstallStore
      .getState()
      .items.filter((item) => item.status === "completed")
      .map((item) => item.program.id);
    if (completedIds.length > 0) {
      removeProgramsByIds(completedIds);
      void loadPrograms({ refresh: true });
    }
  };

  const startBatchUninstall = async () => {
    if (!isTauriRuntime() || runnableBatchPrograms.length === 0) return;
    await startBatchQueue(runnableBatchPrograms);
    refreshAfterBatchIfNeeded();
  };

  const resumeBatchUninstall = async () => {
    await resumeBatchQueue();
    refreshAfterBatchIfNeeded();
  };

  const reviewBatchResidues = (item: BatchUninstallItem) => {
    if (item.traces.length === 0) return;
    setBatchOpen(false);
    setReviewingBatchProgramId(item.program.id);
    setBatchReviewProgram(toUiProgram(item.program));
    setScanMode("deep-analysis");
    setStage("analysis-review");
    setTraces(item.traces);
    // 批量残留审核沿用保守边界：默认不勾选任何项，由用户逐项确认后再清理。
    setSelectedTraceIds(new Set());
    setCleanResults([]);
    setSkipCleanupFailure(null);
    setLogs([]);
    useProgramsStore.setState({
      traces: item.traces,
      scanCoverage: [],
      cleanResults: [],
      error: null,
    });
  };

  const closeBatchUninstall = () => {
    setBatchOpen(false);
    if (!batchActive && !batchPaused) {
      resetBatchQueue();
      setBatchSelectedIds(new Set());
    }
  };

  const closeForceUninstall = () => {
    if (forceResult?.success) {
      const deletedKeys = forceResult.outcomes
        .filter((outcome) => outcome.success)
        .map((outcome) => outcome.path);
      if (deletedKeys.length > 0) removeProgramsByRegistryKeys(deletedKeys);
      void loadPrograms({ refresh: true });
    }
    setForceOpen(false);
    setStartupForceTarget(null);
    resetForce();
  };

  const handleSearch = (value: string) => {
    setQuery(value);
    if (isTauriRuntime()) {
      setSearchQuery(value);
    }
  };

  const handleManualScan = () => {
    if (!selectedProgram || !hasExplicitInstallLocation(selectedProgram)) return;
    setScanMode("deep-analysis");
    setStage("analysis-scan");
    setTraces([]);
    setSelectedTraceIds(new Set());
    setLogs(createMockAnalysisLogs());
    setScanStatus("scanning");
    if (isTauriRuntime() && selectedProgram.source) {
      setManualScanPending(true);
      void scanTraces(selectedProgram.source.name, selectedProgram.source);
    } else {
      const mockTraces = createMockTraces(selectedProgram);
      setTraces(mockTraces);
      // 浏览器预览也遵守深度分析的默认不选安全边界。
      setSelectedTraceIds(new Set());
      window.setTimeout(() => {
        setScanStatus("complete");
      }, 900);
    }
  };

  const startUninstall = () => {
    const targetProgram = shortcutTargetProgram ?? selectedProgram;
    if (!targetProgram) return;
    // 失效安装不能运行标准卸载器：弹窗警告并转按名称分析残留的路径。
    if (targetProgram.source && !hasUsableUninstallCommand(targetProgram.source)) {
      setBrokenDialogProgram(targetProgram);
      return;
    }
    setScanMode("uninstall");
    setStage("scan");
    setTraces([]);
    setLogs([t("app.message_021", { value0: new Date().toLocaleTimeString(getLanguage(), { hour12: false }) })]);
    setScanStatus("uninstalling");
    if (isTauriRuntime() && targetProgram.source) {
      void (async () => {
        const planned = await planUninstall(targetProgram.source!.id);
        if (!planned) return;
        const executed = await executeUninstall(planned.snapshot.job_id, 120);
        if (!executed) return;
        const residueItems = executed.residue_review.traces;
        setTraces(residueItems);
        setSelectedTraceIds(new Set(executed.residue_review.default_selected_ids));
        const categoryLabels = { files: t("app.message_022"), user_data: t("app.message_023"), registry: t("app.message_024"), system: t("app.message_025") };
        const scanSummaryLogs = summarizeTraces(residueItems)
          .filter((summary) => summary.count > 0)
          .map((summary) => formatLocalLog(t("app.message_026", { value0: categoryLabels[summary.category], value1: summary.count, value2: formatBytes(summary.bytes) })));
        setLogs((current) => [...current, ...scanSummaryLogs]);
        setScanStatus("complete");
        setStage("scan");
      })();
    } else {
      window.setTimeout(() => {
        setScanStatus("verifying");
        setLogs((current) => [...current, formatLocalLog(t("uninstall.scan.uninstaller_complete"))]);
      }, 650);
      window.setTimeout(() => {
        setScanStatus("scanning");
        setLogs(createMockUninstallLogs(targetProgram));
      }, 1_300);
      window.setTimeout(() => {
        const mockTraces = createMockTraces(targetProgram);
        setTraces(mockTraces);
        setSelectedTraceIds(new Set(mockTraces.filter((trace) => !trace.is_critical && trace.confidence === "high").map((trace) => trace.id)));
        setScanStatus("complete");
      }, 2_200);
    }
  };

  const continueWorkflow = () => {
    if (stage !== "scan") return;
    setStage(isTauriRuntime() ? nextStageAfterScan(uninstallJob?.phase) : "review");
  };

  // 失效安装的替代路径：不运行任何卸载器，只按程序名称扫描文件与注册表残留，
  // 结果进入与“深度分析”相同的逐项复核界面，由用户确认后才清理。
  const startBrokenAnalysis = (program: UiProgram) => {
    setBrokenDialogProgram(null);
    setScanMode("deep-analysis");
    setStage("analysis-scan");
    setTraces([]);
    setSelectedTraceIds(new Set());
    setCleanResults([]);
    setLogs(createMockAnalysisLogs());
    setScanStatus("scanning");
    if (isTauriRuntime() && program.source) {
      setManualScanPending(true);
      void scanTraces(program.source.name, program.source);
    } else {
      const mockTraces = createMockTraces(program);
      setTraces(mockTraces);
      setSelectedTraceIds(new Set());
      window.setTimeout(() => {
        setScanStatus("complete");
      }, 900);
    }
  };

  const continueAnalysis = () => {
    if (stage !== "analysis-scan") return;
    setStage("analysis-review");
  };

  const cleanSelected = async () => {
    const chosen = traces.filter((trace) => selectedTraceIds.has(trace.id));
    setCleanConfirm(false);
    setSkipCleanupFailure(null);
    setCleanupPending(true);
    if (scanMode === "deep-analysis") {
      const results = await cleanTraces(true, selectedTraceIds);
      setCleanupPending(false);
      if (results.length === 0) return;
      if (reviewingBatchProgramId) {
        const cleanedIds = new Set(results.filter((item) => item.success).map((item) => item.trace_id));
        const bytesFreed = results
          .filter((item) => item.success)
          .reduce((sum, item) => sum + item.bytes_freed, 0);
        const backupIds = [...new Set(
          results
            .map((item) => item.backup_id)
            .filter((id): id is string => Boolean(id)),
        )];
        useBatchUninstallStore
          .getState()
          .applyResidueCleanup(reviewingBatchProgramId, cleanedIds, bytesFreed, backupIds);
      }
      // 必须同步写入本地 cleanResults，否则完成页始终按空数组渲染成“未清理任何项目”，
      // 掩盖真实的清理失败原因（例如备份失败或权限错误）。
      setCleanResults(results);
      setStage("analysis-complete");
      return;
    }
    if (isTauriRuntime()) {
      const jobId = useProgramsStore.getState().uninstallJob?.snapshot.job_id;
      if (!jobId) {
        setCleanupPending(false);
        return;
      }
      const result = await cleanUninstallResidues(jobId, {
        trace_ids: chosen.map((trace) => trace.id),
        confirm: true,
      });
      setCleanupPending(false);
      if (!result) return;
      if (result.phase === "awaiting_cleanup_confirmation") {
        // 部分残留清理失败，后端退回等待确认：只保留剩余未清理项，
        // 同步到前端状态，让用户可直接重试、跳过或关闭向导。
        setTraces(result.residue_review.traces);
        setSelectedTraceIds(new Set(result.residue_review.default_selected_ids));
        setCleanResults(result.cleanup_results);
        setStage("review");
        return;
      }
      if (result.phase !== "completed") {
        return;
      }
      setCleanResults(result.cleanup_results);
    } else {
      setCleanResults(chosen.map((trace) => ({ trace_id: trace.id, path: trace.path, success: true, error: null, bytes_freed: trace.size ?? 0 })));
      setCleanupPending(false);
    }
    setStage("complete");
  };

  const skipAnalysisCleanup = () => {
    if (cleanupPending || stage !== "analysis-review") return;
    setSkipCleanupFailure(null);
    setCleanResults([]);
    setStage("analysis-complete");
  };

  const skipCleanup = async () => {
    if (cleanupPending) return;
    setSkipCleanupFailure(null);
    const currentJob = useProgramsStore.getState().uninstallJob;
    const jobId = currentJob?.snapshot.job_id;
    if (shouldFinalizeSkippedCleanupLocally(isTauriRuntime(), jobId)) {
      setCleanResults([]);
      setCleanupPending(false);
      setStage("complete");
      return;
    }
    if (!jobId) return;
    if (currentJob?.phase === "completed") {
      setStage("complete");
      return;
    }
    if (currentJob?.phase === "failed" || currentJob?.phase === "cancelled") {
      exitUninstallFlow();
      return;
    }
    setCleanupPending(true);
    try {
      const result = await finishUninstall(jobId);
      if (completedSuccessfully(result)) setStage("complete");
    } catch (error) {
      setSkipCleanupFailure(error instanceof Error ? error.message : String(error));
    } finally {
      setCleanupPending(false);
    }
  };

  const exitUninstallFlow = () => {
    const jobId = useProgramsStore.getState().uninstallJob?.snapshot.job_id;
    const returnToBatch = Boolean(reviewingBatchProgramId);
    if (isTauriRuntime() && jobId) {
      void dismissUninstall(jobId);
    }
    setStage("apps");
    setCleanConfirm(false);
    setCleanupPending(false);
    setSkipCleanupFailure(null);
    setCleanResults([]);
    setScanStatus("uninstalling");
    setScanMode("uninstall");
    setLogs([]);
    setTraces([]);
    setSelectedTraceIds(new Set());
    setReviewingBatchProgramId(null);
    setBatchReviewProgram(null);
    setShortcutTargetProgram(null);
    if (shortcutResolution?.mode === "direct") clearShortcutResolution();
    resetUninstall();
    setManualScanPending(false);
    // 卸载流程中的失败信息只属于流程本身；返回列表后必须清空，
    // 否则列表会因为残留 error 被替换成错误占位、看不到任何程序。
    clearError();
    // 从批量卸载结果进入残留审核时，完成或关闭后必须回到批量汇总页，不能跳出批量流程。
    if (returnToBatch) setBatchOpen(true);
  };

  const exitAnalysisFlow = () => exitUninstallFlow();

  const cancelResidueScan = async () => {
    const jobId = useProgramsStore.getState().uninstallJob?.snapshot.job_id;
    if (!jobId) {
      setManualScanPending(false);
      exitUninstallFlow();
      return;
    }
    await cancelUninstall(jobId);
  };

  return (
    <div className={`app-frame ${isTauriRuntime() ? "native-frame" : ""}${uninstallFlowActive ? " workflow-modal-active" : ""}`}>
      {!isTauriRuntime() && <TitleBar />}
      <div className="app-body">
        <Sidebar active={activeNav} developerModeEnabled={developerModeEnabled} disabled={uninstallFlowActive} onNavigate={(next) => { setActiveNav(next); if (next === "apps") { setStage("apps"); clearError(); } }} />
        <main className="workspace">
          {activeNav === "startup" ? (
            <StartupManager />
          ) : activeNav === "cleaner" ? (
            <CleanerPage />
          ) : activeNav === "shredder" ? (
            <FileShredderPage />
          ) : activeNav === "backups" ? (
            <BackupCenter />
          ) : activeNav === "traces" ? (
            <TracePanel />
          ) : activeNav === "monitor" ? (
            <InstallMonitorManager />
          ) : activeNav === "inventory" ? (
            <SoftwareInventoryComparison />
          ) : activeNav === "reports" ? (
            <ReportCenter />
          ) : activeNav === "health" ? (
            <HealthCenter />
          ) : activeNav === "plugins" ? (
            <BrowserPluginsPage />
          ) : activeNav === "tools" ? (
            <ToolboxPage onNavigate={(next) => setActiveNav(next)} />
          ) : activeNav === "developer" && developerModeEnabled ? (
            <DeveloperToolsPage />
          ) : activeNav === "settings" ? (
            <SettingsPage
              developerModeEnabled={developerModeEnabled}
              onDeveloperModeChange={changeDeveloperMode}
              shortcutContextMenuEnabled={shortcutContextMenuEnabled}
              shortcutContextMenuLoading={shortcutContextMenuLoading}
              shortcutContextMenuError={shortcutError}
              onShortcutContextMenuChange={setShortcutContextMenuEnabled}
            />
          ) : activeNav === "about" ? (
            <AboutPage />
          ) : (
            <>
              {(shortcutResolving || shortcutResolution || shortcutError) && (
                <div
                  className={`shortcut-status-banner${shortcutError ? " error" : ""}`}
                  role={shortcutError ? "alert" : "status"}
                  data-testid="shortcut-status-banner"
                >
                  {shortcutResolving ? (
                    <Loader2 size={14} className="spinning" />
                  ) : shortcutError ? (
                    <TriangleAlert size={14} />
                  ) : (
                    <Info size={14} />
                  )}
                  <span>
                    {shortcutResolving
                      ? t("shortcut.uninstall.resolving")
                      : shortcutError
                        ? t("shortcut.uninstall.error_banner", { value0: shortcutError })
                        : shortcutResolution?.mode === "direct" && shortcutResolution.program
                          ? t("shortcut.uninstall.direct_banner", { value0: shortcutResolution.program.name })
                          : shortcutResolution && shortcutResolution.candidate_count > 1
                            ? t("shortcut.uninstall.search_banner_ambiguous", {
                                value0: shortcutResolution.candidate_count,
                                value1: shortcutResolution.search_query ?? shortcutResolution.shortcut_name,
                              })
                            : t("shortcut.uninstall.search_banner", {
                                value0: shortcutResolution?.search_query ?? shortcutResolution?.shortcut_name ?? "",
                              })}
                  </span>
                  {!shortcutResolving && (
                    <button type="button" aria-label={t("shortcut.uninstall.dismiss")} onClick={clearShortcutResolution}>
                      <X size={14} />
                    </button>
                  )}
                </div>
              )}
              {/* 应用列表在向导打开期间必须保持挂载：
                  1) 向导是模式框，背景要留在原处被压暗模糊，而不是换成一块白底；
                  2) 列表不重新挂载，返回时滚动位置自然保留，不会跳回顶部；
                  3) 它只是背景，不能被流程内的 error 清空成空表。 */}
              <AppsStage
                programs={filteredPrograms}
                selected={selectedProgram}
                selectedId={selectedProgram?.id ?? ""}
                loading={loading}
                metadataLoading={metadataLoading}
                error={stage === "apps" ? error : null}
                query={query}
                sourceFilter={sourceFilter}
                sourceCounts={sourceCounts}
                onQuery={handleSearch}
                onSourceFilter={setSourceFilter}
                onSelect={setSelectedId}
                onUninstall={() => {
                  if (!selectedProgram || batchActive) return;
                  // 失效安装不能进入标准卸载流程：弹窗警告后转按名称分析残留。
                  if (selectedProgram.source && !hasUsableUninstallCommand(selectedProgram.source)) {
                    setBrokenDialogProgram(selectedProgram);
                    return;
                  }
                  setStage("confirm");
                }}
                onScan={handleManualScan}
                canDeepAnalyze={hasExplicitInstallLocation(selectedProgram)}
                onDetails={() => setDetailsOpen(true)}
                onForceUninstall={() => { if (batchActive) return; resetForce(); setForceOpen(true); }}
                batchSelectedIds={batchSelectedIds}
                batchActive={batchActive}
                batchPaused={batchPaused}
                batchHasItems={batchHasItems}
                onToggleBatch={toggleBatchSelection}
                onToggleBatchVisible={toggleBatchSelectionForVisible}
                onOpenBatch={openBatchUninstall}
                onClearBatch={() => { if (!batchActive) setBatchSelectedIds(new Set()); }}
                onRefresh={() => isTauriRuntime() && void reloadPrograms({ refresh: true })}
              />
              {stage === "apps" || !workflowProgram ? null : activeAnalysisStage ? (
                <AnalysisWorkflowFrame
                  stage={activeAnalysisStage}
                  program={workflowProgram}
                  canClose={!cleanupPending && (activeAnalysisStage !== "analysis-scan" || scanStatus === "complete" || Boolean(error))}
                  onClose={exitAnalysisFlow}
                >
                  {activeAnalysisStage === "analysis-scan" ? (
                    <AnalysisScanStage
                      program={workflowProgram}
                      traces={traces}
                      coverage={scannedCoverage}
                      logs={logs}
                      status={scanStatus}
                      error={error}
                      onExit={exitAnalysisFlow}
                      onContinue={continueAnalysis}
                    />
                  ) : activeAnalysisStage === "analysis-review" ? (
                    <AnalysisReviewStage
                      programName={workflowProgram.name}
                      traces={traces}
                      selectedIds={selectedTraceIds}
                      cleanupPending={cleanupPending}
                      error={skipCleanupFailure ?? error}
                      onToggle={(id) => setSelectedTraceIds((current) => {
                        const next = new Set(current);
                        if (next.has(id)) next.delete(id); else next.add(id);
                        return next;
                      })}
                      onSelectRecommended={() => setSelectedTraceIds(selectRecommendedIds(traces))}
                      onClearSelection={() => setSelectedTraceIds(new Set())}
                      onRescan={() => (workflowProgram.source && !hasUsableUninstallCommand(workflowProgram.source) ? startBrokenAnalysis(workflowProgram) : handleManualScan())}
                      onExit={exitAnalysisFlow}
                      onSkip={() => skipAnalysisCleanup()}
                      onClean={() => setCleanConfirm(true)}
                      confirmOpen={cleanConfirm}
                      onConfirmClose={() => setCleanConfirm(false)}
                      onConfirm={() => void cleanSelected()}
                    />
                  ) : (
                    <AnalysisCompleteStage
                      programName={workflowProgram.name}
                      results={cleanResults}
                      traces={traces}
                      logs={logs}
                      doneLabel={reviewingBatchProgramId ? t("apps.batch.back_to_batch") : undefined}
                      onDone={exitAnalysisFlow}
                    />
                  )}
                </AnalysisWorkflowFrame>
              ) : activeUninstallStage ? (
                <UninstallWorkflowFrame
                  stage={activeUninstallStage}
                  program={workflowProgram}
                  hasResidues={traces.length > 0}
                  canClose={!cleanupPending && (activeUninstallStage !== "scan" || scanStatus === "complete" || Boolean(uninstallFailure))}
                  onClose={exitUninstallFlow}
                >
                  {activeUninstallStage === "confirm" ? <ConfirmStage
                    program={workflowProgram}
                    onCancel={exitUninstallFlow}
                    onStart={startUninstall}
                  /> : activeUninstallStage === "scan" ? (
                    <ScanStage program={workflowProgram} traces={traces} coverage={[]} logs={logs} status={scanStatus} skipUninstaller={false} error={uninstallFailure} cancelling={uninstallCancelling} onCancel={() => void cancelResidueScan()} onExit={exitUninstallFlow} onContinue={continueWorkflow} />
                  ) : activeUninstallStage === "review" ? (
                    <ReviewStage
                      traces={traces}
                      selectedIds={selectedTraceIds}
                      cleanupPending={cleanupPending}
                      error={skipCleanupFailure ?? uninstallFailure}
                      onToggle={(id) => setSelectedTraceIds((current) => {
                        const next = new Set(current);
                        if (next.has(id)) next.delete(id); else next.add(id);
                        return next;
                      })}
                      onSelectRecommended={() => setSelectedTraceIds(selectRecommendedIds(traces))}
                      onClearSelection={() => setSelectedTraceIds(new Set())}
                      allowCancel={!uninstallJob}
                      onCancel={exitUninstallFlow}
                      onSkip={() => void skipCleanup()}
                      onRescan={() => (workflowProgram.source && !hasUsableUninstallCommand(workflowProgram.source) ? startBrokenAnalysis(workflowProgram) : handleManualScan())}
                      onClean={() => setCleanConfirm(true)}
                      confirmOpen={cleanConfirm}
                      onConfirmClose={() => setCleanConfirm(false)}
                      onConfirm={() => void cleanSelected()}
                    />
                  ) : (
                    <CompleteStage
                      program={workflowProgram}
                      results={cleanResults}
                      traces={traces}
                      job={uninstallJob}
                      logs={logs}
                      onDone={exitUninstallFlow}
                    />
                  )}
                </UninstallWorkflowFrame>
              ) : null}
            </>
          )}
        </main>
      </div>
      {detailsOpen && selectedProgram && <ProgramInfoModal program={selectedProgram} onClose={() => setDetailsOpen(false)} />}
      {brokenDialogProgram && <BrokenUninstallDialog program={brokenDialogProgram} onCancel={() => setBrokenDialogProgram(null)} onAnalyze={() => startBrokenAnalysis(brokenDialogProgram)} />}
      {batchOpen && <BatchUninstallModal
        selectedPrograms={selectedBatchPrograms}
        items={batchItems}
        active={batchActive}
        paused={batchPaused}
        error={batchError}
        onStart={() => void startBatchUninstall()}
        onPause={pauseBatchQueue}
        onResume={() => void resumeBatchUninstall()}
        onCancel={cancelBatchQueue}
        onReviewResidues={reviewBatchResidues}
        onOpenBackups={() => {
          setBatchOpen(false);
          setActiveNav("backups");
        }}
        onClose={closeBatchUninstall}
      />}
      {forceOpen && <ForceUninstallModal
        initialPath={startupForceTarget ?? selectedProgram?.source?.install_location ?? ""}
        plan={forcePlan}
        result={forceResult}
        loading={forceLoading}
        error={forceError}
        candidates={forceCandidates}
        candidatesLoading={forceCandidatesLoading}
        contextMenuEnabled={contextMenuEnabled}
        contextMenuLoading={contextMenuLoading}
        hunterLoading={hunterLoading}
        onPlan={planForceTarget}
        onSearchCandidates={searchForceCandidates}
        onClean={cleanForceSelected}
        onReset={resetForce}
        onContextMenu={setContextMenuEnabled}
        onHunter={captureHunterTarget}
        onClose={closeForceUninstall}
      />}
      <UpdateDialog />
    </div>
  );
}

function TitleBar() {
  const act = async (name: "minimize" | "maximize" | "close") => {
    if (!isTauriRuntime()) return;
    const appWindow = getCurrentWindow();
    try {
      if (name === "minimize") await appWindow.minimize();
      else if (name === "maximize") await appWindow.toggleMaximize();
      else await appWindow.close();
    } catch (error) {
      console.error(t("app.message_027", { value0: name }), error);
    }
  };

  const startDragging = async (event: React.MouseEvent<HTMLElement>) => {
    if (!isTauriRuntime() || event.button !== 0) return;
    if ((event.target as HTMLElement).closest(".window-actions")) return;
    try {
      await getCurrentWindow().startDragging();
    } catch (error) {
      console.error(t("app.message_028"), error);
    }
  };

  return (
    <header
      className="titlebar"
      data-tauri-drag-region
      onMouseDown={(event) => void startDragging(event)}
      onDoubleClick={() => void act("maximize")}
    >
      <div className="brand" data-tauri-drag-region>
        <span className="brand-mark"><ShieldCheck size={16} /></span>
        <span>{t("common.brand.compact")}</span>
      </div>
      <div className="window-actions">
        <button aria-label={t("app.message_029")} onClick={() => void act("minimize")}><Minus size={15} /></button>
        <button aria-label={t("app.message_030")} onClick={() => void act("maximize")}><Maximize2 size={12} /></button>
        <button aria-label={t("app.message_031")} className="close" onClick={() => void act("close")}><X size={15} /></button>
      </div>
    </header>
  );
}

type NavEntry = { id: NavKey; label: string; icon: typeof Package };

// “证据与策略”入口已移除：它从来没有对应的渲染分支，点击只会让侧栏高亮、主区回落成
// 已安装应用列表，用户会以为功能坏了。它的能力已经分别落在“卸载记录”（报告与证据包导出）
// 和“备份与恢复”（清理前快照）里；tests/softwareInformationArchitecture.test.mjs 也锁定了
// 这个决策，不要再加回来。
// 13 项平铺在 800×600 最小窗口下会裁掉底部入口，按原型收拢为四组语义导航。
const navGroups: { label: string; items: NavEntry[] }[] = [
  {
    label: t("nav.group.apps"),
    items: [
      { id: "apps", label: t("app.message_032"), icon: Grid2X2 },
      { id: "health", label: t("app.message_033"), icon: Activity },
      { id: "startup", label: t("app.message_034"), icon: Zap },
    ],
  },
  {
    label: t("nav.group.cleanup"),
    items: [
      { id: "cleaner", label: t("app.message_035"), icon: Sparkles },
      { id: "traces", label: t("app.message_037"), icon: Archive },
      { id: "shredder", label: t("shredder.nav"), icon: FileWarning },
    ],
  },
  {
    label: t("nav.group.evidence"),
    items: [
      { id: "backups", label: t("app.message_036"), icon: ShieldCheck },
      { id: "monitor", label: t("app.message_038"), icon: SquareActivity },
      { id: "reports", label: t("app.message_040"), icon: FileText },
    ],
  },
  {
    label: t("nav.group.tools"),
    items: [
      { id: "plugins", label: t("app.message_041"), icon: AppWindow },
      { id: "tools", label: t("app.message_042"), icon: Wrench },
    ],
  },
];

const bottomNavItems: NavEntry[] = [
  { id: "settings", label: t("app.message_043"), icon: Settings },
  { id: "about", label: t("app.message_044"), icon: CircleHelp },
];

function Sidebar({ active, developerModeEnabled, disabled, onNavigate }: { active: NavKey; developerModeEnabled: boolean; disabled: boolean; onNavigate: (key: NavKey) => void }) {
  return (
    <aside className="sidebar" aria-hidden={disabled}>
      <nav className="sidebar-scroll">
        {navGroups.map((group) => (
          <div className="nav-group" key={group.label}>
            <span className="nav-group-label">{group.label}</span>
            {group.items.map((item) => <NavButton key={item.id} {...item} active={active === item.id} disabled={disabled} onClick={() => onNavigate(item.id)} />)}
          </div>
        ))}
      </nav>
      <nav className="sidebar-bottom">
        {developerModeEnabled && <NavButton id="developer" label={t("developer.nav")} icon={FileCode2} active={active === "developer"} disabled={disabled} onClick={() => onNavigate("developer")} />}
        {bottomNavItems.map((item) => <NavButton key={item.id} {...item} active={active === item.id} disabled={disabled} onClick={() => onNavigate(item.id)} />)}
      </nav>
    </aside>
  );
}

function hasExplicitInstallLocation(program: UiProgram | null | undefined): boolean {
  const location = program?.source?.install_location ?? (program?.source ? null : program?.location);
  return Boolean(location?.trim() && location.trim() !== "—");
}

function NavButton({ id, label, icon: Icon, active, disabled, onClick }: { id: NavKey; label: string; icon: typeof Package; active: boolean; disabled: boolean; onClick: () => void }) {
  return <button data-testid={`nav-${id}`} className={`nav-button ${active ? "active" : ""}`} disabled={disabled} onClick={onClick}><Icon size={17} /><span>{label}</span></button>;
}

function SectionHeader({ title, subtitle, action, icon: Icon }: { title: string; subtitle?: string; action?: React.ReactNode; icon?: typeof Package }) {
  return <div className="section-header"><div><h1>{Icon && <Icon size={20} />}{title}</h1>{subtitle && <p>{subtitle}</p>}</div>{action}</div>;
}

type ProgramGridColumnKey = "select" | "name" | "size" | "lastUsed" | "installed";

const programGridColumnKeys: readonly ProgramGridColumnKey[] = [
  "select",
  "name",
  "size",
  "lastUsed",
  "installed",
];

const defaultProgramGridWidths: Record<ProgramGridColumnKey, number> = {
  select: 42,
  name: 350,
  size: 110,
  lastUsed: 125,
  installed: 120,
};

const programGridStorageKey = "rust-yu.apps.program-grid.v2";

interface ProgramGridState {
  order: ProgramGridColumnKey[];
  widths: Record<ProgramGridColumnKey, number>;
}

function isProgramGridColumnKey(value: unknown): value is ProgramGridColumnKey {
  return typeof value === "string" && programGridColumnKeys.includes(value as ProgramGridColumnKey);
}

function readProgramGridState(): ProgramGridState {
  const fallback: ProgramGridState = {
    order: [...programGridColumnKeys],
    widths: { ...defaultProgramGridWidths },
  };
  if (typeof window === "undefined") return fallback;

  try {
    const raw = window.localStorage.getItem(programGridStorageKey);
    if (!raw) return fallback;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return fallback;
    const value = parsed as { order?: unknown; widths?: unknown };
    const persistedOrder = Array.isArray(value.order) && value.order.every(isProgramGridColumnKey)
      ? value.order
      : [];
    const order = ["select" as ProgramGridColumnKey, ...new Set(persistedOrder.filter((key) => key !== "select"))];
    for (const key of programGridColumnKeys) {
      if (!order.includes(key)) order.push(key);
    }
    const widths = { ...defaultProgramGridWidths };
    if (value.widths && typeof value.widths === "object") {
      for (const key of programGridColumnKeys) {
        const width = (value.widths as Record<string, unknown>)[key];
        if (typeof width === "number" && Number.isFinite(width) && width >= 42 && width <= 900) {
          widths[key] = width;
        }
      }
    }
    return { order, widths };
  } catch {
    return fallback;
  }
}

function columnWidthsFromState(widths: Record<ProgramGridColumnKey, number>): ColumnWidths {
  return new Map(
    programGridColumnKeys.map((key) => [key, { type: "resized", width: widths[key] }]),
  );
}

function AppsStage(props: {
  programs: UiProgram[]; selected: UiProgram | null; selectedId: string; loading: boolean; metadataLoading: boolean;
  error: string | null; query: string; sourceFilter: ProgramSourceFilter;
  sourceCounts: Record<ProgramSourceFilter, number>;
  onQuery: (value: string) => void; onSourceFilter: (value: ProgramSourceFilter) => void; onSelect: (id: string) => void;
  onUninstall: () => void; onScan: () => void; onDetails: () => void; onRefresh: () => void;
  canDeepAnalyze: boolean;
  onForceUninstall: () => void;
  batchSelectedIds: Set<string>; batchActive: boolean; batchPaused: boolean; batchHasItems: boolean;
  onToggleBatch: (id: string) => void; onToggleBatchVisible: (ids: string[]) => void; onOpenBatch: () => void;
  onClearBatch: () => void;
}) {
  const [gridState, setGridState] = useState<ProgramGridState>(readProgramGridState);
  const { batchActive, batchPaused, batchHasItems, batchSelectedIds, onToggleBatch, onToggleBatchVisible } = props;
  const visibleIds = useMemo(() => props.programs.map((program) => program.id), [props.programs]);
  const visibleSelectedCount = useMemo(
    () => visibleIds.filter((id) => batchSelectedIds.has(id)).length,
    [visibleIds, batchSelectedIds],
  );
  const allVisibleSelected = visibleIds.length > 0 && visibleSelectedCount === visibleIds.length;
  const someVisibleSelected = visibleSelectedCount > 0 && !allVisibleSelected;
  const columnWidths = useMemo(() => columnWidthsFromState(gridState.widths), [gridState.widths]);
  const displayPrograms = useMemo(
    () => props.programs.map((program) => ({
      ...program,
      // 原生程序已经在 toUiProgram 中按 Windows 区域格式化；预览数据仍需在这里统一处理。
      installed: program.source
        ? program.installed
        : formatWindowsDate(program.installed) ?? t("app.message_067"),
      lastUsed: program.source
        ? program.lastUsed
        : formatWindowsDate(program.lastUsed) ?? t("app.message_067"),
    })),
    [props.programs],
  );

  useEffect(() => {
    try {
      window.localStorage.setItem(programGridStorageKey, JSON.stringify(gridState));
    } catch {
      // 本地存储不可用时仍保留当前会话中的列宽，不能阻断应用列表。
    }
  }, [gridState]);

  const columns = useMemo<readonly Column<UiProgram>[]>(() => {
    const columnsByKey: Record<ProgramGridColumnKey, Column<UiProgram>> = {
      select: {
        key: "select",
        name: t("app.message_052"),
        width: gridState.widths.select,
        minWidth: 42,
        maxWidth: 42,
        resizable: false,
        draggable: false,
        cellClass: "program-grid-select-cell",
        headerCellClass: "program-grid-select-header",
        renderHeaderCell: () => (
          <input
            type="checkbox"
            aria-label={t("apps.batch.select_all")}
            checked={allVisibleSelected}
            disabled={batchActive || visibleIds.length === 0}
            ref={(element) => {
              if (element) element.indeterminate = someVisibleSelected;
            }}
            onClick={(event) => event.stopPropagation()}
            onChange={() => onToggleBatchVisible(visibleIds)}
          />
        ),
        renderCell: ({ row }) => (
          <input
            type="checkbox"
            aria-label={t("app.message_059", { value0: row.name })}
            checked={batchSelectedIds.has(row.id)}
            disabled={batchActive}
            onClick={(event) => event.stopPropagation()}
            onChange={() => onToggleBatch(row.id)}
          />
        ),
      },
      name: {
        key: "name",
        name: t("app.message_053"),
        width: gridState.widths.name,
        minWidth: 210,
        renderCell: ({ row }) => (
          <span className="program-grid-name-cell">
            <AppIcon program={row} />
            <span className="program-grid-name-copy">
              <span className="program-grid-name-line">
                {row.source?.is_broken_installation && <span className="program-grid-broken-icon" title={t("app.installation_status.broken")} aria-label={t("app.installation_status.broken")}><TriangleAlert size={14} /></span>}
                <strong className={row.source?.is_broken_installation ? "program-grid-name-broken" : undefined}>{row.name}</strong>
              </span>
              <span className="program-grid-publisher">{row.publisher}</span>
            </span>
          </span>
        ),
      },
      size: {
        key: "size",
        name: t("app.message_055"),
        width: gridState.widths.size,
        minWidth: 100,
        cellClass: "program-grid-size-cell",
        headerCellClass: "program-grid-size-header",
        renderCell: ({ row }) => <span className="program-grid-text-cell">{row.size}</span>,
      },
      lastUsed: {
        key: "lastUsed",
        name: t("app.last_used"),
        width: gridState.widths.lastUsed,
        minWidth: 115,
        cellClass: "program-grid-last-used-cell",
        headerCellClass: "program-grid-last-used-header",
        renderCell: ({ row }) => <span className="program-grid-text-cell">{row.lastUsed}</span>,
      },
      installed: {
        key: "installed",
        name: t("app.message_056"),
        width: gridState.widths.installed,
        minWidth: 100,
        cellClass: "program-grid-installed-cell",
        headerCellClass: "program-grid-installed-header",
        renderCell: ({ row }) => <span className="program-grid-text-cell">{row.installed}</span>,
      },
    };
    return gridState.order.map((key) => columnsByKey[key]);
  }, [allVisibleSelected, batchActive, batchSelectedIds, gridState.order, gridState.widths, onToggleBatch, onToggleBatchVisible, someVisibleSelected, visibleIds]);

  const handleColumnWidthsChange = (nextColumnWidths: ColumnWidths) => {
    setGridState((current) => {
      const widths = { ...current.widths };
      for (const [key, value] of nextColumnWidths) {
        if (isProgramGridColumnKey(key) && Number.isFinite(value.width)) {
          widths[key] = value.width;
        }
      }
      return { ...current, widths };
    });
  };

  const handleColumnsReorder = (sourceColumnKey: string, targetColumnKey: string) => {
    if (!isProgramGridColumnKey(sourceColumnKey) || !isProgramGridColumnKey(targetColumnKey)) return;
    // 选择列固定在第一列，不允许其他列拖到它前面。
    if (sourceColumnKey === "select" || targetColumnKey === "select") return;
    setGridState((current) => {
      const order = [...current.order];
      const sourceIndex = order.indexOf(sourceColumnKey);
      const targetIndex = order.indexOf(targetColumnKey);
      if (sourceIndex < 0 || targetIndex < 0 || sourceIndex === targetIndex) return current;
      order.splice(sourceIndex, 1);
      order.splice(order.indexOf(targetColumnKey), 0, sourceColumnKey);
      return { ...current, order };
    });
  };

  const noRowsMessage = props.error
    ? <div className="table-message error">{props.error}</div>
    : props.loading && props.programs.length === 0
      ? <div className="table-message">{t("app.message_057")}</div>
      : <div className="table-message">{t("app.message_058")}</div>;

  // 检查器只展示列表里看不到的信息，避免同一份数据在左右两侧重复。
  const selectedSource = props.selected?.source?.install_source;
  const selectedSourceLabel = selectedSource === "msi"
    ? t("common.format.msi")
    : selectedSource === "store"
      ? t("common.source.microsoft_store")
      : selectedSource === "registry"
        ? t("app.message_024")
        : t("app.message_296");

  return (
    <div className="page apps-page">
      <SectionHeader icon={Grid2X2} title={t("app.message_032")} subtitle={t("app.apps.subtitle")} action={<div className="header-actions">{(batchActive || batchPaused || batchHasItems) && <button className="secondary-button compact-button" onClick={props.onOpenBatch}><ListChecks size={14} />{t("apps.batch.view_queue")}</button>}<button className="secondary-button compact-button" disabled={batchActive} title={batchActive ? t("apps.batch.busy_hint") : undefined} onClick={props.onForceUninstall}><Wrench size={14} />{t("app.message_048")}</button><button className="icon-button" disabled={props.loading || props.metadataLoading} title={props.metadataLoading ? t("app.message_049") : t("app.message_050")} onClick={props.onRefresh}><RefreshCw className={props.loading || props.metadataLoading ? "spinning" : ""} size={17} /></button></div>} />
      <div className="toolbar">
        <label className="search-box"><Search size={16} /><input data-testid="program-search" value={props.query} onChange={(event) => props.onQuery(event.target.value)} placeholder={t("app.message_051")} /></label>
        <div className="filter-pills">
          {programSourceOptions.map((option) => (
            <button key={option.id} className={props.sourceFilter === option.id ? "selected" : ""} onClick={() => props.onSourceFilter(option.id)}>
              {option.label}<span>{props.sourceCounts[option.id]}</span>
            </button>
          ))}
        </div>
      </div>
      <div className="apps-layout">
        <div className="program-table card-surface">
          <div className="program-grid-shell">
            <DataGrid
              className="program-grid rdg-light"
              data-testid="program-grid"
              aria-label={t("app.message_032")}
              columns={columns}
              rows={props.error ? [] : displayPrograms}
              rowKeyGetter={(row) => row.id}
              rowHeight={52}
              headerRowHeight={38}
              columnWidths={columnWidths}
              onColumnWidthsChange={handleColumnWidthsChange}
              onColumnsReorder={handleColumnsReorder}
              defaultColumnOptions={{ minWidth: 80, resizable: true, draggable: true }}
              rowClass={(row) => props.selectedId === row.id ? "program-grid-row-selected" : undefined}
              onCellClick={(args, event) => {
                if (args.column.key === "select") {
                  event.preventGridDefault();
                  // 点击复选框本体交由 input onChange 处理，避免双重触发；点击单元格空白区也同步切换勾选。
                  const target = event.target as HTMLElement | null;
                  if (!target?.closest('input[type="checkbox"]')) {
                    onToggleBatch(args.row.id);
                  }
                  return;
                }
                event.preventGridDefault();
                props.onSelect(args.row.id);
              }}
              onCellKeyDown={(args, event) => {
                if (args.mode !== "ACTIVE" || !args.row || !args.column) return;
                if (event.key === "Enter" || event.key === " ") {
                  event.preventGridDefault();
                  if (args.column.key === "select") {
                    onToggleBatch(args.row.id);
                  } else {
                    props.onSelect(args.row.id);
                  }
                }
              }}
              renderers={{ noRowsFallback: noRowsMessage }}
            />
          </div>
          <div className="table-footer">{t("app.message_060")} {props.programs.length}  {t("app.message_061")}{props.batchSelectedIds.size > 0 ? t("app.message_062", { value0: props.batchSelectedIds.size }) : ""}</div>
        </div>
        {props.selected && <aside className="program-detail card-surface">
          <div className="detail-app"><AppIcon program={props.selected} large /><h2 className={props.selected.source?.is_broken_installation ? "program-name-broken" : undefined}>{props.selected.source?.is_broken_installation && <TriangleAlert className="program-name-warning-icon" size={15} aria-label={t("app.installation_status.broken")} />}{props.selected.name}</h2><p>{props.selected.publisher}</p></div>
          <div className="detail-stats">
            <div className="detail-stat"><span>{t("apps.inspector.size")}</span><strong>{props.selected.size}</strong></div>
            <div className="detail-stat"><span>{t("apps.inspector.source")}</span><strong>{selectedSourceLabel}</strong></div>
          </div>
          <dl><div><dt>{t("app.message_063")}</dt><dd>{props.selected.version}</dd></div><div><dt>{t("app.message_056")}</dt><dd>{props.selected.installed}</dd></div><div><dt>{t("app.last_used")}</dt><dd>{props.selected.lastUsed}</dd></div></dl>
          <div className="detail-path"><span>{t("app.message_304")}</span><code>{props.selected.location}</code></div>
          <div className="detail-actions">
            <button onClick={props.onDetails}><Info size={14} />{t("app.message_068")}</button>
            <button data-testid="program-deep-analysis" disabled={!props.canDeepAnalyze} onClick={props.onScan}><Search size={14} />{t("app.deep_analysis.action")}</button>
          </div>
          <button data-testid="program-uninstall" className="primary-button uninstall-button" disabled={batchActive} title={batchActive ? t("apps.batch.busy_hint") : undefined} onClick={props.onUninstall}><Trash2 size={16} />{t("apps.uninstall.safe")}</button>
          <p className="detail-footnote">{t("apps.inspector.note")}</p>
        </aside>}
      </div>
      {(props.batchSelectedIds.size > 0 || batchActive || batchPaused) && (
        <div className="apps-batch-bar">
          <strong>{batchActive || batchPaused ? t("apps.batch.busy_hint") : t("apps.batch.selected", { value0: props.batchSelectedIds.size })}</strong>
          <button type="button" className="batch-run" onClick={props.onOpenBatch}>
            {batchActive || batchPaused ? t("apps.batch.view_queue") : t("apps.batch.preview")}
          </button>
          <button type="button" className="batch-dismiss" disabled={batchActive} onClick={props.onClearBatch}>
            {t("apps.batch.clear")}
          </button>
        </div>
      )}
    </div>
  );
}

function AppIcon({ program, large = false }: { program: UiProgram; large?: boolean }) {
  const iconSources = program.source ? getProgramIconSources(program.source, { large }) : null;
  const storeIconClass = program.source?.install_source === "store" ? " store-icon" : "";
  if (iconSources) return <img className={`app-icon${large ? " large" : ""}${storeIconClass}`} src={iconSources.src} srcSet={iconSources.srcSet} alt="" />;
  return <span className={`app-icon ${large ? "large" : ""} ${program.iconClass}`}>{program.icon}</span>;
}

const workflowStepLabels = {
  confirm: "uninstall.workflow.stage.confirm",
  scan: "uninstall.workflow.stage.scan",
  review: "uninstall.workflow.stage.review",
  complete: "uninstall.workflow.stage.complete",
} as const;

function UninstallWorkflowFrame({ stage, program, hasResidues, canClose, onClose, children }: { stage: Exclude<UninstallWorkflowStage, "apps">; program: UiProgram; hasResidues: boolean; canClose: boolean; onClose: () => void; children: React.ReactNode }) {
  const currentIndex = uninstallWorkflowSteps.indexOf(stage);
  // 0 残留时流程不会进入复核：阶段条必须显式标注「已跳过」，不能把没发生的步骤画成绿色已完成。
  const reviewSkipped = !hasResidues && (stage === "review" || stage === "complete");
  return (
    <div className="page uninstall-workflow" data-testid="uninstall-workflow" data-workflow-stage={stage}>
      <header className="workflow-header">
        <div className="workflow-heading">
          <span><ShieldCheck size={18} /></span>
          <div><h1>{t("uninstall.workflow.title")}</h1><p>{t("uninstall.workflow.program", { value0: program.name })}</p></div>
          <strong>{t("uninstall.workflow.position", { value0: currentIndex + 1, value1: uninstallWorkflowSteps.length })}</strong>
          <button type="button" data-testid="workflow-close" className="workflow-close-button" aria-label={t("uninstall.action.close_wizard")} disabled={!canClose} onClick={onClose}><X size={16} /></button>
        </div>
        <ol className="workflow-steps" aria-label={t("uninstall.workflow.progress_label")}>
          {uninstallWorkflowSteps.map((step, index) => {
            const skipped = step === "review" && reviewSkipped;
            const state = skipped ? "skipped" : index < currentIndex ? "done" : index === currentIndex ? "current" : "pending";
            return <li key={step} className={state} aria-current={state === "current" ? "step" : undefined}><span>{state === "done" ? <Check size={12} /> : skipped ? "–" : index + 1}</span><strong>{skipped ? t("uninstall.workflow.stage.review_skipped") : t(workflowStepLabels[step])}</strong></li>;
          })}
        </ol>
      </header>
      <section className="workflow-stage-panel">{children}</section>
    </div>
  );
}

function ConfirmStage(props: {
  program: UiProgram; onCancel: () => void; onStart: () => void;
}) {
  return (
    <div className="page focused-page" data-testid="workflow-confirm">
      <SectionHeader icon={ShieldCheck} title={t("app.message_072")} subtitle={t("app.message_073")} />
      <div className="confirm-card card-surface">
        {/* 原型阶段 1：左栏交代对象与风险，右栏给出影响评估与自动保障，避免 470px 窄卡片。 */}
        <div className="confirm-columns">
          <div className="confirm-column">
            <div className="confirm-program"><AppIcon program={props.program} large /><div><h2>{props.program.name}</h2><p>{props.program.publisher}<span>·</span>{props.program.size}</p></div></div>
            <div className="warning-banner"><TriangleAlert size={21} /><div><strong>{t("app.message_074")}</strong><p>{t("app.message_075")}</p></div></div>
            <div className="workflow-guarantees">
              <div><ShieldCheck size={16} /><span><strong>{t("uninstall.workflow.snapshot")}</strong><small>{t("uninstall.workflow.snapshot_detail")}</small></span><b>{t("uninstall.workflow.automatic")}</b></div>
              <div><Search size={16} /><span><strong>{t("app.message_087")}</strong><small>{t("uninstall.workflow.scan_detail")}</small></span><b>{t("uninstall.workflow.automatic")}</b></div>
            </div>
          </div>
          <div className="confirm-column">
            <div className="risk-list">
              <h3>{t("app.message_076")}</h3>
              {/* 风险等级用「色点 + 文字」双编码，不能只靠颜色区分。 */}
              <div className="risk-row"><span>{t("app.message_077")}</span><span className="risk-chip medium">{t("app.message_078")}</span></div>
              <div className="risk-row"><span>{t("app.message_079")}</span><span className="risk-chip medium">{t("app.message_078")}</span></div>
              <div className="risk-row"><span>{t("app.message_081")}</span><span className="risk-chip low">{t("app.message_082")}</span></div>
              <div className="risk-row"><span>{t("app.message_083")}</span><span className="risk-chip none">{t("app.message_067")}</span></div>
            </div>
            <p className="confirm-autonote">{t("uninstall.confirm.auto_note")}</p>
          </div>
        </div>
        <div className="dialog-actions"><button className="secondary-button" onClick={props.onCancel}>{t("app.message_089")}</button><button data-testid="workflow-start" className="primary-button" onClick={props.onStart}><Play size={15} fill="currentColor" />{t("app.message_090")}</button></div>
      </div>
    </div>
  );
}

// 失效安装的卸载警告对话框：标准卸载不可用，提供按名称分析残留的替代路径。
function BrokenUninstallDialog({ program, onCancel, onAnalyze }: {
  program: UiProgram; onCancel: () => void; onAnalyze: () => void;
}) {
  return (
    <div className="modal-backdrop" onMouseDown={onCancel}>
      <section className="force-uninstall-modal" data-testid="broken-uninstall-dialog" onMouseDown={(event) => event.stopPropagation()}>
        <header>
          <div><span className="force-modal-mark"><TriangleAlert size={19} /></span><span><h2>{t("uninstall.broken.title")}</h2><p>{t("uninstall.broken.program", { value0: program.name })}</p></span></div>
          <button aria-label={t("app.message_191")} onClick={onCancel}><X size={17} /></button>
        </header>
        <div className="force-form">
          <div className="force-warning" role="alert"><TriangleAlert size={17} /><span>{t("uninstall.broken.description")}</span></div>
          <p className="force-entry-help">{t("uninstall.broken.hint")}</p>
        </div>
        <footer>
          <span>{t("uninstall.broken.footer")}</span>
          <div className="dialog-actions">
            <button className="secondary-button" onClick={onCancel}>{t("app.message_089")}</button>
            <button data-testid="broken-analyze-start" className="primary-button" onClick={onAnalyze}><Search size={15} />{t("uninstall.broken.action")}</button>
          </div>
        </footer>
      </section>
    </div>
  );
}

// 扫描阶段的公共展示件：卸载向导与深度分析共用，避免两套雷达、区域行和日志实现各自漂移。
type ScanDomainKey = "files" | "user_data" | "registry" | "system";

function scanDomainMeta(program: UiProgram) {
  return [
    { category: "files" as ScanDomainKey, icon: Folder, title: t("app.message_115"), path: program.location || t("app.message_116"), hint: t("app.message_117") },
    { category: "user_data" as ScanDomainKey, icon: Box, title: t("app.message_023"), path: "%APPDATA% · %LOCALAPPDATA%", hint: t("app.message_119") },
    { category: "registry" as ScanDomainKey, icon: Database, title: t("app.message_024"), path: "HKCU · HKLM\\Software", hint: t("app.message_121") },
    { category: "system" as ScanDomainKey, icon: ShieldCheck, title: t("app.message_025"), path: t("app.message_123"), hint: t("app.message_124") },
  ];
}

function ScanRadarCard({ isComplete, active, failed = false, count, caption, areaText, sizeText }: {
  isComplete: boolean; active: boolean; failed?: boolean; count: React.ReactNode; caption: string; areaText: string; sizeText: string;
}) {
  return (
    <div className="scan-radar">
      <div className={`radar ${isComplete ? "done" : ""} ${failed ? "failed" : ""} ${!active || failed ? "waiting" : ""}`}>
        <div className="radar-sweep" />
        <span className="radar-dot one" />
        <span className="radar-dot two" />
        <span className="radar-dot three" />
        <div className="radar-center"><strong>{count}</strong><span>{caption}</span></div>
      </div>
      <div className="scan-mini-stats">
        <div><span>{t("app.message_140")}</span><strong>{areaText}</strong></div>
        <div><span>{t("app.message_143")}</span><strong>{sizeText}</strong></div>
      </div>
    </div>
  );
}

function ScanDomainRow({ icon: Icon, title, path, hint, state, statusText, badgeText }: {
  icon: typeof Package; title: string; path: string; hint: string;
  state: "waiting" | "active" | "done"; statusText: string; badgeText: string;
}) {
  return (
    <div className={`scan-location ${state}`}>
      <Icon size={20} />
      <div><strong>{title}</strong><span>{path}</span><small>{hint}</small></div>
      <em>{statusText}</em>
      <b>{badgeText}</b>
    </div>
  );
}

function ScanLogPanel({ logs, isComplete, failed = false, doneText, runningText, failedText }: {
  logs: string[]; isComplete: boolean; failed?: boolean; doneText: string; runningText: string; failedText?: string;
}) {
  const statusIcon = failed
    ? <TriangleAlert size={13} />
    : isComplete
      ? <Check size={13} />
      : <Loader2 size={13} className="spinning" />;
  const statusText = failed ? (failedText ?? t("app.message_108")) : isComplete ? doneText : runningText;
  return (
    <div className="scan-live-log card-surface">
      <div className="panel-title">
        <span>{statusIcon}{t("app.message_148")}</span>
        <strong>{statusText}</strong>
        <em>{t("uninstall.scan.log_count", { value0: logs.length })}</em>
      </div>
      <div className="scan-log-body">
        {logs.length > 0 ? logs.map((log, index) => <p key={`${log}-${index}`}>{log}</p>) : <p>{t("app.message_151")}</p>}
      </div>
    </div>
  );
}

function ScanStage({
  program,
  traces,
  coverage,
  logs,
  status,
  skipUninstaller,
  error,
  cancelling,
  onCancel,
  onExit,
  onContinue,
}: {
  program: UiProgram;
  traces: Trace[];
  coverage: ScanCoverage[];
  logs: string[];
  status: ScanStatus;
  skipUninstaller: boolean;
  error: string | null;
  cancelling: boolean;
  onCancel: () => void;
  onExit: () => void;
  onContinue: () => void;
}) {
  const hasError = Boolean(error);
  const summaries = summarizeTraces(traces);
  const domains = scanDomainMeta(program);
  const isComplete = status === "complete" && !hasError;
  const scanActive = status === "scanning" && !hasError;
  const uninstallerComplete = scanActive || isComplete;
  const uninstallerLabel = skipUninstaller
    ? t("uninstall.scan.uninstaller_skipped")
    : status === "uninstalling"
      ? t("uninstall.scan.uninstaller_calling")
      : status === "verifying"
        ? t("uninstall.scan.uninstaller_verifying")
        : t("uninstall.scan.uninstaller_complete");
  const processHint = skipUninstaller ? t("uninstall.scan.deep_analysis_hint") : t("uninstall.scan.same_page_hint");
  const progressValue = status === "uninstalling" ? 15 : status === "verifying" ? 32 : isComplete ? 100 : undefined;
  const title = status === "uninstalling"
    ? t("uninstall.scan.uninstaller_running", { value0: program.name })
    : status === "verifying"
      ? t("uninstall.scan.verifying", { value0: program.name })
      : isComplete
        ? t("app.message_125")
        : t("app.message_126");
  const subtitle = status === "uninstalling" || status === "verifying"
    ? processHint
    : t("app.message_127", { value0: program.name, value1: isComplete ? t("app.message_325") : t("app.message_326") });
  const totalBytes = traces.reduce((sum, trace) => sum + (trace.size ?? 0), 0);
  const areaText = isComplete
    ? coverage.length > 0 ? `${activeCoverageCount(coverage)} / ${coverage.length}` : "4 / 4"
    : scanActive
      ? t("app.message_136")
      : coverage.length > 0 ? `0 / ${coverage.length}` : "0 / 4";
  const sizeText = isComplete ? formatBytes(totalBytes) : scanActive ? t("app.message_144") : "—";
  const radarCount = hasError ? <TriangleAlert size={28} /> : isComplete ? traces.length : scanActive ? "…" : <Package size={28} />;
  const radarCaption = hasError ? t("app.message_108") : isComplete ? t("app.message_128") : scanActive ? t("app.message_129") : t("uninstall.scan.preparing");
  const footerNote = hasError
    ? t("app.message_101")
    : !isComplete
      ? processHint
      : traces.length > 0
        ? t("uninstall.scan.found_note", { value0: traces.length, value1: formatBytes(totalBytes) })
        : t("uninstall.scan.zero_note");
  return (
    <div className={`page scan-page ${isComplete ? "scan-complete" : hasError ? "scan-failed" : "scan-running"}`} data-testid="workflow-scan" data-scan-status={hasError ? "failed" : status}>
      <SectionHeader icon={ShieldCheck} title={title} subtitle={subtitle} />
      <div className={`scan-progress-bar phase-${status}${isComplete ? " complete" : ""}${hasError ? " failed" : ""}`} role="progressbar" aria-label={t("uninstall.scan.progress_label")} aria-valuemin={0} aria-valuemax={100} aria-valuenow={progressValue}><span /></div>
      {coverage.length > 0 && (
        <section className="trace-coverage card-surface" data-testid="deep-analysis-coverage" aria-label={t("traces.coverage.title")}>
          <strong>{t("traces.coverage.title")}</strong>
          <div>{coverage.map((entry) => (
            <span className={`trace-coverage-item ${entry.status}`} key={entry.area}>
              {entry.status === "complete" ? <CheckCircle2 size={13} /> : <TriangleAlert size={13} />}
              <b>{scanAreaLabel(entry.area)}</b>
              <small>{entry.status === "complete" ? t("traces.coverage.items", { value0: entry.item_count }) : scanStatusLabel(entry.status)}</small>
            </span>
          ))}</div>
        </section>
      )}
      {error && <div className="uninstall-error" role="alert"><TriangleAlert size={16} /><div><strong>{t("app.message_101")}</strong><span>{error}</span></div></div>}
      <div className="scan-scroll-content">
        <div className="scan-main">
          <ScanRadarCard isComplete={isComplete} active={scanActive} failed={hasError} count={radarCount} caption={radarCaption} areaText={areaText} sizeText={sizeText} />
          <div className="scan-locations">
            <h3>{t("uninstall.scan.workflow_title")} <span>{hasError ? t("app.message_108") : isComplete ? t("app.message_131") : scanActive ? t("app.message_132") : t("uninstall.scan.in_progress")}</span></h3>
            <div data-testid="workflow-uninstaller-row" data-state={error ? "failed" : uninstallerComplete ? "done" : "active"} className={`uninstaller-row ${error ? "failed" : uninstallerComplete ? "done" : "active"}`}>
              <Package size={20} />
              <div><strong>{uninstallerLabel}</strong><span>{program.name}</span><small>{skipUninstaller ? t("uninstall.scan.deep_analysis_hint") : t("uninstall.scan.uninstaller_hint")}</small></div>
              <em>{error ? t("app.message_108") : uninstallerComplete ? (skipUninstaller ? t("uninstall.scan.uninstaller_skipped") : t("app.message_133")) : t("uninstall.scan.running")}</em>
              <b>{error ? "!" : uninstallerComplete ? <Check size={14} /> : <Loader2 size={14} className="spinning" />}</b>
            </div>
            {domains.map(({ category, icon, title: domainTitle, path, hint }) => {
              const summary = summaries.find((item) => item.category === category);
              const state = isComplete ? "done" : scanActive ? "active" : "waiting";
              return (
                <ScanDomainRow
                  key={category}
                  icon={icon}
                  title={domainTitle}
                  path={path}
                  hint={hint}
                  state={state}
                  statusText={isComplete ? t("app.message_133") : scanActive ? t("app.message_134") : t("uninstall.scan.waiting")}
                  badgeText={isComplete ? t("app.message_135", { value0: summary?.count ?? 0 }) : scanActive ? t("app.message_136") : "—"}
                />
              );
            })}
          </div>
        </div>
        <ScanLogPanel logs={logs} isComplete={isComplete} failed={hasError} doneText={t("app.message_149")} runningText={t("app.message_150")} failedText={t("app.message_108")} />
      </div>
      <div className="page-footnote">
        <Info size={15} />
        <span>{footerNote}</span>
        {error ? <button onClick={onExit}>{t("uninstall.action.back_to_apps")}</button> : !isComplete ? <button className="scan-cancel-button" disabled={cancelling} onClick={onCancel}>{cancelling ? <Loader2 size={13} className="spinning" /> : <X size={13} />}{cancelling ? t("uninstall.action.cancelling") : t("uninstall.action.cancel_workflow")}</button> : <button data-testid="workflow-scan-next" className="workflow-next-button" onClick={onContinue}>{traces.length > 0 ? t("uninstall.action.review_residues") : t("uninstall.action.view_result")} <ChevronDown size={13} /></button>}
      </div>
    </div>
  );
}

function BatchUninstallModal({
  selectedPrograms,
  items,
  active,
  paused,
  error,
  onStart,
  onPause,
  onResume,
  onCancel,
  onReviewResidues,
  onOpenBackups,
  onClose,
}: {
  selectedPrograms: InstalledProgram[];
  items: BatchUninstallItem[];
  active: boolean;
  paused: boolean;
  error: string | null;
  onStart: () => void;
  onPause: () => void;
  onResume: () => void;
  onCancel: () => void;
  onReviewResidues: (item: BatchUninstallItem) => void;
  onOpenBackups: () => void;
  onClose: () => void;
}) {
  const [expandedIds, setExpandedIds] = useState<Set<string>>(new Set());
  const started = items.length > 0;
  const runnableCount = selectedPrograms.filter((program) => hasUsableUninstallCommand(program)).length;
  const brokenCount = selectedPrograms.length - runnableCount;
  const running = items.filter((item) => item.status === "planning" || item.status === "running" || item.status === "cleaning").length;
  const queued = items.filter((item) => item.status === "queued").length;
  const completed = items.filter((item) => item.status === "completed").length;
  const failed = items.filter((item) => item.status === "failed").length;
  const cancelled = items.filter((item) => item.status === "cancelled").length;
  const finished = started && !active && !paused;
  const uninstalledBytes = items
    .filter((item) => item.status === "completed")
    .reduce((sum, item) => sum + (item.program_bytes ?? 0), 0);
  const freedBytes = items.reduce((sum, item) => sum + item.bytes_freed, 0);
  const totalTracesFound = items.reduce((sum, item) => sum + item.traces_found, 0);
  const totalTracesCleaned = items.reduce((sum, item) => sum + item.traces_cleaned, 0);
  const backupSessionCount = new Set(items.flatMap((item) => item.backup_session_ids)).size;
  const statusLabel = {
    queued: t("app.message_154"),
    planning: t("app.message_155"),
    running: t("app.message_156"),
    cleaning: t("apps.batch.status_cleaning"),
    completed: t("app.message_133"),
    failed: t("app.message_108"),
    cancelled: t("app.message_159"),
  } as const;
  const toggleExpanded = (programId: string) => {
    setExpandedIds((current) => {
      const next = new Set(current);
      if (next.has(programId)) next.delete(programId);
      else next.add(programId);
      return next;
    });
  };

  return <div className="modal-backdrop" onMouseDown={onClose}>
    <section className="batch-uninstall-modal" onMouseDown={(event) => event.stopPropagation()}>
      <header>
        <div><span className="batch-modal-mark"><ListChecks size={20} /></span><span><h2>{t("app.message_160")}</h2><p>{started ? t("app.message_161") : t("app.message_162")}</p></span></div>
        <button aria-label={t("app.message_163")} onClick={onClose}><X size={17} /></button>
      </header>
      {!started ? <div className="batch-preview">
        <div className="batch-warning"><TriangleAlert size={17} /><span>{t("app.message_164")}</span></div>
        {brokenCount > 0 && <div className="batch-error"><TriangleAlert size={15} /><span>{runnableCount === 0 ? t("apps.batch.none_runnable") : t("apps.batch.broken_notice", { value0: brokenCount })}</span></div>}
        {!isTauriRuntime() && <div className="force-error"><TriangleAlert size={15} /><span>{t("app.message_165")}</span></div>}
        <div className="batch-preview-list">
          <h3>{t("app.message_166")} <small>{selectedPrograms.length}  {t("app.message_167")}</small></h3>
          {selectedPrograms.map((program) => {
            const broken = !hasUsableUninstallCommand(program);
            return (
              <div key={program.id} className={broken ? "batch-preview-item-broken" : undefined}>
                <span className="batch-preview-icon"><Package size={14} /></span>
                <span><strong>{program.name}</strong><small>{program.publisher ?? t("app.message_016")} · {program.install_location ?? t("app.message_169")}</small></span>
                {broken && <span className="batch-broken-badge"><TriangleAlert size={12} />{t("apps.batch.broken_badge")}</span>}
              </div>
            );
          })}
        </div>
      </div> : <div className="batch-body">
        <div className="batch-summary">
          <div><strong>{items.length}</strong><small>{t("app.message_170")}</small></div>
          <div><strong className="amber">{running}</strong><small>{t("apps.batch.summary_running")}</small></div>
          <div><strong className="green">{completed}</strong><small>{t("app.message_133")}</small></div>
          <div><strong className="orange">{failed}</strong><small>{t("app.message_108")}</small></div>
          <div><strong className="muted">{queued + cancelled}</strong><small>{t("app.message_173")}</small></div>
        </div>
        {finished && (
          <>
            <div className="batch-outcome-banner" data-testid="batch-outcome-summary">
              <div className="batch-outcome-card">
                <span>{t("apps.batch.summary_uninstalled_size")}</span>
                <strong>{formatBytes(uninstalledBytes)}</strong>
                <small>{t("apps.batch.summary_apps_done", { value0: completed, value1: items.length })}</small>
              </div>
              <div className="batch-outcome-card">
                <span>{t("apps.batch.summary_freed_space")}</span>
                <strong>{formatBytes(freedBytes)}</strong>
                <small>{t("app.message_211")}</small>
              </div>
              <div className="batch-outcome-card">
                <span>{t("apps.batch.summary_residues")}</span>
                <strong>{t("apps.batch.summary_residues_value", { value0: totalTracesFound, value1: totalTracesCleaned })}</strong>
                <small>{t("apps.batch.toggle_residues", { value0: Math.max(0, totalTracesFound - totalTracesCleaned) })}</small>
              </div>
            </div>
            <div className="batch-backup-notice" data-testid="batch-backup-notice">
              <ShieldCheck size={17} />
              <span>
                {backupSessionCount > 0
                  ? t("apps.batch.backup_notice_with_count", { value0: backupSessionCount })
                  : t("apps.batch.backup_notice_general")}
              </span>
              <button type="button" data-testid="batch-open-backups" onClick={onOpenBackups}>
                {t("apps.batch.open_backups")}
              </button>
            </div>
          </>
        )}
        {error && <div className="batch-error"><TriangleAlert size={15} /><span>{error}</span></div>}
        <div className="batch-list">{items.map((item) => {
          const expanded = expandedIds.has(item.program.id);
          const showMessage = Boolean(item.message && item.message !== item.error);
          const hasReviewableTraces = item.traces.length > 0;
          return (
            <div className="batch-row-wrap" key={item.program.id}>
              <div className="batch-row">
                <span className={`batch-status ${item.status}`}>{statusLabel[item.status]}</span>
                <span>
                  <strong>{item.program.name}</strong>
                  {showMessage && <small>{item.message}</small>}
                  {!item.error && !showMessage && <small>{t("app.message_174")}</small>}
                  {item.error && <em>{item.error}</em>}
                </span>
                {hasReviewableTraces ? (
                  <div className="batch-row-actions">
                    <button type="button" className="batch-residue-link" onClick={() => toggleExpanded(item.program.id)}>
                      {expanded ? t("apps.batch.hide_residues") : t("apps.batch.toggle_residues", { value0: item.traces.length })}
                    </button>
                    {!active && (
                      <button type="button" className="batch-residue-link primary" onClick={() => onReviewResidues(item)}>
                        {t("apps.batch.review_residues")}
                      </button>
                    )}
                  </div>
                ) : (
                  <b>{item.traces_cleaned > 0 ? t("apps.batch.item_auto_cleaned_all", { value0: item.traces_cleaned }) : item.traces_found > 0 ? t("app.message_175", { value0: item.traces_found }) : item.status === "completed" ? t("app.message_176") : ""}</b>
                )}
              </div>
              {expanded && hasReviewableTraces && (
                <div className="batch-row-traces">
                  {item.traces.map((trace) => (
                    <div className="batch-row-trace-item" key={trace.id}>
                      <span>
                        <strong>{trace.description || formatTraceType(trace.trace_type)}</strong>
                        <small>{trace.path}</small>
                      </span>
                      <b>{formatBytes(trace.size)}</b>
                    </div>
                  ))}
                </div>
              )}
            </div>
          );
        })}</div>
      </div>}
      <footer>
        <span>{started ? (active ? (paused ? t("app.message_177") : t("app.message_178")) : t("app.message_179")) : t("app.message_180")}</span>
        <button className="secondary-button" onClick={onClose}>{active ? t("app.message_181") : t("app.message_031")}</button>
        {!started ? <button className="primary-button" disabled={!isTauriRuntime() || runnableCount === 0} onClick={onStart}><Play size={14} fill="currentColor" />{t("app.message_183")}</button> : active && !paused ? <><button className="secondary-button" onClick={onPause}><Pause size={14} />{t("app.message_184")}</button><button className="danger-button" onClick={onCancel}>{t("app.message_185")}</button></> : active && paused ? <><button className="secondary-button" onClick={onCancel}>{t("app.message_186")}</button><button className="primary-button" onClick={onResume}><Play size={14} fill="currentColor" />{t("app.message_187")}</button></> : paused && queued > 0 ? <button className="primary-button" onClick={onResume}><Play size={14} fill="currentColor" />{t("app.message_188")}</button> : null}
      </footer>
    </section>
  </div>;
}

function ForceUninstallModal({
  initialPath,
  plan,
  result,
  loading,
  error,
  candidates,
  candidatesLoading,
  contextMenuEnabled,
  contextMenuLoading,
  hunterLoading,
  onPlan,
  onSearchCandidates,
  onClean,
  onReset,
  onContextMenu,
  onHunter,
  onClose,
}: {
  initialPath: string;
  plan: import("./types").ForceUninstallPlan | null;
  result: import("./types").ForceUninstallResult | null;
  loading: boolean;
  error: string | null;
  candidates: import("./types").ForceUninstallCandidate[];
  candidatesLoading: boolean;
  contextMenuEnabled: boolean;
  contextMenuLoading: boolean;
  hunterLoading: boolean;
  onPlan: (path: string, name?: string) => Promise<import("./types").ForceUninstallPlan | null>;
  onSearchCandidates: (query: string) => Promise<import("./types").ForceUninstallCandidate[]>;
  onClean: (traceIds: string[]) => Promise<import("./types").ForceUninstallResult | null>;
  onReset: () => void;
  onContextMenu: (enabled: boolean) => Promise<void>;
  onHunter: () => Promise<string | null>;
  onClose: () => void;
}) {
  const [path, setPath] = useState(initialPath === "—" ? "" : initialPath);
  const [name, setName] = useState("");
  const [query, setQuery] = useState("");
  const [candidateHint, setCandidateHint] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [dragActive, setDragActive] = useState(false);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void getCurrentWindow().onDragDropEvent(({ payload }) => {
      if (payload.type === "enter" || payload.type === "over") {
        setDragActive(true);
      } else if (payload.type === "leave") {
        setDragActive(false);
      } else if (payload.type === "drop") {
        setDragActive(false);
        const droppedPath = payload.paths[0];
        if (!droppedPath) return;
        setPath(droppedPath);
        setName("");
        setSelectedIds(new Set());
        onReset();
      }
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    }).catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [onReset]);

  // 名称搜索是主入口：输入部分名称即可找到候选，选中后自动生成卸载计划。
  // 输入做 300ms 防抖，避免每个按键都触发后端清单查询。
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const trimmed = query.trim();
    if (!trimmed) {
      onSearchCandidates("");
      return;
    }
    const timer = window.setTimeout(() => {
      void onSearchCandidates(trimmed);
    }, 300);
    return () => window.clearTimeout(timer);
  }, [query, onSearchCandidates]);

  const updatePath = (value: string) => {
    setPath(value);
    setSelectedIds(new Set());
    onReset();
  };

  const updateName = (value: string) => {
    setName(value);
    setSelectedIds(new Set());
    onReset();
  };

  const updateQuery = (value: string) => {
    setQuery(value);
    setCandidateHint(null);
  };

  const selectCandidate = async (candidate: import("./types").ForceUninstallCandidate) => {
    if (!candidate.install_location) {
      // 失效或没有安装目录的程序无法按目录强制卸载；引导走应用列表的按名称分析路径。
      setCandidateHint(t("force.modal.candidate_hint_broken", { value0: candidate.name }));
      return;
    }
    setCandidateHint(null);
    setPath(candidate.install_location);
    setName(candidate.name);
    setSelectedIds(new Set());
    onReset();
    if (!isTauriRuntime()) return;
    const next = await onPlan(candidate.install_location, candidate.name);
    if (next) setSelectedIds(new Set(next.default_selected_ids));
  };

  const submitPlan = async () => {
    if (!isTauriRuntime()) return;
    const next = await onPlan(path, name);
    if (next) setSelectedIds(new Set(next.default_selected_ids));
  };

  const toggleTrace = (id: string) => {
    setSelectedIds((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id); else next.add(id);
      return next;
    });
  };

  const submitCleanup = () => {
    if (selectedIds.size === 0 || loading) return;
    void onClean([...selectedIds]);
  };

  const submitHunter = async () => {
    const target = await onHunter();
    if (!target) return;
    updatePath(target);
  };

  return <div className="modal-backdrop" onMouseDown={onClose}>
    <section className="force-uninstall-modal" onMouseDown={(event) => event.stopPropagation()}>
      <header>
        <div><span className="force-modal-mark"><Wrench size={19} /></span><span><h2>{t("app.message_189")}</h2><p>{t("app.message_190")}</p></span></div>
        <button aria-label={t("app.message_191")} onClick={onClose}><X size={17} /></button>
      </header>
      {!plan && !result ? <>
        <div className="force-form">
          <div className="force-warning"><TriangleAlert size={17} /><span>{t("app.message_192")}</span></div>
          <label>{t("force.modal.search_label")}<input data-testid="force-name-search" value={query} onChange={(event) => updateQuery(event.target.value)} placeholder={t("force.modal.search_placeholder")} /></label>
          {candidatesLoading && <p className="force-entry-help"><Loader2 size={13} className="spinning" />{t("force.modal.searching")}</p>}
          {!candidatesLoading && query.trim().length > 0 && candidates.length === 0 && <p className="force-entry-help">{t("force.modal.no_candidates")}</p>}
          {candidates.length > 0 && <ul className="force-candidates" data-testid="force-candidates">
            {candidates.map((candidate) => (
              <li key={candidate.program_id}>
                <button type="button" data-testid="force-candidate" data-program-name={candidate.name} onClick={() => void selectCandidate(candidate)}>
                  <strong>{candidate.name}</strong>
                  <small>{candidate.publisher ?? t("app.message_016")}</small>
                  {candidate.is_broken_installation && <em><TriangleAlert size={12} />{t("force.modal.candidate_broken")}</em>}
                </button>
              </li>
            ))}
          </ul>}
          {candidateHint && <p className="force-entry-help" role="alert"><TriangleAlert size={13} /> {candidateHint}</p>}
          <details className="force-advanced">
            <summary>{t("force.modal.advanced_summary")}</summary>
            <div className={`force-drop-zone ${dragActive ? "active" : ""}`}><FolderOpen size={19} /><span><strong>{dragActive ? t("app.message_193") : t("app.message_194")}</strong><small>{t("app.message_195")}</small></span></div>
            <label>{t("app.message_196")}<input value={path} onChange={(event) => updatePath(event.target.value)} placeholder={t("app.message_197")} /></label>
            <label>{t("app.message_198")}<input value={name} onChange={(event) => updateName(event.target.value)} placeholder={t("app.message_199")} /></label>
            <div className="force-entry-actions"><button type="button" className="secondary-button compact-button" disabled={loading || hunterLoading} onClick={() => void submitHunter}>{hunterLoading ? <Loader2 size={13} className="spinning" /> : <Search size={13} />}{hunterLoading ? t("app.message_200") : t("app.message_201")}</button><button type="button" className={`secondary-button compact-button ${contextMenuEnabled ? "enabled" : ""}`} disabled={contextMenuLoading} onClick={() => void onContextMenu(!contextMenuEnabled)}>{contextMenuLoading ? <Loader2 size={13} className="spinning" /> : <ShieldCheck size={13} />}{contextMenuEnabled ? t("app.message_202") : t("app.message_203")}</button></div>
            <p className="force-entry-help">{t("app.message_204")}</p>
          </details>
          {error && <div className="force-error" role="alert"><TriangleAlert size={15} />{error}</div>}
        </div>
        <footer><span>{t("app.message_205")}</span><button className="primary-button" disabled={loading || path.trim().length === 0 || !isTauriRuntime()} onClick={() => void submitPlan()}>{loading ? <Loader2 size={14} className="spinning" /> : <Search size={14} />}{t("app.message_206")}</button></footer>
      </> : result ? <>
        <div className={`force-result ${result.success ? "success" : "partial"}`}><span>{result.success ? <Check size={25} /> : <TriangleAlert size={25} />}</span><h2>{result.success ? t("app.message_207") : t("app.message_208")}</h2><p>{result.message}</p><div><strong>{result.traces_cleaned}</strong><small>{t("app.message_209")}</small><strong>{result.failed_count}</strong><small>{t("app.message_108")}</small><strong>{formatBytes(result.bytes_freed)}</strong><small>{t("app.message_211")}</small></div></div>
        {result.outcomes.some((outcome) => !outcome.success) && <div className="force-failed-list">{result.outcomes.filter((outcome) => !outcome.success).map((outcome) => <p key={outcome.trace_id}><TriangleAlert size={13} />{outcome.path}<small>{outcome.error ?? t("app.message_212")}</small></p>)}</div>}
        <footer><span>{t("app.message_213")}</span><button className="primary-button" onClick={onClose}>{t("app.message_031")}</button></footer>
      </> : <>
        <div className="force-plan-body">
          <div className="force-target-summary"><strong>{plan?.target.name}</strong><span>{plan?.target.resolved_path}</span><em>{plan?.target.kind === "shortcut" ? t("app.message_215") : plan?.target.kind === "executable" ? t("app.message_216") : t("app.message_217")}</em></div>
          {plan?.warnings.map((warning) => <p className="force-warning-line" key={warning}><Info size={13} />{warning}</p>)}
          <div className="force-trace-list"><h3>{t("app.message_218")} <small>{plan?.traces.length ?? 0}  {t("app.message_219")}</small></h3>{plan?.traces.map((trace) => <label className="force-trace-row" key={trace.id}><input type="checkbox" checked={selectedIds.has(trace.id)} onChange={() => toggleTrace(trace.id)} /><span className={`force-confidence ${trace.confidence}`}>{trace.confidence === "high" ? t("app.message_220") : trace.confidence === "medium" ? t("app.message_221") : t("app.message_082")}</span><span><strong>{trace.description || formatTraceType(trace.trace_type)}</strong><small>{trace.path}</small></span><b>{formatBytes(trace.size)}</b></label>)}</div>
          {error && <div className="force-error" role="alert"><TriangleAlert size={15} />{error}</div>}
        </div>
        <footer><button className="secondary-button" onClick={onClose}>{t("app.message_089")}</button><span className="force-selection-count">{t("app.message_224")} {selectedIds.size}  {t("app.message_167")}</span><button className="danger-button" disabled={loading || selectedIds.size === 0} onClick={submitCleanup}>{loading ? <Loader2 size={14} className="spinning" /> : <Trash2 size={14} />}{t("app.message_226")}</button></footer>
      </>}
    </section>
  </div>;
}

// 复核阶段的域筛选与行渲染：卸载向导与深度分析共用，避免两套筛选/行结构漂移。
type ReviewDomain = "all" | "files" | "user_data" | "registry" | "system";

function reviewDomainLabel(domain: Exclude<ReviewDomain, "all">): string {
  return domain === "files"
    ? t("app.message_115")
    : domain === "user_data"
      ? t("app.message_023")
      : domain === "registry"
        ? t("app.message_024")
        : t("app.message_025");
}

const reviewDomains: ReviewDomain[] = ["all", "files", "user_data", "registry", "system"];

function ReviewFilterBar({
  traces,
  active,
  disabled,
  onChange,
  onSelectRecommended,
  onClear,
}: {
  traces: Trace[];
  active: ReviewDomain;
  disabled: boolean;
  onChange: (domain: ReviewDomain) => void;
  onSelectRecommended: () => void;
  onClear: () => void;
}) {
  return (
    <div className="review-filter-bar">
      <div className="review-tabs" role="tablist">
        {reviewDomains.map((domain) => {
          const count = domain === "all"
            ? traces.length
            : traces.filter((trace) => traceCategory(trace) === domain).length;
          return (
            <button
              key={domain}
              type="button"
              role="tab"
              aria-selected={active === domain}
              className={active === domain ? "active" : ""}
              disabled={disabled}
              onClick={() => onChange(domain)}
            >
              {domain === "all" ? t("uninstall.review.domain.all") : reviewDomainLabel(domain)}
              <span>{count}</span>
            </button>
          );
        })}
      </div>
      <div className="review-bulk-actions">
        <button type="button" className="link-button" disabled={disabled} onClick={onSelectRecommended}>
          <Check size={14} />{t("uninstall.review.select_recommended")}
        </button>
        <span className="review-bulk-divider" />
        <button type="button" className="link-button muted" disabled={disabled} onClick={onClear}>
          {t("uninstall.review.clear")}
        </button>
      </div>
    </div>
  );
}

function TraceReviewRow({ trace, selected, onToggle }: { trace: Trace; selected: boolean; onToggle: (id: string) => void }) {
  const domain = traceCategory(trace);
  return (
    <label className={`trace-row${trace.is_critical ? " protected" : ""}${selected ? " selected" : ""}`}>
      <input type="checkbox" checked={selected} disabled={trace.is_critical} onChange={() => onToggle(trace.id)} />
      <span className="fake-check"><Check size={12} /></span>
      <TraceIcon type={trace.trace_type} />
      <span className={`trace-domain ${domain}`}>{reviewDomainLabel(domain)}</span>
      <span className="trace-name">
        <strong>{trace.description ?? t("app.message_249")}</strong>
        <small>{trace.path}</small>
      </span>
      <span className="trace-size">{formatBytes(trace.size)}</span>
      {trace.is_critical
        ? <span className="confidence low" title={traceConfidenceReason(trace)}>{t("traces.confidence.protected_score", { value0: traceConfidenceScore(trace) })}</span>
        : <ConfidenceBadge trace={trace} />}
    </label>
  );
}

function TraceReviewTable({ traces, selectedIds, onToggle }: { traces: Trace[]; selectedIds: Set<string>; onToggle: (id: string) => void }) {
  return (
    <div className="trace-table card-surface">
      {traces.length === 0
        ? <p className="trace-empty">{t("uninstall.review.empty_filter")}</p>
        : traces.map((trace) => (
          <TraceReviewRow key={trace.id} trace={trace} selected={selectedIds.has(trace.id)} onToggle={onToggle} />
        ))}
    </div>
  );
}

function ReviewStage(props: {
  traces: Trace[]; selectedIds: Set<string>; onToggle: (id: string) => void; onCancel: () => void; onClean: () => void;
  allowCancel: boolean; cleanupPending: boolean; error: string | null; onSkip: () => void; onRescan: () => void; confirmOpen: boolean; onConfirmClose: () => void; onConfirm: () => void;
  onSelectRecommended: () => void; onClearSelection: () => void;
}) {
  const [domain, setDomain] = useState<ReviewDomain>("all");
  const visibleTraces = domain === "all"
    ? props.traces
    : props.traces.filter((trace) => traceCategory(trace) === domain);
  const totalSize = props.traces.reduce((sum, trace) => sum + (trace.size ?? 0), 0);
  const selectedSize = props.traces
    .filter((trace) => props.selectedIds.has(trace.id))
    .reduce((sum, trace) => sum + (trace.size ?? 0), 0);
  const uncertainSelectedCount = props.traces.filter((trace) => props.selectedIds.has(trace.id) && trace.confidence !== "high").length;
  const hasSelection = props.selectedIds.size > 0;
  return (
    <div className={`page review-page${props.cleanupPending ? " is-cleaning" : ""}`} data-testid="workflow-review" aria-busy={props.cleanupPending}>
      <SectionHeader
        icon={ShieldCheck}
        title={t("app.message_227")}
        subtitle={t("app.message_228", { value0: props.traces.length, value1: formatBytes(totalSize), value2: props.selectedIds.size })}
        action={props.allowCancel ? (
          <div className="review-header-actions">
            <button className="link-button" disabled={props.cleanupPending} onClick={props.onRescan}>
              <RotateCcw size={14} />{t("app.message_229")}
            </button>
          </div>
        ) : undefined}
      />
      {/* 顶部一次性说明默认勾选策略；0 残留时明确标注复核已跳过，不再伪装成绿色完成态。 */}
      <div className="review-banner">
        <TriangleAlert size={16} />
        <span>{props.traces.length > 0 ? t("uninstall.review.banner", { value0: props.traces.length }) : t("uninstall.review.skipped_note")}</span>
      </div>
      {props.cleanupPending && <div className="review-cleaning-banner" data-testid="workflow-review-cleaning"><Loader2 size={17} className="spinning" /><div><strong>{t("uninstall.review.cleaning")}</strong><span>{t("uninstall.review.cleaning_hint")}</span></div></div>}
      {props.error && <div className="uninstall-error" role="alert"><TriangleAlert size={16} /><div><strong>{t("app.message_101")}</strong><span>{props.error}</span></div></div>}
      <ReviewFilterBar
        traces={props.traces}
        active={domain}
        disabled={props.cleanupPending}
        onChange={setDomain}
        onSelectRecommended={props.onSelectRecommended}
        onClear={props.onClearSelection}
      />
      <TraceReviewTable traces={visibleTraces} selectedIds={props.selectedIds} onToggle={props.onToggle} />
      <div className="review-footer">
        <span>{t("uninstall.review.footer", { value0: props.selectedIds.size, value1: props.traces.length, value2: formatBytes(selectedSize) })}</span>
        <div>
          <button data-testid="workflow-skip-cleanup" className="secondary-button" disabled={props.cleanupPending} onClick={props.onSkip}>{t("app.message_238")}</button>
          {(props.allowCancel || Boolean(props.error)) && (
            <button data-testid="workflow-exit-review" className="secondary-button" disabled={props.cleanupPending} onClick={props.onCancel}>
              {props.error ? t("uninstall.action.back_to_apps") : t("app.message_239")}
            </button>
          )}
          <button data-testid="workflow-clean" className={hasSelection ? "primary-button" : "secondary-button"} disabled={props.cleanupPending || !hasSelection} onClick={props.onClean}>
            {props.cleanupPending ? <Loader2 size={16} className="spinning" /> : <Trash2 size={16} />}
            {props.cleanupPending
              ? t("uninstall.review.cleaning_short")
              : hasSelection
                ? t("uninstall.review.clean_button", { value0: props.selectedIds.size })
                : t("app.message_240")}
          </button>
        </div>
      </div>
      {props.confirmOpen && <div className="modal-backdrop"><div className="safety-modal"><span className="modal-icon"><TriangleAlert size={24} /></span><h2>{t("app.message_241")}</h2><p>{t("uninstall.cleanup.confirm", { value0: props.selectedIds.size, value1: uncertainSelectedCount })}</p><div><button className="secondary-button" onClick={props.onConfirmClose}>{t("app.message_089")}</button><button data-testid="workflow-confirm-clean" className="danger-button" onClick={props.onConfirm}>{t("app.message_245")}</button></div></div></div>}
    </div>
  );
}

function TraceIcon({ type }: { type: Trace["trace_type"] }) {
  const Icon = type === "registry_key" || type === "registry_value" ? Database : type === "shortcut" ? FileCode2 : type === "scheduled_task" || type === "service" || type === "driver" ? ShieldCheck : Folder;
  return <span className="trace-icon"><Icon size={15} /></span>;
}

function ConfidenceBadge({ trace }: { trace: Trace }) {
  const label = trace.confidence === "high" ? t("app.message_251") : trace.confidence === "medium" ? t("app.message_252") : t("app.message_253");
  return <span className={`confidence ${trace.confidence}`} title={traceConfidenceReason(trace)}>{t("traces.confidence.score", { value0: label, value1: traceConfidenceScore(trace) })}</span>;
}

function traceConfidenceScore(trace: Trace): number {
  if (typeof trace.confidence_score === "number") return trace.confidence_score;
  return trace.confidence === "high" ? 90 : trace.confidence === "medium" ? 60 : 25;
}

function traceConfidenceReason(trace: Trace): string {
  return t(`traces.reason.${trace.confidence_reason ?? "unknown"}`);
}

function CompleteStage({ program, results, traces: visibleTraces, job, logs, onDone }: { program: UiProgram; results: CleanResult[]; traces: Trace[]; job: UninstallJob | null; logs: string[]; onDone: () => void }) {
  const [reportOpen, setReportOpen] = useState(false);
  const traces = job?.snapshot.traces ?? visibleTraces;
  const selectedIds = new Set(job?.snapshot.selected_trace_ids ?? results.filter((result) => result.success).map((result) => result.trace_id));
  const outcome = job?.outcome;
  const removed = outcome?.traces_cleaned ?? results.filter((result) => result.success).length;
  const found = outcome?.traces_found ?? traces.length;
  const freed = outcome?.bytes_freed ?? results.reduce((sum, result) => sum + result.bytes_freed, 0);
  const skipped = Math.max(0, found - removed);
  const summaries = summarizeTraces(traces);
  const eventLogs = logs.length > 0 ? logs : job?.events.map((event) => formatUninstallEventLog(event)) ?? [];
  const reportLogs = eventLogs.length > 0 ? eventLogs : [t("app.message_254")];
  const skippedReview = found === 0;
  return (
    <div className="page complete-page" data-testid="workflow-complete">
      <SectionHeader icon={Check} title={t("app.message_096")} subtitle={t("app.message_256")} />
      <div className="success-heading">
        <span><Check size={36} /></span>
        <div>
          <h2>{program.name}  {t("app.message_257")}</h2>
          <p>{skippedReview ? t("uninstall.complete.skipped_note") : t("app.message_258")}</p>
        </div>
      </div>
      <div className="summary-grid card-surface">
        <div><span>{t("app.message_259")}</span><strong className="blue">{found}  {t("app.message_167")}</strong></div>
        <div><span>{t("app.message_261")}</span><strong className="green">{removed}  {t("app.message_167")}</strong></div>
        <div><span>{t("app.message_263")}</span><strong className="orange">{skipped}  {t("app.message_167")}</strong></div>
        <div><span>{t("app.message_211")}</span><strong className="green">{formatBytes(freed)}</strong></div>
      </div>
      <div className="report-panel card-surface">
        <div className="panel-title"><span><FileText size={14} />{t("app.message_266")}</span><button onClick={() => setReportOpen(true)}>{t("app.message_267")}</button></div>
        <div className="report-category-grid">
          {summaries.filter((summary) => summary.count > 0).map((summary) => (
            <div key={summary.category}>
              <span>{summary.category === "files" ? t("app.message_022") : summary.category === "user_data" ? t("app.message_023") : summary.category === "registry" ? t("app.message_024") : t("app.message_025")}</span>
              <strong>{summary.count}  {t("app.message_167")}</strong>
              <small>{formatBytes(summary.bytes)}</small>
            </div>
          ))}
          {summaries.every((summary) => summary.count === 0) && <div className="report-empty">{t("app.message_273")}</div>}
        </div>
        <div className="log-content report-log">{reportLogs.slice(-8).map((log, index) => <div key={`${log}-${index}`}>{log}</div>)}</div>
      </div>
      <div className="complete-actions">
        <button className="secondary-button" onClick={() => setReportOpen(true)}><FileText size={16} />{t("app.message_274")}</button>
        <button data-testid="workflow-done" className="primary-button" onClick={onDone}><Check size={16} />{t("app.message_106")}</button>
      </div>
      {reportOpen && <UninstallReportModal program={program} traces={traces} selectedIds={selectedIds} summaries={summaries} logs={reportLogs} onClose={() => setReportOpen(false)} />}
    </div>
  );
}

function AnalysisWorkflowFrame({
  stage,
  program,
  canClose,
  onClose,
  children,
}: {
  stage: AnalysisWorkflowStage;
  program: UiProgram;
  canClose: boolean;
  onClose: () => void;
  children: React.ReactNode;
}) {
  const currentIndex = analysisWorkflowSteps.indexOf(stage);
  const stepLabels: Record<AnalysisWorkflowStage, string> = {
    "analysis-scan": t("analysis.workflow.stage.scan"),
    "analysis-review": t("analysis.workflow.stage.review"),
    "analysis-complete": t("analysis.workflow.stage.complete"),
  };

  return (
    <div className="page uninstall-workflow analysis-workflow" data-testid="analysis-workflow" data-workflow-stage={stage}>
      <header className="workflow-header">
        <div className="workflow-heading">
          <span><Search size={18} /></span>
          <div>
            <h1>{t("analysis.workflow.title")}</h1>
            <p>{t("analysis.workflow.program", { value0: program.name })}</p>
          </div>
          <strong>{t("uninstall.workflow.position", { value0: currentIndex + 1, value1: analysisWorkflowSteps.length })}</strong>
          <button type="button" data-testid="workflow-close" className="workflow-close-button" aria-label={t("uninstall.action.close_wizard")} disabled={!canClose} onClick={onClose}><X size={16} /></button>
        </div>
        <ol className="workflow-steps" aria-label={t("analysis.workflow.progress_label")}>
          {analysisWorkflowSteps.map((step, index) => {
            const state = index < currentIndex ? "done" : index === currentIndex ? "current" : "pending";
            return (
              <li key={step} className={state} aria-current={state === "current" ? "step" : undefined}>
                <span>{state === "done" ? <Check size={12} /> : index + 1}</span>
                <strong>{stepLabels[step]}</strong>
              </li>
            );
          })}
        </ol>
      </header>
      <section className="workflow-stage-panel">{children}</section>
    </div>
  );
}

function AnalysisScanStage({
  program,
  traces,
  coverage,
  logs,
  status,
  error,
  onExit,
  onContinue,
}: {
  program: UiProgram;
  traces: Trace[];
  coverage: ScanCoverage[];
  logs: string[];
  status: ScanStatus;
  error: string | null;
  onExit: () => void;
  onContinue: () => void;
}) {
  const summaries = summarizeTraces(traces);
  const domains = scanDomainMeta(program);
  const isComplete = status === "complete";
  const progressValue = isComplete ? 100 : status === "scanning" ? 65 : undefined;
  const totalBytes = traces.reduce((sum, trace) => sum + (trace.size ?? 0), 0);
  const areaText = isComplete
    ? `${activeCoverageCount(coverage) || 4} / ${Math.max(coverage.length, 4)}`
    : t("app.message_136");
  const sizeText = isComplete ? formatBytes(totalBytes) : t("app.message_144");

  return (
    <div className={`page scan-page ${isComplete ? "scan-complete" : "scan-running"}`} data-testid="analysis-scan" data-scan-status={status}>
      <SectionHeader
        icon={Search}
        title={isComplete ? t("analysis.scan.complete_title") : t("analysis.scan.running_title", { value0: program.name })}
        subtitle={t("analysis.scan.subtitle")}
      />
      <div className={`scan-progress-bar phase-${status}${isComplete ? " complete" : ""}`} role="progressbar" aria-label={t("analysis.scan.progress_label")} aria-valuemin={0} aria-valuemax={100} aria-valuenow={progressValue}><span /></div>
      {coverage.length > 0 && (
        <section className="trace-coverage card-surface" data-testid="analysis-coverage" aria-label={t("traces.coverage.title")}>
          <strong>{t("traces.coverage.title")}</strong>
          <div>{coverage.map((entry) => (
            <span className={`trace-coverage-item ${entry.status}`} key={entry.area}>
              {entry.status === "complete" ? <CheckCircle2 size={13} /> : <TriangleAlert size={13} />}
              <b>{scanAreaLabel(entry.area)}</b>
              <small>{entry.status === "complete" ? t("traces.coverage.items", { value0: entry.item_count }) : scanStatusLabel(entry.status)}</small>
            </span>
          ))}</div>
        </section>
      )}
      {error && <div className="uninstall-error" role="alert"><TriangleAlert size={16} /><div><strong>{t("analysis.scan.failed_title")}</strong><span>{error}</span></div></div>}
      <div className="scan-scroll-content">
        <div className="scan-main">
          <ScanRadarCard
            isComplete={isComplete}
            active={!isComplete}
            count={isComplete ? traces.length : "…"}
            caption={isComplete ? t("app.message_128") : t("app.message_129")}
            areaText={areaText}
            sizeText={sizeText}
          />
          <div className="scan-locations">
            <h3>{t("analysis.scan.progress_title")} <span>{isComplete ? t("analysis.scan.finished") : t("analysis.scan.inspecting")}</span></h3>
            {domains.map(({ category, icon, title, path, hint }) => {
              const summary = summaries.find((item) => item.category === category);
              return (
                <ScanDomainRow
                  key={category}
                  icon={icon}
                  title={title}
                  path={path}
                  hint={hint}
                  state={isComplete ? "done" : "active"}
                  statusText={isComplete ? t("app.message_133") : t("analysis.scan.inspecting")}
                  badgeText={isComplete ? t("app.message_135", { value0: summary?.count ?? 0 }) : "…"}
                />
              );
            })}
          </div>
        </div>
        <ScanLogPanel
          logs={logs}
          isComplete={isComplete}
          doneText={t("analysis.scan.results_locked")}
          runningText={t("app.message_150")}
        />
      </div>
      <div className="page-footnote">
        <Info size={15} />
        <span>{t("analysis.scan.readonly_notice")}</span>
        {isComplete ? (
          <button data-testid="analysis-review-next" className="workflow-next-button" onClick={onContinue}>
            {t("analysis.action.review_items")} <ChevronDown size={13} />
          </button>
        ) : (
          <button data-testid="analysis-exit" onClick={onExit}>{t("uninstall.action.back_to_apps")}</button>
        )}
      </div>
    </div>
  );
}

function AnalysisReviewStage({
  programName,
  traces,
  selectedIds,
  cleanupPending,
  error,
  onToggle,
  onRescan,
  onExit,
  onSkip,
  onClean,
  confirmOpen,
  onConfirmClose,
  onConfirm,
  onSelectRecommended,
  onClearSelection,
}: {
  programName: string;
  traces: Trace[];
  selectedIds: Set<string>;
  cleanupPending: boolean;
  error: string | null;
  onToggle: (id: string) => void;
  onRescan: () => void;
  onExit: () => void;
  onSkip: () => void;
  onClean: () => void;
  confirmOpen: boolean;
  onConfirmClose: () => void;
  onConfirm: () => void;
  onSelectRecommended: () => void;
  onClearSelection: () => void;
}) {
  const [domain, setDomain] = useState<ReviewDomain>("all");
  const visibleTraces = domain === "all"
    ? traces
    : traces.filter((trace) => traceCategory(trace) === domain);
  const totalSize = traces.reduce((sum, trace) => sum + (trace.size ?? 0), 0);
  const selectedSize = traces
    .filter((trace) => selectedIds.has(trace.id))
    .reduce((sum, trace) => sum + (trace.size ?? 0), 0);
  const uncertainSelectedCount = traces.filter((trace) => selectedIds.has(trace.id) && trace.confidence !== "high").length;
  const hasSelection = selectedIds.size > 0;

  return (
    <div className={`page review-page${cleanupPending ? " is-cleaning" : ""}`} data-testid="analysis-review" aria-busy={cleanupPending}>
      <SectionHeader
        icon={Search}
        title={t("analysis.review.title")}
        subtitle={t("analysis.review.subtitle", {
          value0: programName,
          value1: traces.length,
          value2: formatBytes(totalSize),
          value3: selectedIds.size,
        })}
        action={<div className="review-header-actions">
          <button className="link-button" disabled={cleanupPending} onClick={onExit}>{t("uninstall.action.back_to_apps")}</button>
          <button className="link-button" disabled={cleanupPending} onClick={onRescan}><RotateCcw size={14} />{t("app.message_229")}</button>
        </div>}
      />
      {/* 深度分析是只读诊断：默认不选任何项目，必须在顶部一次性说明这条边界。 */}
      <div className="review-banner">
        <TriangleAlert size={16} />
        <span>{t("analysis.review.banner", { value0: traces.length })}</span>
      </div>
      {cleanupPending && <div className="review-cleaning-banner" data-testid="analysis-cleaning"><Loader2 size={17} className="spinning" /><div><strong>{t("analysis.review.cleaning")}</strong><span>{t("analysis.review.cleaning_hint")}</span></div></div>}
      {error && <div className="uninstall-error" role="alert"><TriangleAlert size={16} /><div><strong>{t("analysis.review.failed_title")}</strong><span>{error}</span></div></div>}
      <ReviewFilterBar
        traces={traces}
        active={domain}
        disabled={cleanupPending}
        onChange={setDomain}
        onSelectRecommended={onSelectRecommended}
        onClear={onClearSelection}
      />
      <TraceReviewTable traces={visibleTraces} selectedIds={selectedIds} onToggle={onToggle} />
      <div className="review-footer">
        <span>{t("uninstall.review.footer", { value0: selectedIds.size, value1: traces.length, value2: formatBytes(selectedSize) })}</span>
        <div>
          <button data-testid="analysis-skip-cleanup" className="secondary-button" disabled={cleanupPending} onClick={onSkip}>{t("analysis.action.skip_cleanup")}</button>
          <button data-testid="analysis-clean" className={hasSelection ? "primary-button" : "secondary-button"} disabled={cleanupPending || !hasSelection} onClick={onClean}>
            {cleanupPending ? <Loader2 size={16} className="spinning" /> : <Trash2 size={16} />}
            {cleanupPending
              ? t("analysis.review.cleaning_short")
              : hasSelection
                ? t("uninstall.review.clean_button", { value0: selectedIds.size })
                : t("analysis.action.cleanup_selected")}
          </button>
        </div>
      </div>
      {confirmOpen && (
        <div className="modal-backdrop">
          <div className="safety-modal">
            <span className="modal-icon"><TriangleAlert size={24} /></span>
            <h2>{t("analysis.confirm.title")}</h2>
            <p>{t("analysis.confirm.detail", { value0: selectedIds.size, value1: uncertainSelectedCount })}</p>
            <div>
              <button className="secondary-button" onClick={onConfirmClose}>{t("app.message_089")}</button>
              <button data-testid="analysis-confirm-clean" className="danger-button" onClick={onConfirm}>{t("analysis.confirm.submit")}</button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function AnalysisCompleteStage({
  programName,
  results,
  traces,
  logs,
  doneLabel,
  onDone,
}: {
  programName: string;
  results: CleanResult[];
  traces: Trace[];
  logs: string[];
  doneLabel?: string;
  onDone: () => void;
}) {
  const succeeded = results.filter((result) => result.success);
  const failed = results.filter((result) => !result.success);
  const freed = results.reduce((sum, result) => sum + result.bytes_freed, 0);
  const summaries = summarizeTraces(traces);
  const nothingCleaned = results.length === 0;

  return (
    <div className="page complete-page" data-testid="analysis-complete">
      <SectionHeader icon={FileText} title={t("analysis.complete.title")} subtitle={t("analysis.complete.subtitle", { value0: programName })} />
      <div className={`success-heading${failed.length > 0 ? " partial" : ""}`}>
        <span>{failed.length > 0 ? <TriangleAlert size={36} /> : <Check size={36} />}</span>
        <div>
          <h2>{failed.length > 0 ? t("analysis.complete.partial_title") : t("analysis.complete.success_title")}</h2>
          <p>
            {failed.length > 0
              ? t("analysis.complete.partial_detail")
              : nothingCleaned
                ? t("analysis.complete.skipped_note")
                : t("analysis.complete.success_detail")}
          </p>
        </div>
      </div>
      <div className="summary-grid card-surface">
        <div><span>{t("app.message_259")}</span><strong className="blue">{traces.length}  {t("app.message_167")}</strong></div>
        <div><span>{t("analysis.complete.cleaned")}</span><strong className="green">{succeeded.length}  {t("app.message_167")}</strong></div>
        <div><span>{t("app.message_108")}</span><strong className="orange">{failed.length}  {t("app.message_167")}</strong></div>
        <div><span>{t("app.message_211")}</span><strong className="green">{formatBytes(freed)}</strong></div>
      </div>
      <div className="report-panel card-surface">
        <div className="panel-title"><span><FileText size={14} />{t("analysis.complete.report_title")}</span><strong>{results.length}  {t("app.message_167")}</strong></div>
        <div className="report-category-grid">
          {summaries.filter((summary) => summary.count > 0).map((summary) => (
            <div key={summary.category}>
              <span>{summary.category === "files" ? t("app.message_022") : summary.category === "user_data" ? t("app.message_023") : summary.category === "registry" ? t("app.message_024") : t("app.message_025")}</span>
              <strong>{summary.count}  {t("app.message_167")}</strong>
              <small>{formatBytes(summary.bytes)}</small>
            </div>
          ))}
          {summaries.every((summary) => summary.count === 0) && <div className="report-empty">{t("app.message_273")}</div>}
        </div>
        {results.length > 0 && (
          <div className="report-trace-list">
            {results.map((result) => {
              const trace = traces.find((candidate) => candidate.id === result.trace_id);
              return (
                <div className="report-trace-item" key={result.trace_id}>
                  <span className={`report-trace-state ${result.success ? "cleaned" : "kept"}`}>{result.success ? <Check size={12} /> : <TriangleAlert size={12} />}</span>
                  <span>
                    <strong>{trace?.description || formatTraceType(trace?.trace_type ?? "file")}</strong>
                    <small>{result.path}</small>
                    {result.error && <em>{result.error}</em>}
                  </span>
                  <b className={result.success ? "cleaned-status" : "kept-status"}>{result.success ? t("analysis.result.cleaned") : t("analysis.result.not_cleaned")}</b>
                </div>
              );
            })}
          </div>
        )}
        <div className="log-content report-log">{(logs.length > 0 ? logs.slice(-8) : [t("analysis.complete.no_logs")]).map((log, index) => <div key={`${log}-${index}`}>{log}</div>)}</div>
      </div>
      <div className="complete-actions">
        <button data-testid="analysis-done" className="primary-button" onClick={onDone}><Check size={16} />{doneLabel ?? t("app.message_106")}</button>
      </div>
    </div>
  );
}

function UninstallReportModal({ program, traces, selectedIds, summaries, logs, onClose }: { program: UiProgram; traces: Trace[]; selectedIds: Set<string>; summaries: ReturnType<typeof summarizeTraces>; logs: string[]; onClose: () => void }) {
  return <div className="modal-backdrop" onMouseDown={onClose}><section className="uninstall-report-modal" onMouseDown={(event) => event.stopPropagation()}><header><div><span className="report-modal-mark"><FileText size={20} /></span><span><h2>{program.name}  {t("app.message_276")}</h2><p>{t("app.message_277")}</p></span></div><button aria-label={t("app.message_278")} onClick={onClose}><X size={17} /></button></header><div className="report-modal-summary">{summaries.filter((summary) => summary.count > 0).map((summary) => <div key={summary.category}><span>{summary.category === "files" ? t("app.message_022") : summary.category === "user_data" ? t("app.message_023") : summary.category === "registry" ? t("app.message_024") : t("app.message_025")}</span><strong>{summary.count}</strong><small>{formatBytes(summary.bytes)}</small></div>)}</div><div className="report-modal-body"><section className="report-event-column"><h3>{t("app.message_283")} <small>{logs.length}  {t("app.message_284")}</small></h3><div className="report-event-list">{logs.map((log, index) => <p key={`${log}-${index}`}>{log}</p>)}</div></section><section className="report-trace-column"><h3>{t("app.message_285")} <small>{traces.length}  {t("app.message_167")}</small></h3><div className="report-trace-list">{traces.length > 0 ? traces.map((trace) => <div className="report-trace-item" key={trace.id}><span className={`report-trace-state ${selectedIds.has(trace.id) ? "cleaned" : "kept"}`}>{selectedIds.has(trace.id) ? <Check size={12} /> : "—"}</span><span><strong>{trace.description || formatTraceType(trace.trace_type)}</strong><small>{trace.path}</small><em>{formatTraceType(trace.trace_type)} · {trace.confidence === "high" ? t("app.message_251") : trace.confidence === "medium" ? t("app.message_252") : t("app.message_253")} · {formatBytes(trace.size)}</em></span><b className={selectedIds.has(trace.id) ? "cleaned-status" : "kept-status"}>{selectedIds.has(trace.id) ? t("app.message_290") : t("app.message_291")}</b></div>) : <p className="report-empty">{t("app.message_292")}</p>}</div></section></div><footer><span>{t("app.message_293")}</span><button className="primary-button" onClick={onClose}>{t("app.message_294")}</button></footer></section></div>;
}

function ProgramInfoModal({ program, onClose }: { program: UiProgram; onClose: () => void }) {
  const [directoryOpening, setDirectoryOpening] = useState(false);
  const [directoryOpenError, setDirectoryOpenError] = useState<string | null>(null);
  const [registryValues, setRegistryValues] = useState<RegistryValueDetail[]>([]);
  const [registryValuesLoading, setRegistryValuesLoading] = useState(false);
  const [registryValuesError, setRegistryValuesError] = useState(false);
  const source = program.source;
  const registryKeyPath = source?.uninstall_registry_key_path;
  const sourceLabel = source?.install_source === "msi" ? t("common.format.msi") : source?.install_source === "store" ? t("common.source.microsoft_store") : source?.install_source === "registry" ? t("app.message_024") : t("app.message_296");
  const rows: Array<[string, string | null | undefined, boolean?]> = [
    [t("app.message_297"), source?.id ?? program.id, true],
    [t("app.message_054"), source?.publisher ?? program.publisher],
    [t("app.message_063"), source?.display_version ?? source?.version ?? program.version],
    [t("app.message_300"), sourceLabel],
    [t("app.message_301"), source?.uninstall_kind],
    [t("app.message_056"), formatWindowsDate(source?.install_date ?? program.installed) ?? t("app.message_067")],
    [t("app.message_303"), program.size],
    [t("app.message_304"), source?.install_location ?? program.location, true],
    [t("app.message_305"), source?.uninstall_string, true],
    [t("app.message_306"), source?.quiet_uninstall_string, true],
    [t("app.message_307"), source?.uninstall_registry_key_path, true],
  ];
  useEffect(() => {
    setRegistryValues([]);
    setRegistryValuesError(false);
    if (!registryKeyPath || !isTauriRuntime()) {
      setRegistryValuesLoading(false);
      return;
    }

    let active = true;
    setRegistryValuesLoading(true);
    void invoke<RegistryValueDetail[]>("get_program_registry_values", {
      registryKeyPath,
    })
      .then((values) => {
        if (active) setRegistryValues(values);
      })
      .catch((error) => {
        console.error(t("program.registry_values.error"), error);
        if (active) setRegistryValuesError(true);
      })
      .finally(() => {
        if (active) setRegistryValuesLoading(false);
      });
    return () => {
      active = false;
    };
  }, [registryKeyPath]);
  const openInstallLocation = async () => {
    if (!source?.install_location || directoryOpening) return;
    setDirectoryOpening(true);
    setDirectoryOpenError(null);
    try {
      await invoke("open_program_install_location", { path: source.install_location });
    } catch (error) {
      console.error(t("app.message_310"), error);
      setDirectoryOpenError(t("app.message_310"));
    } finally {
      setDirectoryOpening(false);
    }
  };
  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <section className="program-info-modal" onMouseDown={(event) => event.stopPropagation()}>
        <header>
          <div><AppIcon program={program} large /><span><h2 className={source?.is_broken_installation ? "program-name-broken" : undefined}>{source?.is_broken_installation && <TriangleAlert className="program-name-warning-icon" size={15} aria-label={t("app.installation_status.broken")} />}{program.name}</h2><p>{program.publisher}</p></span></div>
          <button aria-label={t("app.message_308")} onClick={onClose}><X size={17} /></button>
        </header>
        <div className="program-info-body">
          <dl className="program-info-rows">
            {rows.filter(([, value]) => Boolean(value)).map(([label, value, mono]) => (
              <div key={label}><dt>{label}</dt><dd className={mono ? "mono" : ""}>{value}</dd></div>
            ))}
          </dl>
          {registryKeyPath && (
            <section className="program-registry-values" aria-labelledby="program-registry-values-title">
              <div className="program-registry-values-heading">
                <span>
                  <h3 id="program-registry-values-title">{t("program.registry_values.title")}</h3>
                  <p>{t("program.registry_values.description")}</p>
                </span>
                {!registryValuesLoading && !registryValuesError && <b>{registryValues.length}</b>}
              </div>
              {registryValuesLoading ? (
                <p className="program-registry-values-status"><Loader2 size={14} className="spinning" />{t("program.registry_values.loading")}</p>
              ) : registryValuesError ? (
                <p className="program-registry-values-status error"><TriangleAlert size={14} />{t("program.registry_values.error")}</p>
              ) : registryValues.length === 0 ? (
                <p className="program-registry-values-status">{t("program.registry_values.empty")}</p>
              ) : (
                <div className="program-registry-values-table">
                  <div className="program-registry-values-header"><span>{t("program.registry_values.name")}</span><span>{t("program.registry_values.type")}</span><span>{t("program.registry_values.data")}</span></div>
                  {registryValues.map((item) => (
                    <div className="program-registry-value-row" key={`${item.name}-${item.value_type}`}>
                      <strong>{item.name || t("program.registry_values.default_name")}</strong>
                      <code>{item.value_type}</code>
                      <span>{item.value || t("program.registry_values.empty_data")}</span>
                    </div>
                  ))}
                </div>
              )}
            </section>
          )}
        </div>
        <footer>
          {directoryOpenError && <span className="program-info-directory-error" role="alert"><TriangleAlert size={14} />{directoryOpenError}</span>}
          {source?.install_location && <button type="button" className="program-info-open-directory secondary-button" onClick={() => void openInstallLocation()} disabled={directoryOpening}><FolderOpen size={15} />{directoryOpening ? t("app.message_311") : t("app.message_309")}</button>}
          <button className="secondary-button" onClick={onClose}>{t("app.message_031")}</button>
        </footer>
      </section>
    </div>
  );
}

function SettingsPage({
  developerModeEnabled,
  onDeveloperModeChange,
  shortcutContextMenuEnabled,
  shortcutContextMenuLoading,
  shortcutContextMenuError,
  onShortcutContextMenuChange,
}: {
  developerModeEnabled: boolean;
  onDeveloperModeChange: (enabled: boolean) => void;
  shortcutContextMenuEnabled: boolean;
  shortcutContextMenuLoading: boolean;
  shortcutContextMenuError: string | null;
  onShortcutContextMenuChange: (enabled: boolean) => Promise<void>;
}) {
  const currentLanguage = getLanguage();
  const languageNames: Record<Language, string> = {
    "zh-CN": t("settings.language.zh_cn"),
    "en-US": t("settings.language.en_us"),
  };

  return (
    <div className="page settings-page">
      <SectionHeader title={t("settings.title")} subtitle={t("settings.subtitle")} />
      <section className="settings-card card-surface">
        <div>
          <h2>{t("settings.language.title")}</h2>
          <p>{t("settings.language.description")}</p>
        </div>
        <div className="language-options" role="radiogroup" aria-label={t("settings.language.title")}>
          {supportedLanguages.map((language) => (
            <button
              type="button"
              role="radio"
              aria-checked={currentLanguage === language}
              className={currentLanguage === language ? "selected" : ""}
              key={language}
              onClick={() => setLanguage(language)}
            >
              <span>{languageNames[language]}</span>
              <small>{language}</small>
              {currentLanguage === language && <Check size={16} />}
            </button>
          ))}
        </div>
        <p className="settings-note"><Info size={14} />{t("settings.language.reload_note")}</p>
      </section>
      <section className="settings-card developer-mode-setting card-surface">
        <div className="developer-mode-setting-copy">
          <span><FileCode2 size={18} /></span>
          <div><h2>{t("settings.developer.title")}</h2><p>{t("settings.developer.description")}</p></div>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={developerModeEnabled}
          className={`settings-switch ${developerModeEnabled ? "on" : ""}`}
          data-testid="developer-mode-toggle"
          onClick={() => onDeveloperModeChange(!developerModeEnabled)}
        >
          <span />
          <strong>{developerModeEnabled ? t("settings.developer.enabled") : t("settings.developer.disabled")}</strong>
        </button>
        <p className="settings-note"><Info size={14} />{t("settings.developer.note")}</p>
      </section>
      <section className="settings-card developer-mode-setting card-surface">
        <div className="developer-mode-setting-copy">
          <span><ShieldCheck size={18} /></span>
          <div><h2>{t("settings.shortcut_menu.title")}</h2><p>{t("settings.shortcut_menu.description")}</p></div>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={shortcutContextMenuEnabled}
          disabled={shortcutContextMenuLoading || !isTauriRuntime()}
          className={`settings-switch ${shortcutContextMenuEnabled ? "on" : ""}`}
          data-testid="shortcut-context-menu-switch"
          onClick={() => void onShortcutContextMenuChange(!shortcutContextMenuEnabled)}
        >
          <span />
          <strong>{shortcutContextMenuLoading ? <Loader2 size={12} className="spinning" /> : shortcutContextMenuEnabled ? t("settings.shortcut_menu.enabled") : t("settings.shortcut_menu.disabled")}</strong>
        </button>
        <p className="settings-note"><Info size={14} />{t("settings.shortcut_menu.note")}</p>
        {shortcutContextMenuError && <p className="settings-note" role="alert"><TriangleAlert size={14} />{shortcutContextMenuError}</p>}
      </section>
      <CleanupSafetyRules />
    </div>
  );
}
