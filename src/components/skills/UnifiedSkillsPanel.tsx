import React, {
  useCallback,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useDelayedFlag } from "@/hooks/useDelayedFlag";
import { useTranslation } from "react-i18next";
import {
  ArrowUpCircle,
  Check,
  ChevronDown,
  Eye,
  EyeOff,
  Languages,
  ListFilter,
  Loader2,
  MoreHorizontal,
  Pencil,
  Plus,
  Puzzle,
  RefreshCw,
  X,
} from "lucide-react";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { Notice, NoticeSlot } from "@/components/ui/notice";
import { PageTabs } from "@/components/ui/page-tabs";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Switch } from "@/components/ui/switch";
import { HoverTip } from "@/components/ui/hover-tip";
import { Checkbox } from "@/components/ui/checkbox";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { SkillsIcon } from "@/components/BrandIcons";
import {
  type ImportSkillSelection,
  type InstalledSkill,
  type SkillBackupEntry,
  type SkillUpdateInfo,
  useBulkToggleSkillApp,
  useCheckSelectedSkillUpdates,
  useCheckSkillUpdates,
  useDeleteSkillBackup,
  useDiscoverableSkills,
  useDiscoverableSkillsFailures,
  useImportSkillsFromApps,
  useInstallSkillsFromZip,
  useInstalledSkills,
  useIsFetchingDiscoverableSkills,
  useRefreshDiscoverableSkills,
  useRefreshLocalSkillMetadata,
  useRefreshSkillRepos,
  useRestoreSkillBackup,
  useScanUnmanagedSkills,
  useSkillBackups,
  useSkillRepoTokenActions,
  useSkillRepoTokens,
  useSkillRepos,
  useToggleSkillApp,
  useUninstallSkill,
  useMissingSkills,
  useRemoveMissingSkills,
  useUpdateSkill,
} from "@/hooks/useSkills";
import type { AppId } from "@/lib/api/types";
import { settingsApi, skillsApi } from "@/lib/api";
import { copyText } from "@/lib/clipboard";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import {
  MatrixCell,
  MatrixColumnHeader,
  MatrixColumnHighlight,
  MatrixSearch,
  NeutralBadge,
  ompDiscoveryColumnNote,
  resolveBulkScope,
  showUndoToast,
} from "@/components/mcp/AppMatrix";
import { V7ConfirmDialog } from "@/components/mcp/formBits";
import { useVisibleAppIds } from "@/components/mcp/useVisibleAppIds";
import {
  SkillsPage,
  type SkillsShRefreshHandle,
  useSkillRepoActions,
} from "./SkillsPage";
import { RepoManagerPanel } from "./RepoManagerPanel";
import { SkillImportDialog } from "./SkillImportDialog";
import { SkillRestoreDialog } from "./SkillRestoreDialog";
import { SkillsStorageSheet } from "./SkillsStorageSheet";
import { useSkillsResync } from "./useSkillsResync";
import { useSkillInstallTargets } from "./useSkillInstallTargets";
import { describeRepoFailures } from "./repoFailures";
import { repoWebUrl } from "./repoUrl";
import {
  useInvalidateSkillSyncStatus,
  useSetSkillAutoSync,
  useSetSkillHidden,
  useSkillSyncNow,
  useSkillSyncStatus,
  type SkillSyncEntry,
} from "@/hooks/useSkillSync";
import { useDeleteSkillPermanently } from "@/hooks/useSkillEditor";
import { skillEditorApi } from "@/lib/api/skillEditor";
import { SkillEditorDialog } from "./SkillEditorDialog";
import {
  SkillUpdatePreviewDialog,
  type SkillUpdatePreviewTarget,
} from "./SkillUpdatePreviewDialog";
import {
  SubagentsPanel,
  type SubagentsRefreshHandle,
} from "./subagents/SubagentsPanel";
import type { ZipSkippedSkill } from "@/lib/api/skills";
import { APP_IDS_WITH } from "@/config/appSpecs";
import {
  buildCatalogGithubRef,
  CatalogAiPane,
  CatalogDescription,
  catalogKey,
  matchesCatalogQuery,
  shouldFetchCatalogItem,
  useCatalogText,
  useCatalogTranslations,
  type CatalogEntry,
  type CatalogItem,
} from "@/components/catalog";

const BACKUP_DIR = "~/.cc-switch/skill-backups";
const INSTALLED_ROW_HEIGHT = 56;
const VIRTUALIZE_THRESHOLD = 30;
const MANUAL_TRANSLATE_BATCH_LIMIT = 25;

// 表格最小宽度 = 勾选框 + 名称栏保底 + 每个应用一列（MatrixCell 的 w-9）+ 行尾「⋯」（w-10）+ 左右内边距
const NAME_MIN_WIDTH = 240;
const APP_COLUMN_WIDTH = 36;
const matrixMinWidth = (appCount: number) =>
  8 + 24 + 8 + NAME_MIN_WIDTH + appCount * APP_COLUMN_WIDTH + 64 + 8;

type SkillsView = "installed" | "repos" | "skillssh" | "subagents";
type StatusFilter = "all" | "updates" | "none" | "hidden" | `app:${AppId}`;

interface WriteFailure {
  desired: boolean;
  error: string;
}
const failKey = (id: string, app: AppId) => `${id}\u0000${app}`;

type ConfirmState =
  | { kind: "uninstall"; ids: string[] }
  | { kind: "deletePermanently"; id: string }
  | { kind: "removeMissing"; ids: string[] }
  | { kind: "updateAll" }
  | { kind: "deleteBackup"; backup: SkillBackupEntry };

interface UnifiedSkillsPanelProps {
  /** 从旧的 skillsDiscovery 视图进来时直接打开「仓库」页签 */
  initialView?: SkillsView | "discover";
  onInteractionBlockedChange?: (blocked: boolean) => void;
  onNavigationBlockedChange?: (blocked: boolean) => void;
  /** Shortcut to navigate to the Plugins page for plugin-supplied skills. */
  onOpenPlugins?: () => void;
}

function isEditableTarget(target: EventTarget | null) {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target instanceof HTMLTextAreaElement) return true;
  if (target instanceof HTMLInputElement) {
    return (
      target.type !== "checkbox" &&
      target.type !== "radio" &&
      target.value !== ""
    );
  }
  return false;
}

/**
 * Skills 全局页（v7）：「已安装」矩阵 +「发现」合成一页。
 * Pi 列常驻（应用页里隐藏 Pi 时才不显示）；Pi 的状态来自后端对 ~/.pi/agent/skills 的目录检查，
 * get_installed_skills 返回前会用这个检查结果覆盖 apps.pi，所以这里显示的不是数据库里的开关。
 */
const isUpdateConfirmRequiredError = (error: unknown) => {
  const message = extractErrorMessage(error) || String(error);
  return message.includes("SKILL_UPDATE_CONFIRM_REQUIRED");
};

const isPluginEntry = (entry?: SkillSyncEntry) =>
  Boolean(
    entry && (entry.pluginApps.length > 0 || entry.pluginNames.length > 0),
  );

const UnifiedSkillsPanel: React.FC<UnifiedSkillsPanelProps> = ({
  initialView = "installed",
  onInteractionBlockedChange,
  onNavigationBlockedChange,
  onOpenPlugins,
}) => {
  const { t, i18n } = useTranslation();
  const { ct } = useCatalogText();
  const invalidateSkillSync = useInvalidateSkillSyncStatus();
  const appIds = useVisibleAppIds(APP_IDS_WITH.skills);
  const { targets, setTargets, installTo } = useSkillInstallTargets(appIds);

  const resolvedInitialView: SkillsView =
    initialView === "discover" ? "repos" : initialView;
  const [view, setView] = useState<SkillsView>(resolvedInitialView);
  // 「仓库 / skills.sh」第一次打开后就一直挂着（隐藏而不卸载），来回切不再重新加载
  const [reposMounted, setReposMounted] = useState(
    resolvedInitialView === "repos",
  );
  const [skillsShMounted, setSkillsShMounted] = useState(
    resolvedInitialView === "skillssh",
  );
  const [subagentsMounted, setSubagentsMounted] = useState(
    resolvedInitialView === "subagents",
  );
  const [subagentsBlocked, setSubagentsBlocked] = useState(false);
  useEffect(() => {
    if (view === "repos") setReposMounted(true);
    if (view === "skillssh") setSkillsShMounted(true);
    if (view === "subagents") setSubagentsMounted(true);
  }, [view]);
  const [subagentsRefresh, setSubagentsRefresh] =
    useState<SubagentsRefreshHandle>({
      canRefresh: false,
      refreshing: false,
      refresh: () => undefined,
    });
  const handleSubagentsRefreshChange = useCallback(
    (handle: SubagentsRefreshHandle) => {
      setSubagentsRefresh(handle);
    },
    [],
  );
  const [discoverQuery, setDiscoverQuery] = useState("");
  const [skillsShRefresh, setSkillsShRefresh] = useState<SkillsShRefreshHandle>(
    {
      canRefresh: false,
      refreshing: false,
      refresh: () => undefined,
    },
  );
  const handleSkillsShRefreshChange = useCallback(
    (handle: SkillsShRefreshHandle) => {
      setSkillsShRefresh(handle);
    },
    [],
  );
  const fetchingDiscoverable = useIsFetchingDiscoverableSkills();
  const refreshDiscoverable = useRefreshDiscoverableSkills();
  const refreshSkillRepos = useRefreshSkillRepos();
  const [searchQuery, setSearchQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [sourceFilter, setSourceFilter] = useState("all");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [fails, setFails] = useState<Record<string, WriteFailure>>({});
  const [confirm, setConfirm] = useState<ConfirmState | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [restoreOpen, setRestoreOpen] = useState(false);
  const [storageOpen, setStorageOpen] = useState(false);
  const [repoManagerOpen, setRepoManagerOpen] = useState(false);
  const [dismissedUnmanaged, setDismissedUnmanaged] = useState<number | null>(
    null,
  );
  /** 关掉「文件已不在」提示时的数量，数量变了再提示 */
  const [dismissedMissing, setDismissedMissing] = useState<number | null>(null);
  /** 关掉的是哪一次检查的「仓库没读到」横幅（按检查时间记） */
  const [dismissedRepoFailAt, setDismissedRepoFailAt] = useState<number | null>(
    null,
  );
  const [highlightId, setHighlightId] = useState<string | null>(null);
  const [aiSkill, setAiSkill] = useState<InstalledSkill | null>(null);
  const [aiSkillMarkdown, setAiSkillMarkdown] = useState("");
  const [aiSkillLoadError, setAiSkillLoadError] = useState<string | null>(null);
  const [editorState, setEditorState] = useState<{
    open: boolean;
    skillId: string | null;
    initialName?: string;
  }>({ open: false, skillId: null });
  const [updatePreviewQueue, setUpdatePreviewQueue] = useState<
    SkillUpdatePreviewTarget[]
  >([]);
  const matrixScrollRef = useRef<HTMLDivElement>(null);
  const [writePending, setWritePending] = useState(false);
  const [isUpdatingMany, setIsUpdatingMany] = useState(false);
  // 更新进度：确认框点完就关，进度显示在搜索框旁的按钮上
  const [updateProgress, setUpdateProgress] = useState<{
    done: number;
    total: number;
  } | null>(null);
  const writeLockRef = useRef(false);
  const checkUpdatesLockRef = useRef(false);

  const {
    data: skills,
    isLoading,
    isError,
    error: loadError,
    refetch,
  } = useInstalledSkills();
  // 列表先用数据库快照渲染；本地元数据在后台线程刷新，有新结果时才刷新列表。
  // 独立 query 让开关/安装引起的列表失效不再重复扫描 SSOT 目录（issue #7848）。
  useRefreshLocalSkillMetadata();
  const {
    data: skillBackups = [],
    refetch: refetchSkillBackups,
    isFetching: isFetchingSkillBackups,
  } = useSkillBackups();
  const deleteBackupMutation = useDeleteSkillBackup();
  const toggleAppMutation = useToggleSkillApp();
  const bulkToggleAppMutation = useBulkToggleSkillApp();
  const uninstallMutation = useUninstallSkill();
  const { data: missingIds } = useMissingSkills();
  const removeMissingMutation = useRemoveMissingSkills();
  const restoreBackupMutation = useRestoreSkillBackup();
  // 进入页面时静默扫描一次「本机已有但未管理」的 Skill
  const { data: unmanagedSkills, refetch: scanUnmanaged } =
    useScanUnmanagedSkills({ enabled: true });
  const importMutation = useImportSkillsFromApps();
  const installFromZipMutation = useInstallSkillsFromZip();
  const {
    data: updateCheck,
    refetch: checkUpdates,
    isFetching: isCheckingAllUpdates,
    dataUpdatedAt: updatesCheckedAt,
  } = useCheckSkillUpdates();
  const {
    mutateAsync: checkSelectedUpdates,
    isPending: isCheckingSelectedUpdates,
  } = useCheckSelectedSkillUpdates();
  const isCheckingUpdates = isCheckingAllUpdates || isCheckingSelectedUpdates;
  const skillUpdates = updateCheck?.updates;
  const updateRepoFailures = updateCheck?.failures ?? [];
  const updateSkillMutation = useUpdateSkill();
  const deletePermanentlyMutation = useDeleteSkillPermanently();
  const { resync: resyncToApps, isPending: resyncPending } = useSkillsResync();
  const {
    data: syncStatus,
    isError: syncStatusError,
    error: syncStatusErrorValue,
    refetch: refetchSyncStatus,
  } = useSkillSyncStatus();
  const syncNowMutation = useSkillSyncNow();
  const setAutoSyncMutation = useSetSkillAutoSync();
  const setHiddenMutation = useSetSkillHidden();

  const mutationPending =
    deleteBackupMutation.isPending ||
    toggleAppMutation.isPending ||
    bulkToggleAppMutation.isPending ||
    uninstallMutation.isPending ||
    deletePermanentlyMutation.isPending ||
    removeMissingMutation.isPending ||
    restoreBackupMutation.isPending ||
    importMutation.isPending ||
    installFromZipMutation.isPending ||
    updateSkillMutation.isPending ||
    syncNowMutation.isPending ||
    setAutoSyncMutation.isPending ||
    setHiddenMutation.isPending ||
    isUpdatingMany;
  const dialogOpen =
    importOpen ||
    restoreOpen ||
    confirm !== null ||
    repoManagerOpen ||
    storageOpen ||
    editorState.open ||
    aiSkill !== null ||
    updatePreviewQueue.length > 0;
  const navigationBlocked =
    writePending || mutationPending || dialogOpen || subagentsBlocked;
  const interactionBlocked = navigationBlocked || isCheckingUpdates;
  // 外观上的禁用晚 300ms 才出现：点一个格子写得很快时不让整页按钮闪一下变灰。
  // 写入本身仍由写锁（writeLockRef / interactionBlocked）拦着。
  const controlsDisabled = useDelayedFlag(interactionBlocked);

  useEffect(() => {
    onInteractionBlockedChange?.(interactionBlocked);
  }, [interactionBlocked, onInteractionBlockedChange]);

  useEffect(() => {
    onNavigationBlockedChange?.(navigationBlocked);
  }, [navigationBlocked, onNavigationBlockedChange]);

  useEffect(
    () => () => {
      onInteractionBlockedChange?.(false);
      onNavigationBlockedChange?.(false);
    },
    [onInteractionBlockedChange, onNavigationBlockedChange],
  );

  const beginWrite = (allowOpenDialog = false) => {
    if (
      checkUpdatesLockRef.current ||
      isCheckingUpdates ||
      writeLockRef.current ||
      mutationPending ||
      (!allowOpenDialog && dialogOpen)
    ) {
      return false;
    }
    writeLockRef.current = true;
    setWritePending(true);
    return true;
  };

  const endWrite = () => {
    writeLockRef.current = false;
    setWritePending(false);
  };

  const listSeparator = t("mcpPage.listSeparator");
  const names = (apps: AppId[]) =>
    apps.map((app) => APP_DISPLAY_NAME[app]).join(listSeparator);
  const noun = t("skillsPage.noun");
  const installedSkills = skills ?? [];

  const syncEntryMap = useMemo(() => {
    const map = new Map<string, SkillSyncEntry>();
    for (const entry of syncStatus?.entries ?? []) {
      map.set(entry.id, entry);
    }
    return map;
  }, [syncStatus?.entries]);

  const hiddenSkillCount = useMemo(
    () =>
      installedSkills.filter((skill) => syncEntryMap.get(skill.id)?.hidden)
        .length,
    [installedSkills, syncEntryMap],
  );

  const isPluginCell = useCallback(
    (id: string, app: AppId) =>
      Boolean(syncEntryMap.get(id)?.pluginApps.includes(app)),
    [syncEntryMap],
  );

  const isProtectedUpdate = useCallback(
    (id: string) => {
      const entry = syncEntryMap.get(id);
      return Boolean(
        entry?.modified ||
          entry?.localOverride ||
          isPluginEntry(entry) ||
          entry?.updateAvailable,
      );
    },
    [syncEntryMap],
  );

  useEffect(() => {
    if (!aiSkill) {
      setAiSkillMarkdown("");
      setAiSkillLoadError(null);
      return;
    }
    let cancelled = false;
    setAiSkillMarkdown("");
    setAiSkillLoadError(null);
    skillEditorApi
      .readFile(aiSkill.id, "SKILL.md")
      .then((content) => {
        if (!cancelled) setAiSkillMarkdown(content);
      })
      .catch((error) => {
        if (!cancelled) {
          setAiSkillLoadError(extractErrorMessage(error) || String(error));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [aiSkill]);

  const catalogLookupKeys = useMemo(
    () => installedSkills.map((skill) => catalogKey.skill(skill.id)),
    [installedSkills],
  );
  const catalog = useCatalogTranslations({
    lookupKeys: catalogLookupKeys,
  });

  // ─── 文件已不在的 Skill ─────────────────────────────────────────────
  const missingIdSet = useMemo(() => new Set(missingIds), [missingIds]);
  const missingSkills = installedSkills.filter((skill) =>
    missingIdSet.has(skill.id),
  );
  const nMissing = missingSkills.length;

  // ─── 更新 ───────────────────────────────────────────────────────────
  const applicableSkillUpdates = useMemo(() => {
    const installedIds = new Set(installedSkills.map((skill) => skill.id));
    const merged = new Map<string, SkillUpdateInfo>();
    for (const update of skillUpdates ?? []) {
      if (installedIds.has(update.id)) merged.set(update.id, update);
    }
    for (const skill of installedSkills) {
      if (
        syncEntryMap.get(skill.id)?.updateAvailable &&
        !merged.has(skill.id)
      ) {
        merged.set(skill.id, {
          id: skill.id,
          name: skill.name,
          remoteHash: "upstream",
        });
      }
    }
    return [...merged.values()];
  }, [skillUpdates, installedSkills, syncEntryMap]);

  const updatesMap = useMemo(() => {
    const map: Record<string, SkillUpdateInfo> = {};
    for (const update of applicableSkillUpdates) map[update.id] = update;
    return map;
  }, [applicableSkillUpdates]);

  const lastCheckedText = useMemo(() => {
    if (!updatesCheckedAt) return "";
    const minutes = Math.floor((Date.now() - updatesCheckedAt) / 60_000);
    if (minutes < 1) return t("skillsPage.justNow");
    try {
      const rtf = new Intl.RelativeTimeFormat(i18n.language, {
        numeric: "auto",
      });
      return minutes < 60
        ? rtf.format(-minutes, "minute")
        : rtf.format(-Math.floor(minutes / 60), "hour");
    } catch {
      return "";
    }
  }, [updatesCheckedAt, i18n.language, t]);

  // ─── 来源 / 筛选 ────────────────────────────────────────────────────
  const sourceKey = (skill: InstalledSkill) =>
    skill.repoOwner && skill.repoName
      ? `repo:${skill.repoOwner}/${skill.repoName}`
      : "local";

  const sourceLabel = (key: string) =>
    key === "local" ? t("skillsPage.source.local") : key.slice(5);

  const sourceOptions = useMemo(() => {
    const counts = new Map<string, number>();
    for (const skill of installedSkills) {
      const key = sourceKey(skill);
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    return [...counts.entries()].sort(([a], [b]) => {
      if (a === "local") return 1;
      if (b === "local") return -1;
      return a.localeCompare(b);
    });
  }, [installedSkills]);

  const enabledCount = (skill: InstalledSkill) =>
    APP_IDS_WITH.skills.filter((app) => skill.apps[app]).length;

  const deferredSearchQuery = useDeferredValue(searchQuery);
  const normalizedQuery = deferredSearchQuery.trim().toLocaleLowerCase();
  const filteredSkills = useMemo(() => {
    return installedSkills.filter((skill) => {
      const entry = syncEntryMap.get(skill.id);
      const hidden = Boolean(entry?.hidden);
      if (statusFilter === "hidden") {
        if (!hidden) return false;
      } else if (hidden) {
        return false;
      }
      if (statusFilter === "updates" && !updatesMap[skill.id]) return false;
      if (statusFilter === "none" && enabledCount(skill) > 0) return false;
      if (statusFilter.startsWith("app:")) {
        const app = statusFilter.slice(4) as AppId;
        if (!skill.apps[app] && !entry?.pluginApps.includes(app)) return false;
      }
      if (sourceFilter !== "all" && sourceKey(skill) !== sourceFilter) {
        return false;
      }
      if (!normalizedQuery) return true;
      const rowKey = catalogKey.skill(skill.id);
      return matchesCatalogQuery(
        deferredSearchQuery,
        [
          skill.name,
          skill.id,
          skill.directory,
          skill.repoOwner,
          skill.repoName,
          ...(entry?.pluginNames ?? []),
          skill.repoOwner && skill.repoName
            ? `${skill.repoOwner}/${skill.repoName}`
            : undefined,
        ],
        catalog.entries[rowKey],
        skill.description,
      );
    });
  }, [
    installedSkills,
    statusFilter,
    sourceFilter,
    normalizedQuery,
    deferredSearchQuery,
    updatesMap,
    syncEntryMap,
    catalog.entries,
  ]);

  const shouldVirtualize = filteredSkills.length > VIRTUALIZE_THRESHOLD;
  const rowVirtualizer = useVirtualizer({
    count: shouldVirtualize ? filteredSkills.length : 0,
    getScrollElement: () => matrixScrollRef.current,
    estimateSize: () => INSTALLED_ROW_HEIGHT,
    getItemKey: (index) => filteredSkills[index]?.id ?? index,
    overscan: 6,
    initialRect: { width: 1000, height: 640 },
  });

  const untranslatedInstalledItems = useMemo<CatalogItem[]>(() => {
    if (!catalog.isVi) return [];
    const items: CatalogItem[] = [];
    for (const skill of filteredSkills) {
      const key = catalogKey.skill(skill.id);
      const item: CatalogItem = {
        key,
        description: skill.description ?? "",
        github: buildCatalogGithubRef(
          skill.repoOwner,
          skill.repoName,
          skill.directory,
          skill.repoBranch,
        ),
      };
      if (shouldFetchCatalogItem(catalog.entries[key], item, true)) {
        items.push(item);
      }
    }
    return items;
  }, [filteredSkills, catalog.entries, catalog.isVi]);

  // 「可更新」筛选下把最后一个也更新完：回到全部，免得停在空表上
  const nApplicableUpdates = applicableSkillUpdates.length;
  const prevUpdatesRef = useRef(nApplicableUpdates);
  useEffect(() => {
    if (
      prevUpdatesRef.current > 0 &&
      nApplicableUpdates === 0 &&
      statusFilter === "updates"
    ) {
      setStatusFilter("all");
    }
    prevUpdatesRef.current = nApplicableUpdates;
  }, [nApplicableUpdates, statusFilter]);

  const filtersActive = statusFilter !== "all" || sourceFilter !== "all";
  const scope = resolveBulkScope(
    installedSkills,
    filteredSkills,
    normalizedQuery ? "search" : filtersActive ? "filter" : null,
  );

  // 已经不在列表里的勾选自动丢掉
  useEffect(() => {
    if (selected.size === 0) return;
    const ids = new Set(installedSkills.map((skill) => skill.id));
    const next = new Set([...selected].filter((id) => ids.has(id)));
    if (next.size !== selected.size) setSelected(next);
  }, [installedSkills, selected]);

  // 从「发现」跳回来时定位到那一行
  useEffect(() => {
    if (!highlightId || view !== "installed") return;
    if (shouldVirtualize) {
      const idx = filteredSkills.findIndex((skill) => skill.id === highlightId);
      if (idx >= 0) {
        rowVirtualizer.scrollToIndex(idx, { align: "center" });
      }
      const frame = requestAnimationFrame(() => {
        const row = document.getElementById(`sk-row-${highlightId}`);
        row?.focus?.({ preventScroll: true });
      });
      return () => cancelAnimationFrame(frame);
    }
    const row = document.getElementById(`sk-row-${highlightId}`);
    row?.scrollIntoView?.({ block: "center" });
    row?.focus?.({ preventScroll: true });
  }, [highlightId, view, shouldVirtualize, filteredSkills, rowVirtualizer]);

  // 在「仓库 / skills.sh」段按 Escape 回到「已安装」
  useEffect(() => {
    if (view === "installed") return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (document.body.style.overflow === "hidden") return;
      if (isEditableTarget(event.target)) return;
      event.preventDefault();
      setView("installed");
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [view]);

  // ─── 写入与失败记录 ────────────────────────────────────────────────
  const recordResult = (
    id: string,
    app: AppId,
    desired: boolean,
    error?: unknown,
  ) =>
    setFails((prev) => {
      const next = { ...prev };
      const key = failKey(id, app);
      if (error === undefined) delete next[key];
      else next[key] = { desired, error: extractErrorMessage(error) };
      return next;
    });

  const recordEnableFailures = (
    failures: Array<{ id: string; app: AppId; error: unknown }>,
  ) => {
    for (const failure of failures) {
      recordResult(failure.id, failure.app, true, failure.error);
    }
  };

  const writeOne = async (id: string, app: AppId, enabled: boolean) => {
    if (isPluginCell(id, app)) return;
    if (!beginWrite()) return;
    try {
      await toggleAppMutation.mutateAsync({ id, app, enabled });
      recordResult(id, app, enabled);
      void invalidateSkillSync();
    } catch (error) {
      recordResult(id, app, enabled, error);
    } finally {
      endWrite();
    }
  };

  const writeMany = async (ids: string[], app: AppId, enabled: boolean) => {
    if (ids.length === 0) return { succeeded: [] as string[], failed: 0 };
    try {
      const result = await bulkToggleAppMutation.mutateAsync({
        ids,
        app,
        enabled,
      });
      for (const id of result.succeeded) recordResult(id, app, enabled);
      for (const failure of result.failed) {
        recordResult(failure.item, app, enabled, failure.error);
      }
      return { succeeded: result.succeeded, failed: result.failed.length };
    } catch (error) {
      for (const id of ids) recordResult(id, app, enabled, error);
      return { succeeded: [] as string[], failed: ids.length };
    } finally {
      void invalidateSkillSync();
    }
  };

  const bulkToggle = async (
    ids: string[],
    app: AppId,
    enabled: boolean,
    toastKey: { on: string; off: string },
  ) => {
    if (!beginWrite()) return;
    try {
      const { succeeded, failed } = await writeMany(ids, app, enabled);
      let text = t(enabled ? toastKey.on : toastKey.off, {
        app: APP_DISPLAY_NAME[app],
        count: succeeded.length,
        noun,
      });
      if (failed) text += t("appMatrix.toast.partialFail", { count: failed });
      showUndoToast(
        text,
        t("appMatrix.undo"),
        succeeded.length
          ? () => {
              void (async () => {
                if (!beginWrite()) return;
                try {
                  const result = await writeMany(succeeded, app, !enabled);
                  if (result.failed) {
                    toast[result.succeeded.length ? "warning" : "error"](
                      t("common.bulkToggleFailed", { count: result.failed }),
                      { closeButton: true },
                    );
                  } else {
                    toast.success(t("appMatrix.toast.undone"), {
                      closeButton: true,
                    });
                  }
                } finally {
                  endWrite();
                }
              })();
            }
          : undefined,
        failed ? (succeeded.length ? "warning" : "error") : "success",
      );
    } finally {
      endWrite();
    }
  };

  const handleColumnBulk = (app: AppId, enabled: boolean) => {
    const ids = scope.rows
      .filter(
        (skill) =>
          !isPluginCell(skill.id, app) && Boolean(skill.apps[app]) !== enabled,
      )
      .map((skill) => skill.id);
    if (ids.length === 0) return;
    void bulkToggle(ids, app, enabled, {
      on: "appMatrix.toast.enabled",
      off: "appMatrix.toast.disabled",
    });
  };

  const handleSelectionToggle = (app: AppId, enabled: boolean) => {
    const chosen = installedSkills.filter((skill) => selected.has(skill.id));
    const ids = chosen
      .filter(
        (skill) =>
          !isPluginCell(skill.id, app) && Boolean(skill.apps[app]) !== enabled,
      )
      .map((skill) => skill.id);
    if (ids.length === 0) {
      toast.info(
        enabled
          ? t("skillsPage.toast.selectionAlreadyOn", {
              count: chosen.length,
              app: APP_DISPLAY_NAME[app],
            })
          : t("skillsPage.toast.selectionAlreadyOff", {
              count: chosen.length,
              app: APP_DISPLAY_NAME[app],
            }),
        { closeButton: true },
      );
      return;
    }
    void bulkToggle(ids, app, enabled, {
      on: "appMatrix.toast.enabled",
      off: "skillsPage.toast.disabledSelection",
    });
  };

  const setPluginHidden = async (skill: InstalledSkill, hidden: boolean) => {
    if (!beginWrite(true)) return;
    try {
      await setHiddenMutation.mutateAsync({ id: skill.id, hidden });
      toast.success(
        hidden
          ? ct(
              "skills.plugin.hiddenToast",
              `Hidden plugin skill ${skill.name}`,
              `Đã ẩn skill plugin ${skill.name}`,
              { name: skill.name },
            )
          : ct(
              "skills.plugin.unhiddenToast",
              `Shown plugin skill ${skill.name}`,
              `Đã hiện lại skill plugin ${skill.name}`,
              { name: skill.name },
            ),
        { closeButton: true },
      );
      if (hidden) {
        setSelected((prev) => {
          const next = new Set(prev);
          next.delete(skill.id);
          return next;
        });
      }
    } catch (error) {
      toast.error(t("common.error"), {
        description: extractErrorMessage(error) || String(error),
      });
    } finally {
      endWrite();
    }
  };

  const confirmPermanentDelete = async (id: string) => {
    const skill = installedSkills.find((item) => item.id === id);
    if (isPluginEntry(syncEntryMap.get(id))) {
      setConfirm(null);
      if (skill) await setPluginHidden(skill, true);
      return;
    }
    if (!beginWrite(true)) return;
    try {
      await deletePermanentlyMutation.mutateAsync(id);
      setConfirm(null);
      setSelected((prev) => {
        const next = new Set(prev);
        next.delete(id);
        return next;
      });
      toast.success(
        ct(
          "skills.deletePermanent.success",
          `Permanently deleted ${skill?.name ?? id}`,
          `Đã xóa vĩnh viễn ${skill?.name ?? id}`,
          { name: skill?.name ?? id },
        ),
        { closeButton: true },
      );
    } catch (error) {
      toast.error(t("common.error"), {
        description: extractErrorMessage(error) || String(error),
      });
    } finally {
      endWrite();
    }
  };

  const handleToggleAutoSync = async (enabled: boolean) => {
    if (!beginWrite()) return;
    try {
      const result = await setAutoSyncMutation.mutateAsync(enabled);
      const warnings = (result as { warnings?: string[] } | undefined)
        ?.warnings;
      if (warnings && warnings.length > 0) {
        toast.warning(
          enabled
            ? ct(
                "skills.sync.autoEnabledWithWarnings",
                `Auto-sync enabled with ${warnings.length} warning(s)`,
                `Đã bật tự động đồng bộ nhưng có ${warnings.length} cảnh báo`,
                { count: warnings.length },
              )
            : ct(
                "skills.sync.autoDisabledWithWarnings",
                `Auto-sync disabled with ${warnings.length} warning(s)`,
                `Đã tắt tự động đồng bộ nhưng có ${warnings.length} cảnh báo`,
                { count: warnings.length },
              ),
          {
            description: warnings.join("; "),
            closeButton: true,
          },
        );
      } else {
        toast.success(
          enabled
            ? ct(
                "skills.sync.autoEnabled",
                "Auto-sync enabled",
                "Đã bật tự động đồng bộ",
              )
            : ct(
                "skills.sync.autoDisabled",
                "Auto-sync disabled",
                "Đã tắt tự động đồng bộ",
              ),
          { closeButton: true },
        );
      }
    } catch (error) {
      toast.error(t("common.error"), {
        description: extractErrorMessage(error) || String(error),
      });
    } finally {
      endWrite();
    }
  };

  const handleSyncNow = async () => {
    if (!beginWrite()) return;
    try {
      const result = await syncNowMutation.mutateAsync();
      if (result.warnings && result.warnings.length > 0) {
        toast.warning(
          ct(
            "skills.sync.completedWithWarnings",
            `Sync completed with ${result.warnings.length} warning(s)`,
            `Đồng bộ hoàn tất với ${result.warnings.length} cảnh báo`,
            { count: result.warnings.length },
          ),
          { description: result.warnings.join("\n"), closeButton: true },
        );
      } else {
        toast.success(
          ct(
            "skills.sync.completed",
            "Skills synced to installed apps",
            "Đã đồng bộ skill tới các ứng dụng đã cài",
          ),
          { closeButton: true },
        );
      }
    } catch (error) {
      toast.error(ct("skills.sync.failed", "Sync failed", "Đồng bộ thất bại"), {
        description: extractErrorMessage(error) || String(error),
      });
    } finally {
      endWrite();
    }
  };

  // ─── 卸载 / 更新 ────────────────────────────────────────────────────
  /** 没有主副本可比对的，普通卸载可能删掉用户自己的同名目录：这些只移除记录 */
  const askUninstall = (ids: string[]) => {
    const pluginTargets = ids.filter((id) =>
      isPluginEntry(syncEntryMap.get(id)),
    );
    const nonPluginIds = ids.filter(
      (id) => !isPluginEntry(syncEntryMap.get(id)),
    );
    if (pluginTargets.length === ids.length && pluginTargets.length === 1) {
      const pluginSkill = installedSkills.find(
        (item) => item.id === pluginTargets[0],
      );
      if (pluginSkill) void setPluginHidden(pluginSkill, true);
      return;
    }
    if (nonPluginIds.length === 0 && pluginTargets.length > 0) {
      void (async () => {
        for (const id of pluginTargets) {
          const pluginSkill = installedSkills.find((item) => item.id === id);
          if (pluginSkill) await setPluginHidden(pluginSkill, true);
        }
      })();
      return;
    }
    setConfirm({
      kind: nonPluginIds.every((id) => missingIdSet.has(id))
        ? "removeMissing"
        : "uninstall",
      ids,
    });
  };

  const uninstallIds = async (allIds: string[]) => {
    const pluginIds = allIds.filter((id) =>
      isPluginEntry(syncEntryMap.get(id)),
    );
    const recordOnly = allIds.filter(
      (id) => !isPluginEntry(syncEntryMap.get(id)) && missingIdSet.has(id),
    );
    if (recordOnly.length > 0 && !(await removeMissing(recordOnly))) return;
    const ids = allIds.filter(
      (id) => !isPluginEntry(syncEntryMap.get(id)) && !missingIdSet.has(id),
    );
    for (const id of pluginIds) {
      const pluginSkill = installedSkills.find((item) => item.id === id);
      if (pluginSkill) await setPluginHidden(pluginSkill, true);
    }
    if (ids.length === 0) {
      setConfirm(null);
      return;
    }
    if (!beginWrite(true)) return;
    const done: InstalledSkill[] = [];
    let piWarning: string | undefined;
    let backupPath: string | undefined;
    try {
      for (const id of ids) {
        const skill = installedSkills.find((item) => item.id === id);
        try {
          const result = await uninstallMutation.mutateAsync(id);
          if (skill) done.push(skill);
          if (result.preservedPiPath) {
            piWarning = t("skills.uninstallPiPreserved", {
              path: result.preservedPiPath,
            });
          } else if (result.piCleanupIncomplete) {
            piWarning = t("skills.uninstallPiCleanupIncomplete");
          }
          if (result.backupPath) backupPath = result.backupPath;
        } catch (error) {
          toast.error(t("common.error"), {
            description: `${skill?.name ?? id}: ${String(error)}`,
          });
        }
      }
      setConfirm(null);
      setSelected((prev) => {
        const next = new Set(prev);
        for (const id of ids) next.delete(id);
        return next;
      });
    } finally {
      endWrite();
    }
    if (done.length === 0) return;
    const text =
      done.length === 1
        ? t("skills.uninstallSuccess", { name: done[0].name })
        : t("skillsPage.toast.uninstalledMany", { count: done.length });
    const options = {
      description:
        piWarning ??
        (done.length === 1 && backupPath
          ? t("skills.backup.location", { path: backupPath })
          : t("skillsPage.toast.backupAt", { path: BACKUP_DIR })),
      closeButton: true,
    };
    if (piWarning) toast.warning(text, options);
    else toast.success(text, options);
  };

  const removeMissing = async (ids: string[]) => {
    if (!beginWrite(true)) return false;
    try {
      const removed = await removeMissingMutation.mutateAsync(ids);
      if (removed.length > 0) {
        toast.success(
          t("skillsPage.toast.missingRemoved", { count: removed.length }),
          { closeButton: true },
        );
      }
      return true;
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
      return false;
    } finally {
      setConfirm(null);
      endWrite();
    }
  };

  const updateIds = async (ids: string[], allowOpenDialog = false) => {
    if (ids.length === 0) return;
    const protectedTargets: SkillUpdatePreviewTarget[] = [];
    const protectedIds = new Set<string>();
    const enqueueProtected = (target: SkillUpdatePreviewTarget) => {
      if (protectedIds.has(target.id)) return;
      protectedIds.add(target.id);
      protectedTargets.push(target);
    };
    const regularIds: string[] = [];
    for (const id of ids) {
      const skill = installedSkills.find((item) => item.id === id);
      const entry = syncEntryMap.get(id);
      if (isProtectedUpdate(id)) {
        enqueueProtected({
          id,
          name: skill?.name ?? id,
          localOverride: Boolean(entry?.localOverride || entry?.modified),
          pluginNames: entry?.pluginNames ?? [],
        });
      } else {
        regularIds.push(id);
      }
    }

    if (regularIds.length === 0) {
      setConfirm(null);
      setUpdatePreviewQueue(protectedTargets);
      return;
    }

    if (!beginWrite(allowOpenDialog)) return;
    // 不让确认框等着整批更新跑完：点了确认就关，每行的 ⋯ 和页头按钮显示进度
    setConfirm(null);
    setIsUpdatingMany(regularIds.length > 1);
    setUpdateProgress({ done: 0, total: regularIds.length });
    const updated: string[] = [];
    let staleSyncDetected = false;
    try {
      for (const [index, id] of regularIds.entries()) {
        try {
          const result = await updateSkillMutation.mutateAsync(id);
          updated.push(result.name);
        } catch (error) {
          const skill = installedSkills.find((item) => item.id === id);
          if (isUpdateConfirmRequiredError(error)) {
            const entry = syncEntryMap.get(id);
            staleSyncDetected = true;
            enqueueProtected({
              id,
              name: skill?.name ?? id,
              localOverride: true,
              pluginNames: entry?.pluginNames ?? [],
            });
          } else {
            toast.error(t("skills.updateFailed"), {
              description: `${skill?.name ?? id}: ${String(error)}`,
            });
          }
        }
        setUpdateProgress({ done: index + 1, total: regularIds.length });
      }
    } finally {
      setIsUpdatingMany(false);
      setUpdateProgress(null);
      endWrite();
    }
    if (staleSyncDetected) {
      void invalidateSkillSync();
    }
    if (updated.length === 1) {
      toast.success(t("skills.updateSuccess", { name: updated[0] }), {
        closeButton: true,
      });
    } else if (updated.length > 1) {
      toast.success(t("skills.updateAllSuccess", { count: updated.length }), {
        closeButton: true,
      });
    }
    if (protectedTargets.length > 0) {
      setUpdatePreviewQueue(protectedTargets);
    }
  };

  const handleCheckUpdates = async () => {
    if (
      checkUpdatesLockRef.current ||
      writeLockRef.current ||
      interactionBlocked
    ) {
      return;
    }
    checkUpdatesLockRef.current = true;
    try {
      const result = await checkUpdates();
      const installedIds = new Set(installedSkills.map((skill) => skill.id));
      const updates = (result.data?.updates ?? []).filter((update) =>
        installedIds.has(update.id),
      );
      const failures = result.data?.failures ?? [];
      setDismissedRepoFailAt(null);
      if (updates.length === 0 && failures.length > 0) {
        // 有仓库没读到时不能说「全部最新」；哪些仓库、为什么写在横幅里
        toast.warning(
          t("skills.updatesIncomplete", { count: failures.length }),
          { closeButton: true },
        );
      } else if (updates.length === 0) {
        toast.success(t("skills.noUpdates"), { closeButton: true });
      } else {
        // 查到就直接问要不要全部更新，不用再去筛选里找「全部更新」
        setConfirm({ kind: "updateAll" });
      }
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      checkUpdatesLockRef.current = false;
    }
  };

  const handleUpdateSelected = async () => {
    const knownIds = [...selected].filter((id) => updatesMap[id]);
    const uncheckedIds = [...selected].filter((id) => !updatesMap[id]);
    if (uncheckedIds.length === 0) {
      await updateIds(knownIds);
      return;
    }
    if (
      checkUpdatesLockRef.current ||
      writeLockRef.current ||
      interactionBlocked
    ) {
      return;
    }
    checkUpdatesLockRef.current = true;
    try {
      const { updates, failures } = await checkSelectedUpdates(uncheckedIds);
      checkUpdatesLockRef.current = false;
      const outdatedIds = [...knownIds, ...updates.map(({ id }) => id)];
      if (outdatedIds.length > 0) {
        await updateIds(outdatedIds);
      } else if (failures.length > 0) {
        toast.warning(
          t("skills.updatesIncomplete", { count: failures.length }),
          { closeButton: true },
        );
      } else {
        toast.info(t("skillsPage.toast.noUpdatesInSelection"), {
          closeButton: true,
        });
      }
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      checkUpdatesLockRef.current = false;
    }
  };

  // 「立即重新同步」也放在 ⋯ 菜单（#9417）：不用每次打开「存储与同步」对话框
  const handleResyncToApps = async () => {
    if (resyncPending || !beginWrite()) return;
    try {
      await resyncToApps();
    } finally {
      endWrite();
    }
  };

  // ─── 导入 / ZIP / 备份 ───────────────────────────────────────────────
  const handleOpenImport = async () => {
    if (!beginWrite()) return;
    try {
      const result = await scanUnmanaged();
      if (!result.data || result.data.length === 0) {
        toast.success(t("skills.noUnmanagedFound"), { closeButton: true });
        return;
      }
      setImportOpen(true);
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      endWrite();
    }
  };

  const handleImport = async (imports: ImportSkillSelection[]) => {
    if (!beginWrite(true)) return;
    try {
      const imported = await importMutation.mutateAsync(imports);
      setImportOpen(false);
      toast.success(t("skills.importSuccess", { count: imported.length }), {
        closeButton: true,
      });
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      endWrite();
    }
  };

  const reportEnableFailures = (
    failures: Array<{ id: string; app: AppId; error: unknown }>,
  ) => {
    if (failures.length === 0) return;
    recordEnableFailures(failures);
    toast.warning(
      t("skillsPage.toast.enableFailed", {
        apps: names([...new Set(failures.map((failure) => failure.app))]),
      }),
      { closeButton: true },
    );
  };

  const handleInstallFromZip = async () => {
    if (!beginWrite()) return;
    try {
      const filePath = await skillsApi.openZipFileDialog();
      if (!filePath) return;
      let skipped: ZipSkippedSkill[] = [];
      const { installed, failures } = await installTo(async (firstApp) => {
        const result = await installFromZipMutation.mutateAsync({
          filePath,
          currentApp: firstApp,
        });
        skipped = result.skipped;
        return result.installed;
      });
      if (skipped.length > 0) {
        // #3749：同名被跳过要说清楚跳过了哪些、被谁占用，不能说成「ZIP 里没有技能」
        const list = skipped
          .map((item) =>
            t("skills.installFromZip.skippedItem", {
              directory: item.directory,
              name: item.existingName,
            }),
          )
          .join(listSeparator);
        toast.warning(
          installed.length === 0
            ? t("skills.installFromZip.allSkipped", { count: skipped.length })
            : t("skills.installFromZip.skippedTitle", {
                count: skipped.length,
              }),
          {
            description: t("skills.installFromZip.skippedBody", { list }),
            closeButton: true,
          },
        );
      }
      if (installed.length === 0) {
        if (skipped.length === 0) {
          toast.info(t("skills.installFromZip.noSkillsFound"), {
            closeButton: true,
          });
        }
      } else if (installed.length === 1) {
        toast.success(
          t("skillsPage.toast.installed", {
            name: installed[0].name,
            apps: names(targets),
          }),
          { closeButton: true },
        );
      } else {
        toast.success(
          t("skillsPage.toast.installedMany", {
            count: installed.length,
            apps: names(targets),
          }),
          { closeButton: true },
        );
      }
      reportEnableFailures(failures);
    } catch (error) {
      toast.error(t("skills.installFailed"), { description: String(error) });
    } finally {
      endWrite();
    }
  };

  const handleOpenRestoreFromBackup = async () => {
    if (!beginWrite()) return;
    setRestoreOpen(true);
    try {
      await refetchSkillBackups({ throwOnError: true });
    } catch (error) {
      setRestoreOpen(false);
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      endWrite();
    }
  };

  const handleRestoreFromBackup = async (backupId: string) => {
    if (!beginWrite(true)) return;
    try {
      const { installed, failures } = await installTo(async (firstApp) => [
        await restoreBackupMutation.mutateAsync({
          backupId,
          currentApp: firstApp,
        }),
      ]);
      setRestoreOpen(false);
      toast.success(
        t("skills.restoreFromBackup.success", { name: installed[0]?.name }),
        { closeButton: true },
      );
      reportEnableFailures(failures);
    } catch (error) {
      toast.error(t("skills.restoreFromBackup.failed"), {
        description: String(error),
      });
    } finally {
      endWrite();
    }
  };

  const confirmDeleteBackup = async (backup: SkillBackupEntry) => {
    if (!beginWrite(true)) return;
    try {
      let deleteSucceeded = false;
      let deleteError: unknown;
      try {
        await deleteBackupMutation.mutateAsync(backup.backupId);
        deleteSucceeded = true;
      } catch (error) {
        deleteError = error;
      }

      // The backups query is disabled by default, so invalidation alone
      // does not fetch authoritative data. Explicitly refresh after both
      // success and failure (remove_dir_all may have made partial progress).
      let refreshedBackups: SkillBackupEntry[] | undefined;
      try {
        const result = await refetchSkillBackups({ throwOnError: true });
        refreshedBackups = result.data;
      } catch (error) {
        // A refresh failure must not turn a completed deletion into a false
        // "delete failed" report, or replace the original deletion error.
        console.error("Failed to refresh Skill backups after deletion:", error);
      }

      if (!deleteSucceeded) {
        if (
          refreshedBackups &&
          !refreshedBackups.some((entry) => entry.backupId === backup.backupId)
        ) {
          setConfirm(null);
        }
        toast.error(t("skills.restoreFromBackup.deleteFailed"), {
          description: String(deleteError),
        });
      } else {
        setConfirm(null);
        toast.success(
          t("skills.restoreFromBackup.deleteSuccess", {
            name: backup.skill.name,
          }),
          { closeButton: true },
        );
      }
    } finally {
      endWrite();
    }
  };

  const openDocs = async (skill: InstalledSkill) => {
    const url =
      skill.readmeUrl ||
      (skill.repoOwner && skill.repoName
        ? repoWebUrl({
            host: skill.repoHost,
            owner: skill.repoOwner,
            name: skill.repoName,
          })
        : undefined);
    if (!url) return;
    try {
      await settingsApi.openExternal(url);
    } catch {
      // ignore
    }
  };

  const copyName = async (skill: InstalledSkill) => {
    try {
      await copyText(skill.name);
      toast.success(t("skillsPage.toast.copiedName", { name: skill.name }), {
        closeButton: true,
      });
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    }
  };

  const openDirectory = async (skill: InstalledSkill) => {
    try {
      await skillsApi.openSkillDir(skill.directory);
    } catch (error) {
      toast.error(t("skillsPage.toast.openDirFailed"), {
        description: extractErrorMessage(error),
      });
    }
  };

  const showInstalled = (skillId: string) => {
    setSearchQuery("");
    setStatusFilter("all");
    setSourceFilter("all");
    setView("installed");
    setHighlightId(skillId);
  };

  // ─── 渲染：页头 ─────────────────────────────────────────────────────
  const nInstalled = installedSkills.length;
  const nUpdates = applicableSkillUpdates.length;
  const nUnmanaged = unmanagedSkills?.length ?? 0;
  const loadOk = !isLoading && !isError;
  const selectionActive = selected.size > 0;

  // 统一页头刷新 / 检查更新按钮（对齐 PluginsPage）
  const headerRefresh =
    view === "installed" ? (
      <HoverTip
        content={
          lastCheckedText
            ? t("skillsPage.lastChecked", { when: lastCheckedText })
            : undefined
        }
      >
        <Button
          type="button"
          variant="quiet"
          size="regular"
          className="shrink-0"
          disabled={controlsDisabled || nInstalled === 0}
          onClick={() => void handleCheckUpdates()}
        >
          {isCheckingUpdates ? (
            <Loader2 className="h-4 w-4 animate-spin" />
          ) : (
            <RefreshCw className="h-4 w-4" strokeWidth={2} />
          )}
          {isCheckingUpdates
            ? t("skills.checkingUpdates")
            : t("skills.checkUpdates")}
        </Button>
      </HoverTip>
    ) : view === "repos" ? (
      <Button
        type="button"
        variant="quiet"
        size="regular"
        className="shrink-0"
        disabled={fetchingDiscoverable}
        onClick={() => {
          void refreshDiscoverable();
          void refreshSkillRepos();
        }}
      >
        <RefreshCw
          className={cn("h-4 w-4", fetchingDiscoverable && "animate-spin")}
          strokeWidth={2}
        />
        {t("skillsPage.discover.reload")}
      </Button>
    ) : view === "subagents" ? (
      <Button
        type="button"
        variant="quiet"
        size="regular"
        className="shrink-0"
        disabled={!subagentsRefresh.canRefresh || subagentsRefresh.refreshing}
        onClick={subagentsRefresh.refresh}
      >
        <RefreshCw
          className={cn(
            "h-4 w-4",
            subagentsRefresh.refreshing && "animate-spin",
          )}
          strokeWidth={2}
        />
        {t("common.refresh")}
      </Button>
    ) : (
      <Button
        type="button"
        variant="quiet"
        size="regular"
        className="shrink-0"
        disabled={!skillsShRefresh.canRefresh || skillsShRefresh.refreshing}
        onClick={skillsShRefresh.refresh}
      >
        <RefreshCw
          className={cn(
            "h-4 w-4",
            skillsShRefresh.refreshing && "animate-spin",
          )}
          strokeWidth={2}
        />
        {t("common.refresh")}
      </Button>
    );

  // 可更新的数量只在工具栏的「全部更新（N 个）」上说一次；要只看可更新的，用筛选菜单
  const header = (
    <AppPageHeader
      icon={<SkillsIcon size={20} />}
      title={t("nav.skills")}
      titleExtra={
        <HelpTip title={t("skillsPage.helpTitle")}>
          {t("skillsPage.help")}
        </HelpTip>
      }
      actions={
        <>
          {headerRefresh}
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                type="button"
                variant="solid"
                size="regular"
                className="pe-2.5"
                disabled={controlsDisabled}
              >
                <Plus className="h-4 w-4" strokeWidth={2} />
                {t("skillsPage.add")}
                <ChevronDown className="h-3.5 w-3.5" strokeWidth={2} />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="min-w-[220px]">
              <DropdownMenuItem
                onSelect={() => setEditorState({ open: true, skillId: null })}
              >
                {ct("skills.addMenu.newSkill", "New Skill…", "Skill mới…")}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem onSelect={() => setView("repos")}>
                {t("skillsPage.addMenu.discover")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => void handleInstallFromZip()}>
                {t("skillsPage.addMenu.zip")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => void handleOpenImport()}>
                <span className="flex-1">{t("skillsPage.addMenu.import")}</span>
                {nUnmanaged > 0 && <NeutralBadge>{nUnmanaged}</NeutralBadge>}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          <DropdownMenu>
            <HoverTip content={t("common.more")}>
              <DropdownMenuTrigger asChild>
                <Button
                  type="button"
                  variant="quiet"
                  size="icon-compact"
                  className="h-8 w-8"
                  aria-label={t("skills.moreActions")}
                >
                  <MoreHorizontal className="h-4 w-4" strokeWidth={1.5} />
                </Button>
              </DropdownMenuTrigger>
            </HoverTip>
            <DropdownMenuContent align="end" className="min-w-[200px]">
              <DropdownMenuItem
                disabled={controlsDisabled}
                onSelect={() => void handleOpenRestoreFromBackup()}
              >
                {t("skillsPage.moreMenu.restore")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={controlsDisabled}
                onSelect={() => setRepoManagerOpen(true)}
              >
                {t("skillsPage.moreMenu.repos")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={controlsDisabled || resyncPending || nInstalled === 0}
                onSelect={() => void handleResyncToApps()}
              >
                {t("skills.storageSheet.resync")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => setStorageOpen(true)}>
                {t("skills.storageSheet.open")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </>
      }
    />
  );

  // 平铺 3 个一级页签（已安装 / 仓库 / skills.sh），与 Plugins 页一致，页签行不再塞搜索框
  const viewTabs = (
    <PageTabs<SkillsView>
      aria-label={t("skillsPage.viewAria")}
      idPrefix="skills-view"
      className="h-11"
      value={view}
      onValueChange={(next) => {
        if (view === "subagents" && subagentsBlocked && next !== "subagents") {
          return;
        }
        if (next !== "installed" && navigationBlocked) return;
        setView(next);
      }}
      items={[
        {
          value: "installed",
          label: loadOk
            ? t("skillsPage.viewInstalledCount", { count: nInstalled })
            : t("skillsPage.viewInstalled"),
        },
        {
          value: "repos",
          label: t("skillsPage.viewRepos"),
        },
        {
          value: "skillssh",
          label: "skills.sh",
        },
        {
          value: "subagents",
          label: ct("skills.tabs.subagents", "Sub-agents", "Sub-agents"),
        },
      ]}
    />
  );

  // ─── 渲染：已安装段 ─────────────────────────────────────────────────
  const statusLabel = (value: StatusFilter) => {
    if (value === "updates") return t("skillsPage.filter.updates");
    if (value === "none") return t("skillsPage.filter.none");
    if (value === "hidden") {
      return ct("skills.filter.hidden", "Hidden", "Đã ẩn");
    }
    if (value.startsWith("app:"))
      return t("skillsPage.filter.inApp", {
        app: APP_DISPLAY_NAME[value.slice(4) as AppId],
      });
    return t("skillsPage.filter.all");
  };

  const renderInstalledBody = () => {
    if (isLoading) {
      return (
        <div className="py-12 text-center text-body text-fg-2">
          {t("skills.loading")}
        </div>
      );
    }
    if (isError) {
      return (
        <div className="flex flex-1 flex-col items-center justify-center gap-2.5 px-10 pb-12 text-center">
          <h2 className="m-0 text-section">{t("skillsPage.loadFailed")}</h2>
          <code className="max-w-[520px] rounded-[8px] bg-subtle px-3 py-2 text-left font-mono text-caption text-fg-2 [overflow-wrap:anywhere]">
            {extractErrorMessage(loadError) || String(loadError)}
          </code>
          <p className="m-0 text-body text-fg-2">
            {t("mcpPage.noFilesChanged")}
          </p>
          <Button
            type="button"
            variant="neutral"
            size="regular"
            className="mt-1"
            onClick={() => void refetch()}
          >
            {t("common.retry")}
          </Button>
        </div>
      );
    }
    if (nInstalled === 0) {
      return (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 px-10 pb-12 text-center">
          <h2 className="m-0 text-section">{t("skillsPage.emptyTitle")}</h2>
          <p className="m-0 text-body text-fg-2">{t("skillsPage.emptyBody")}</p>
          <div className="mt-2 flex gap-2">
            <Button
              type="button"
              variant="neutral"
              size="regular"
              onClick={() => setView("repos")}
            >
              {t("skillsPage.goDiscover")}
            </Button>
            <Button
              type="button"
              variant="neutral"
              size="regular"
              disabled={controlsDisabled}
              onClick={() => void handleOpenImport()}
            >
              {nUnmanaged
                ? t("skillsPage.importCount", { count: nUnmanaged })
                : t("skillsPage.addMenu.import")}
            </Button>
          </div>
        </div>
      );
    }

    const renderInstalledRow = (
      skill: InstalledSkill,
      index: number,
      virtualStart?: number,
    ) => {
      const rowCatalogKey = catalogKey.skill(skill.id);
      const syncEntry = syncEntryMap.get(skill.id);
      const pluginNames = syncEntry?.pluginNames ?? [];
      const pluginApps = syncEntry?.pluginApps ?? [];
      const excludedApps = syncEntry?.excludedApps ?? [];
      return (
        <InstalledRow
          key={skill.id}
          skill={skill}
          virtualStart={virtualStart}
          syncEntry={syncEntry}
          autoSyncActive={Boolean(syncStatus?.autoSync)}
          pluginNames={pluginNames}
          pluginApps={pluginApps}
          excludedApps={excludedApps}
          onOpenPlugins={onOpenPlugins}
          onEdit={() =>
            setEditorState({
              open: true,
              skillId: skill.id,
              initialName: skill.name,
            })
          }
          onToggleHidden={(nextHidden) =>
            void setPluginHidden(skill, nextHidden)
          }
          onDeletePermanently={() => {
            if (writeLockRef.current || interactionBlocked) return;
            setConfirm({ kind: "deletePermanently", id: skill.id });
          }}
          catalogKey={rowCatalogKey}
          catalogEntry={catalog.entries[rowCatalogKey]}
          isVi={catalog.isVi}
          isTranslating={catalog.translatingKeys.has(rowCatalogKey)}
          translateError={catalog.errors[rowCatalogKey]}
          onSaveNote={catalog.saveNote}
          onTranslate={() =>
            void catalog.translateItem({
              key: rowCatalogKey,
              description: skill.description ?? "",
              github: buildCatalogGithubRef(
                skill.repoOwner,
                skill.repoName,
                skill.directory,
                skill.repoBranch,
              ),
            })
          }
          onRetryTranslate={() =>
            void catalog.retryItem({
              key: rowCatalogKey,
              description: skill.description ?? "",
              github: buildCatalogGithubRef(
                skill.repoOwner,
                skill.repoName,
                skill.directory,
                skill.repoBranch,
              ),
            })
          }
          onOpenAi={() => setAiSkill(skill)}
          first={index === 0}
          appIds={appIds}
          checked={selected.has(skill.id)}
          hasUpdate={Boolean(updatesMap[skill.id])}
          missing={missingIdSet.has(skill.id)}
          isUpdating={
            updateSkillMutation.isPending &&
            updateSkillMutation.variables === skill.id
          }
          highlighted={highlightId === skill.id}
          onHighlightDone={() => setHighlightId(null)}
          fails={fails}
          disabled={controlsDisabled}
          sourceText={
            skill.repoOwner && skill.repoName
              ? `${skill.repoOwner}/${skill.repoName}`
              : t("skillsPage.source.local")
          }
          onPick={(checked) =>
            setSelected((prev) => {
              const next = new Set(prev);
              if (checked) next.add(skill.id);
              else next.delete(skill.id);
              return next;
            })
          }
          onCell={(app) => {
            const failure = fails[failKey(skill.id, app)];
            void writeOne(
              skill.id,
              app,
              failure ? failure.desired : !skill.apps[app],
            );
          }}
          onOpenSource={() => void openDocs(skill)}
          onFixSync={() => setStorageOpen(true)}
          onUpdate={() => void updateIds([skill.id])}
          onOpenDocs={() => void openDocs(skill)}
          onCopyName={() => void copyName(skill)}
          onOpenDir={() => void openDirectory(skill)}
          onUninstall={() => {
            if (writeLockRef.current || interactionBlocked) return;
            askUninstall([skill.id]);
          }}
        />
      );
    };

    const nVisibleSelected = filteredSkills.filter((skill) =>
      selected.has(skill.id),
    ).length;
    const allVisibleSelected =
      filteredSkills.length > 0 && nVisibleSelected === filteredSkills.length;
    return (
      <div
        ref={matrixScrollRef}
        data-testid="skills-matrix"
        className="min-h-0 overflow-auto scroll-stable rounded-panel border border-border bg-surface"
      >
        <MatrixColumnHighlight>
          {/* 应用列多、窗口窄时整张表横向滚动；名称一栏钉在左边，不跟着被挤掉 */}
          <div style={{ minWidth: matrixMinWidth(appIds.length) }}>
            <div className="sticky top-0 z-20 flex h-11 items-center border-b border-border bg-subtle pe-2">
              <div className="sticky left-0 z-10 flex min-w-0 flex-1 items-center self-stretch bg-subtle ps-2">
                <span className="flex w-6 shrink-0 justify-center">
                  <Checkbox
                    aria-label={t("skillsPage.selectAllAria")}
                    disabled={filteredSkills.length === 0}
                    checked={
                      allVisibleSelected
                        ? true
                        : nVisibleSelected > 0
                          ? "indeterminate"
                          : false
                    }
                    onCheckedChange={() =>
                      // 只管当前筛选出来的这些行；半选时点一下补齐
                      setSelected((prev) => {
                        const next = new Set(prev);
                        for (const skill of filteredSkills) {
                          if (allVisibleSelected) next.delete(skill.id);
                          else next.add(skill.id);
                        }
                        return next;
                      })
                    }
                  />
                </span>
                <span className="ms-2 min-w-0 flex-1 truncate text-caption font-semibold text-fg-2">
                  {t("mcpPage.columnName")}
                </span>
              </div>
              <div className="flex shrink-0">
                {appIds.map((app) => {
                  const isPi = app === "pi";
                  const onInScope = scope.rows.filter(
                    (skill) => skill.apps[app] || isPluginCell(skill.id, app),
                  ).length;
                  const appFilter: StatusFilter = `app:${app}`;
                  return (
                    <MatrixColumnHeader
                      key={app}
                      app={app}
                      enabledCount={
                        installedSkills.filter(
                          (skill) =>
                            skill.apps[app] || isPluginCell(skill.id, app),
                        ).length
                      }
                      totalCount={nInstalled}
                      scopeTotal={scope.rows.length}
                      scopeEnabled={onInScope}
                      scopeFailed={
                        scope.rows.filter(
                          (skill) => fails[failKey(skill.id, app)],
                        ).length
                      }
                      scopeKind={scope.kind}
                      noun={noun}
                      disabled={controlsDisabled}
                      title={isPi ? t("skillsPage.piColumnTitle") : undefined}
                      help={
                        isPi
                          ? {
                              title: t("skillsPage.piHelpTitle"),
                              body: t("skillsPage.piHelp"),
                            }
                          : app === "stepcode"
                            ? {
                                title: t("skillsPage.stepcodeHelpTitle"),
                                body: t("skillsPage.stepcodeHelp"),
                              }
                            : undefined
                      }
                      {...ompDiscoveryColumnNote(app, t)}
                      extraAction={{
                        label:
                          statusFilter === appFilter
                            ? t("skillsPage.pop.showAll")
                            : t("skillsPage.pop.onlyApp", {
                                app: APP_DISPLAY_NAME[app],
                              }),
                        onClick: () =>
                          setStatusFilter(
                            statusFilter === appFilter ? "all" : appFilter,
                          ),
                      }}
                      onEnableRest={() => handleColumnBulk(app, true)}
                      onDisableAll={() => handleColumnBulk(app, false)}
                    />
                  );
                })}
              </div>
              <span aria-hidden="true" className="w-16 shrink-0" />
            </div>

            {filteredSkills.length === 0 ? (
              <div className="flex flex-col items-center gap-2 px-6 py-10 text-center">
                <h2 className="m-0 text-section">
                  {normalizedQuery
                    ? t("skillsPage.noMatch", { query: searchQuery.trim() })
                    : t("skillsPage.noFilterMatch")}
                </h2>
                <div className="flex flex-wrap justify-center gap-2 pt-1">
                  {normalizedQuery ? (
                    <>
                      <Button
                        type="button"
                        variant="neutral"
                        size="regular"
                        onClick={() => setSearchQuery("")}
                      >
                        {t("mcpPage.clearSearch")}
                      </Button>
                      <Button
                        type="button"
                        variant="neutral"
                        size="regular"
                        onClick={() => {
                          setDiscoverQuery(searchQuery.trim());
                          setSearchQuery("");
                          setView("repos");
                        }}
                      >
                        {t("skillsPage.searchInDiscover", {
                          query: searchQuery.trim(),
                        })}
                      </Button>
                    </>
                  ) : (
                    <Button
                      type="button"
                      variant="neutral"
                      size="regular"
                      onClick={() => {
                        setStatusFilter("all");
                        setSourceFilter("all");
                      }}
                    >
                      {t("skillsPage.clearFilters")}
                    </Button>
                  )}
                </div>
              </div>
            ) : shouldVirtualize ? (
              <ul
                aria-label={t("skillsPage.listLabel")}
                className="relative m-0 list-none p-0"
                style={{ height: rowVirtualizer.getTotalSize() }}
              >
                {rowVirtualizer.getVirtualItems().map((virtualRow) => {
                  const skill = filteredSkills[virtualRow.index];
                  if (!skill) return null;
                  return renderInstalledRow(
                    skill,
                    virtualRow.index,
                    virtualRow.start,
                  );
                })}
              </ul>
            ) : (
              <ul
                aria-label={t("skillsPage.listLabel")}
                className="m-0 list-none p-0"
              >
                {filteredSkills.map((skill, index) =>
                  renderInstalledRow(skill, index),
                )}
              </ul>
            )}
          </div>
        </MatrixColumnHighlight>
      </div>
    );
  };

  const showUnmanagedBanner =
    nUnmanaged > 0 && dismissedUnmanaged !== nUnmanaged && nInstalled > 0;
  const showUpdateRepoFailBanner =
    updateRepoFailures.length > 0 && dismissedRepoFailAt !== updatesCheckedAt;
  const showMissingBanner = nMissing > 0 && dismissedMissing !== nMissing;
  const showNotices =
    showUnmanagedBanner || showUpdateRepoFailBanner || showMissingBanner;
  const showInstalledToolbar = loadOk && nInstalled > 0;

  const removeMissingTargets =
    confirm?.kind === "removeMissing"
      ? installedSkills.filter((skill) => confirm.ids.includes(skill.id))
      : [];
  const uninstallTargets =
    confirm?.kind === "uninstall"
      ? installedSkills.filter((skill) => confirm.ids.includes(skill.id))
      : [];
  const nUninstallMissing = uninstallTargets.filter((skill) =>
    missingIdSet.has(skill.id),
  ).length;

  return (
    <>
      {header}
      <div id="main-content" className="flex min-h-0 flex-1 flex-col">
        <div className="shrink-0 px-6 pt-1">{viewTabs}</div>
        {/* 仓库与 skills.sh 打开过就一直挂着，切回来不重新加载；不在看的那段只是隐藏 */}
        {reposMounted && (
          <div
            className={cn(
              "min-h-0 flex-1 flex-col",
              view === "repos" ? "flex" : "hidden",
            )}
          >
            <SkillsPage
              key={`repos:${discoverQuery}`}
              source="repos"
              initialQuery={discoverQuery}
              visibleAppIds={appIds}
              installTargets={targets}
              onInstallTargetsChange={setTargets}
              installTo={installTo}
              onShowInstalled={showInstalled}
              onOpenRepoManager={() => setRepoManagerOpen(true)}
              onOpenSkillsSh={() => setView("skillssh")}
              onEnableFailures={recordEnableFailures}
            />
          </div>
        )}
        {skillsShMounted && (
          <div
            className={cn(
              "min-h-0 flex-1 flex-col",
              view === "skillssh" ? "flex" : "hidden",
            )}
          >
            <SkillsPage
              source="skillssh"
              visibleAppIds={appIds}
              installTargets={targets}
              onInstallTargetsChange={setTargets}
              installTo={installTo}
              onShowInstalled={showInstalled}
              onOpenRepoManager={() => setRepoManagerOpen(true)}
              onEnableFailures={recordEnableFailures}
              onSkillsShRefreshChange={handleSkillsShRefreshChange}
            />
          </div>
        )}
        {subagentsMounted && (
          <div
            className={cn(
              "min-h-0 flex-1 flex-col",
              view === "subagents" ? "flex" : "hidden",
            )}
          >
            <SubagentsPanel
              active={view === "subagents"}
              onRefreshChange={handleSubagentsRefreshChange}
              onInteractionBlockedChange={setSubagentsBlocked}
            />
          </div>
        )}
        <div
          className={cn(
            "min-h-0 flex-1 flex-col",
            view === "installed" ? "flex" : "hidden",
          )}
        >
          {/* 统一单行平铺工具栏（min-h-14 可换行，对齐 MCP / Plugins / 仓库）：
              左边搜索、筛选、激活标签和计数常驻（多选时也保留，支持连续搜索勾选）；
              右边优先显示更新进度，其次批量操作，否则有更新时显示「全部更新」 */}
          {showInstalledToolbar && (
            <div className="flex min-h-14 shrink-0 flex-wrap items-center gap-x-3 gap-y-2 px-6 py-2">
              <MatrixSearch
                className="w-[320px] min-w-[180px] shrink"
                value={searchQuery}
                onValueChange={setSearchQuery}
                placeholder={t("skillsPage.searchPlaceholder")}
                ariaLabel={t("skills.installedSearchAriaLabel")}
                status={
                  normalizedQuery
                    ? t("appMatrix.found", {
                        count: filteredSkills.length,
                      })
                    : ""
                }
              />
              <InstalledFilterMenu
                active={filtersActive}
                statusItems={(
                  ["all", "updates", "none", "hidden"] as StatusFilter[]
                ).map((value) => ({
                  key: value,
                  label: statusLabel(value),
                  count: value === "hidden" ? hiddenSkillCount : undefined,
                  checked: statusFilter === value,
                  onSelect: () => setStatusFilter(value),
                }))}
                sourceItems={[
                  {
                    key: "all",
                    label: t("skillsPage.filter.all"),
                    checked: sourceFilter === "all",
                    onSelect: () => setSourceFilter("all"),
                  },
                  ...sourceOptions.map(([key, count]) => ({
                    key,
                    label: sourceLabel(key),
                    mono: key !== "local",
                    count,
                    checked: sourceFilter === key,
                    onSelect: () => setSourceFilter(key),
                  })),
                ]}
              />
              {statusFilter !== "all" && (
                <span className="inline-flex h-6 shrink-0 items-center gap-1 rounded-control bg-subtle px-2 text-caption text-fg-1">
                  <span>{statusLabel(statusFilter)}</span>
                  <button
                    type="button"
                    aria-label={t("skillsPage.clearFilters")}
                    onClick={() => setStatusFilter("all")}
                    className="rounded-sm text-fg-3 transition-colors hover:text-fg-1"
                  >
                    <X className="h-3 w-3" strokeWidth={2} />
                  </button>
                </span>
              )}
              {sourceFilter !== "all" && (
                <span className="inline-flex h-6 shrink-0 items-center gap-1 rounded-control bg-subtle px-2 text-caption text-fg-1">
                  <span
                    className={cn(
                      "max-w-[140px] truncate",
                      sourceFilter !== "local" && "font-mono",
                    )}
                  >
                    {sourceLabel(sourceFilter)}
                  </span>
                  <button
                    type="button"
                    aria-label={t("skillsPage.clearFilters")}
                    onClick={() => setSourceFilter("all")}
                    className="rounded-sm text-fg-3 transition-colors hover:text-fg-1"
                  >
                    <X className="h-3 w-3" strokeWidth={2} />
                  </button>
                </span>
              )}
              {statusFilter !== "hidden" && hiddenSkillCount > 0 && (
                <button
                  type="button"
                  onClick={() => setStatusFilter("hidden")}
                  className="inline-flex h-6 shrink-0 items-center gap-1 rounded-control bg-subtle px-2 text-caption text-fg-2 transition-colors hover:text-fg-1"
                >
                  <EyeOff className="h-3 w-3" strokeWidth={1.75} />
                  {ct(
                    "skills.filter.hiddenCount",
                    `Hidden (${hiddenSkillCount})`,
                    `Đã ẩn (${hiddenSkillCount})`,
                    { count: hiddenSkillCount },
                  )}
                </button>
              )}
              <span className="shrink-0 whitespace-nowrap text-caption tabular-nums text-fg-2">
                {filteredSkills.length === nInstalled
                  ? nInstalled === 1
                    ? t("skillsPage.countOne", { count: nInstalled })
                    : t("skillsPage.count", { count: nInstalled })
                  : t("skillsPage.countFiltered", {
                      shown: filteredSkills.length,
                      count: nInstalled,
                    })}
              </span>
              {catalog.isVi &&
                (untranslatedInstalledItems.length > 0 ||
                  catalog.loadingTranslate) && (
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    disabled={catalog.loadingTranslate}
                    onClick={() => {
                      let batch: CatalogItem[] = [];
                      if (shouldVirtualize) {
                        for (const virtualRow of rowVirtualizer.getVirtualItems()) {
                          const skill = filteredSkills[virtualRow.index];
                          if (!skill) continue;
                          const key = catalogKey.skill(skill.id);
                          const item: CatalogItem = {
                            key,
                            description: skill.description ?? "",
                            github: buildCatalogGithubRef(
                              skill.repoOwner,
                              skill.repoName,
                              skill.directory,
                              skill.repoBranch,
                            ),
                          };
                          if (
                            shouldFetchCatalogItem(
                              catalog.entries[key],
                              item,
                              true,
                            )
                          ) {
                            batch.push(item);
                          }
                        }
                      }
                      if (batch.length === 0) {
                        batch = untranslatedInstalledItems.slice(
                          0,
                          MANUAL_TRANSLATE_BATCH_LIMIT,
                        );
                      } else if (batch.length > MANUAL_TRANSLATE_BATCH_LIMIT) {
                        batch = batch.slice(0, MANUAL_TRANSLATE_BATCH_LIMIT);
                      }
                      void catalog.translateItems(batch);
                    }}
                    className="shrink-0"
                  >
                    {catalog.loadingTranslate ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <Languages className="h-3.5 w-3.5" strokeWidth={1.75} />
                    )}
                    {catalog.loadingTranslate
                      ? ct("catalog.translating", "Translating…", "Đang dịch…")
                      : ct(
                          "catalog.translateCount",
                          `Translate (${untranslatedInstalledItems.length})`,
                          `Dịch (${untranslatedInstalledItems.length})`,
                          { count: untranslatedInstalledItems.length },
                        )}
                  </Button>
                )}
              <div className="flex-1" />
              {syncStatus && (
                <div className="flex shrink-0 items-center gap-2 rounded-control border border-border bg-subtle/40 px-2.5 py-1">
                  <label className="flex cursor-pointer items-center gap-1.5 text-caption text-fg-2">
                    <Switch
                      size="sm"
                      checked={syncStatus.autoSync}
                      disabled={
                        controlsDisabled || setAutoSyncMutation.isPending
                      }
                      aria-label={ct(
                        "skills.sync.autoSyncAria",
                        "Auto-sync skills to installed apps",
                        "Tự động đồng bộ skill tới ứng dụng đã cài",
                      )}
                      onCheckedChange={(checked) =>
                        void handleToggleAutoSync(checked)
                      }
                    />
                    <span className="whitespace-nowrap">
                      {ct(
                        "skills.sync.autoSync",
                        "Auto-sync",
                        "Tự động đồng bộ",
                      )}
                    </span>
                  </label>
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="h-6 px-2 text-caption"
                    disabled={controlsDisabled || syncNowMutation.isPending}
                    onClick={() => void handleSyncNow()}
                  >
                    {syncNowMutation.isPending ? (
                      <Loader2 className="h-3 w-3 animate-spin" />
                    ) : (
                      <RefreshCw className="h-3 w-3" strokeWidth={2} />
                    )}
                    {ct("skills.sync.syncNow", "Sync now", "Đồng bộ ngay")}
                  </Button>
                  {syncStatus.installedApps.length > 0 && (
                    <span
                      title={syncStatus.installedApps
                        .map((app) => APP_DISPLAY_NAME[app as AppId] ?? app)
                        .join(listSeparator)}
                      className="hidden whitespace-nowrap text-[11px] text-fg-3 xl:inline"
                    >
                      {ct(
                        "skills.sync.installedTargets",
                        `${syncStatus.installedApps.length} targets`,
                        `${syncStatus.installedApps.length} đích`,
                        { count: syncStatus.installedApps.length },
                      )}
                    </span>
                  )}
                </div>
              )}
              {updateProgress ? (
                <Button
                  type="button"
                  variant="neutral"
                  size="regular"
                  className="shrink-0"
                  disabled
                >
                  <Loader2 className="h-4 w-4 animate-spin" />
                  {t("skillsPage.updatingProgress", {
                    done: Math.min(
                      updateProgress.done + 1,
                      updateProgress.total,
                    ),
                    total: updateProgress.total,
                  })}
                </Button>
              ) : selectionActive ? (
                <div className="flex shrink-0 flex-wrap items-center gap-0.5">
                  <span className="shrink-0 whitespace-nowrap pe-2 text-body font-medium tabular-nums">
                    {t("skillsPage.bulk.selected", { count: selected.size })}
                  </span>
                  <AppMenuButton
                    label={t("skillsPage.bulk.enableTo")}
                    ariaLabel={t("skillsPage.bulk.enableToAria", {
                      count: selected.size,
                    })}
                    apps={appIds}
                    disabled={controlsDisabled}
                    onPick={(app) => handleSelectionToggle(app, true)}
                  />
                  <AppMenuButton
                    label={t("skillsPage.bulk.disable")}
                    ariaLabel={t("skillsPage.bulk.disableAria", {
                      count: selected.size,
                    })}
                    apps={appIds}
                    disabled={controlsDisabled}
                    onPick={(app) => handleSelectionToggle(app, false)}
                  />
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="px-2"
                    disabled={controlsDisabled}
                    onClick={() => void handleUpdateSelected()}
                  >
                    {t("skills.update")}
                  </Button>
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="px-2 text-danger-text hover:text-danger-text"
                    disabled={controlsDisabled}
                    onClick={() => askUninstall([...selected])}
                  >
                    {t("skillsPage.bulk.uninstall")}
                  </Button>
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="shrink-0 px-2 text-fg-2"
                    onClick={() => setSelected(new Set())}
                  >
                    {t("common.cancel")}
                  </Button>
                </div>
              ) : nUpdates > 0 && !isCheckingUpdates ? (
                <Button
                  type="button"
                  variant="neutral"
                  size="regular"
                  className="shrink-0"
                  disabled={controlsDisabled}
                  onClick={() => setConfirm({ kind: "updateAll" })}
                >
                  <ArrowUpCircle className="h-4 w-4" strokeWidth={2} />
                  {t("skillsPage.updateAllCount", { count: nUpdates })}
                </Button>
              ) : null}
            </div>
          )}

          <NoticeSlot
            className={cn(
              showNotices && "px-6 pb-3",
              showNotices && !showInstalledToolbar && "pt-3",
            )}
          >
            {syncStatusError && (
              <Notice
                tone="warning"
                title={ct(
                  "skills.sync.statusError",
                  "Could not load skill sync status",
                  "Không thể tải trạng thái đồng bộ skill",
                )}
                actions={
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    onClick={() => void refetchSyncStatus()}
                  >
                    {t("common.retry")}
                  </Button>
                }
              >
                {extractErrorMessage(syncStatusErrorValue) ||
                  String(syncStatusErrorValue)}
              </Notice>
            )}
            {showUpdateRepoFailBanner && (
              <Notice
                tone="warning"
                title={t("skillsPage.repoFail.title", {
                  count: updateRepoFailures.length,
                  repos: describeRepoFailures(updateRepoFailures, t),
                })}
                actions={
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    disabled={controlsDisabled}
                    onClick={() => void handleCheckUpdates()}
                  >
                    {t("common.retry")}
                  </Button>
                }
                onDismiss={() => setDismissedRepoFailAt(updatesCheckedAt)}
                dismissLabel={t("skillsPage.banner.close")}
              >
                {t("skillsPage.repoFail.updatesBody")}
              </Notice>
            )}
            {showMissingBanner && (
              <Notice
                tone="warning"
                title={t("skillsPage.missing.title", { count: nMissing })}
                actions={
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    disabled={controlsDisabled}
                    onClick={() => {
                      if (writeLockRef.current || interactionBlocked) return;
                      setConfirm({
                        kind: "removeMissing",
                        ids: missingSkills.map((skill) => skill.id),
                      });
                    }}
                  >
                    {t("skillsPage.missing.review")}
                  </Button>
                }
                onDismiss={() => setDismissedMissing(nMissing)}
                dismissLabel={t("skillsPage.banner.close")}
              >
                {t("skillsPage.missing.body")}
              </Notice>
            )}
            {showUnmanagedBanner && (
              <Notice
                title={t("skillsPage.banner.unmanaged", {
                  count: nUnmanaged,
                })}
                actions={
                  <>
                    <Button
                      type="button"
                      variant="quiet"
                      size="compact"
                      disabled={controlsDisabled}
                      onClick={() => void handleOpenImport()}
                    >
                      {t("skillsPage.banner.reviewImport")}
                    </Button>
                    <Button
                      type="button"
                      variant="quiet"
                      size="compact"
                      className="text-fg-2"
                      onClick={() => setDismissedUnmanaged(nUnmanaged)}
                    >
                      {t("skillsPage.banner.ignore")}
                    </Button>
                  </>
                }
              />
            )}
          </NoticeSlot>

          <div
            className={cn(
              "flex min-h-0 flex-1 flex-col px-6 pb-5",
              !showInstalledToolbar && !showNotices && "pt-3",
            )}
          >
            {renderInstalledBody()}
          </div>
        </div>
      </div>

      <V7ConfirmDialog
        open={confirm?.kind === "uninstall"}
        // 卸载前会备份、能从备份恢复：可恢复操作，不用红色确认键
        danger={false}
        title={
          uninstallTargets.length === 1
            ? t("skillsPage.confirm.uninstallOne", {
                name: uninstallTargets[0].name,
              })
            : t("skillsPage.confirm.uninstallMany", {
                count: uninstallTargets.length,
              })
        }
        body={
          <>
            {t("skillsPage.confirm.uninstallBody", { path: BACKUP_DIR })}
            {nUninstallMissing > 0 && (
              <>
                {" "}
                {t("skillsPage.missing.uninstallNote", {
                  count: nUninstallMissing,
                })}
              </>
            )}
          </>
        }
        confirmLabel={
          uninstallTargets.length === 1
            ? t("skills.uninstall")
            : t("skillsPage.confirm.uninstallManyButton", {
                count: uninstallTargets.length,
              })
        }
        pending={writePending}
        onConfirm={() =>
          confirm?.kind === "uninstall" && void uninstallIds(confirm.ids)
        }
        onCancel={() => setConfirm(null)}
      />

      <V7ConfirmDialog
        open={confirm?.kind === "removeMissing"}
        title={
          removeMissingTargets.length === 1
            ? t("skillsPage.missing.confirmTitleOne", {
                name: removeMissingTargets[0].name,
              })
            : t("skillsPage.missing.confirmTitle", {
                count: removeMissingTargets.length,
              })
        }
        body={t("skillsPage.missing.confirmBody")}
        details={
          <ul
            aria-label={t("skillsPage.missing.listAria")}
            className="max-h-60 divide-y divide-border overflow-y-auto rounded-control border border-border"
          >
            {removeMissingTargets.map((skill) => (
              <li
                key={skill.id}
                className="truncate px-3 py-2 text-body font-medium text-fg-1"
              >
                {skill.name}
              </li>
            ))}
          </ul>
        }
        confirmLabel={t("skillsPage.missing.confirmButton")}
        pending={writePending}
        onConfirm={() =>
          confirm?.kind === "removeMissing" && void removeMissing(confirm.ids)
        }
        onCancel={() => setConfirm(null)}
      />

      <V7ConfirmDialog
        open={confirm?.kind === "updateAll"}
        danger={false}
        title={t("skillsPage.confirm.updateAll", { count: nUpdates })}
        body={t("skillsPage.confirm.updateBody", { path: BACKUP_DIR })}
        details={
          <ul
            aria-label={t("skillsPage.confirm.updateListAria")}
            className="max-h-60 divide-y divide-border overflow-y-auto rounded-control border border-border"
          >
            {applicableSkillUpdates.map((update) => {
              const skill = installedSkills.find(
                (item) => item.id === update.id,
              );
              const repo =
                skill?.repoOwner && skill.repoName
                  ? `${skill.repoOwner}/${skill.repoName}`
                  : null;
              return (
                <li
                  key={update.id}
                  className="flex items-baseline gap-2 px-3 py-2 text-body"
                >
                  <span className="min-w-0 truncate font-medium text-fg-1">
                    {skill?.name ?? update.name}
                  </span>
                  {repo && skill && (
                    // 和列表行的来源链接一样：有 README 地址开 README，否则开仓库首页
                    <button
                      type="button"
                      onClick={() => void openDocs(skill)}
                      className="ms-auto shrink-0 rounded-sm font-mono text-caption text-fg-3 underline decoration-border-strong underline-offset-[3px] hover:text-fg-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      {repo}
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        }
        confirmLabel={t("skillsPage.confirm.updateAllButton", {
          count: nUpdates,
        })}
        pending={writePending || isUpdatingMany}
        onConfirm={() =>
          void updateIds(
            applicableSkillUpdates.map((update) => update.id),
            true,
          )
        }
        onCancel={() => setConfirm(null)}
      />

      {importOpen && unmanagedSkills && (
        <SkillImportDialog
          skills={unmanagedSkills}
          visibleAppIds={appIds}
          isImporting={importMutation.isPending}
          onImport={(imports) => void handleImport(imports)}
          onClose={() => setImportOpen(false)}
        />
      )}

      <SkillRestoreDialog
        open={restoreOpen}
        backups={skillBackups}
        isLoading={isFetchingSkillBackups}
        isRestoring={restoreBackupMutation.isPending}
        isDeleting={deleteBackupMutation.isPending}
        targetsLabel={names(targets)}
        onRestore={(backupId) => void handleRestoreFromBackup(backupId)}
        onDelete={(backup) => {
          if (checkUpdatesLockRef.current || writeLockRef.current) return;
          setConfirm({ kind: "deleteBackup", backup });
        }}
        onClose={() => setRestoreOpen(false)}
      />

      <V7ConfirmDialog
        open={confirm?.kind === "deleteBackup"}
        title={t("skills.restoreFromBackup.deleteConfirmTitle")}
        body={
          confirm?.kind === "deleteBackup"
            ? t("skills.restoreFromBackup.deleteConfirmMessage", {
                name: confirm.backup.skill.name,
              })
            : ""
        }
        confirmLabel={t("skills.restoreFromBackup.delete")}
        pending={writePending}
        onConfirm={() =>
          confirm?.kind === "deleteBackup" &&
          void confirmDeleteBackup(confirm.backup)
        }
        onCancel={() => setConfirm(null)}
      />

      <V7ConfirmDialog
        open={confirm?.kind === "deletePermanently"}
        danger
        title={ct(
          "skills.deletePermanent.title",
          "Permanently delete skill?",
          "Xóa vĩnh viễn skill?",
        )}
        body={ct(
          "skills.deletePermanent.body",
          "This deletes the skill files immediately without creating a backup and cannot be undone.",
          "Thao tác này xóa ngay tệp skill mà không tạo bản sao lưu và không thể hoàn tác.",
        )}
        confirmLabel={ct(
          "skills.deletePermanent.confirm",
          "Delete permanently",
          "Xóa vĩnh viễn",
        )}
        pending={writePending}
        onConfirm={() =>
          confirm?.kind === "deletePermanently" &&
          void confirmPermanentDelete(confirm.id)
        }
        onCancel={() => setConfirm(null)}
      />

      <SkillEditorDialog
        open={editorState.open}
        skillId={editorState.skillId}
        initialName={editorState.initialName}
        app={
          (editorState.skillId &&
            installedSkills.find((s) => s.id === editorState.skillId) &&
            appIds.find(
              (app) =>
                installedSkills.find((s) => s.id === editorState.skillId)!.apps[
                  app
                ],
            )) ||
          appIds[0] ||
          "claude"
        }
        catalogKey={
          editorState.skillId
            ? catalogKey.skill(editorState.skillId)
            : undefined
        }
        catalogEntry={
          editorState.skillId
            ? catalog.entries[catalogKey.skill(editorState.skillId)]
            : undefined
        }
        onSaveNote={catalog.saveNote}
        pluginNames={
          editorState.skillId
            ? (syncEntryMap.get(editorState.skillId)?.pluginNames ?? [])
            : []
        }
        onOpenPlugins={onOpenPlugins}
        onClose={() => setEditorState({ open: false, skillId: null })}
      />

      <SkillUpdatePreviewDialog
        open={updatePreviewQueue.length > 0}
        queue={updatePreviewQueue}
        onClose={() => setUpdatePreviewQueue([])}
      />

      <SkillsStorageSheet open={storageOpen} onOpenChange={setStorageOpen} />

      {repoManagerOpen && (
        <RepoManagerContainer onClose={() => setRepoManagerOpen(false)} />
      )}

      {aiSkill && (
        <CatalogAiPane
          open={aiSkill !== null}
          onOpenChange={(open) => {
            if (!open) setAiSkill(null);
          }}
          title={aiSkill.name}
          markdown={aiSkillMarkdown}
          app={appIds.find((app) => aiSkill.apps[app]) ?? appIds[0] ?? "claude"}
          onLoadMarkdown={() => skillEditorApi.readFile(aiSkill.id, "SKILL.md")}
          sourceHint={aiSkillLoadError ?? undefined}
          catalogKey={catalogKey.skill(aiSkill.id)}
          entry={catalog.entries[catalogKey.skill(aiSkill.id)]}
          onSaveNote={catalog.saveNote}
        />
      )}
    </>
  );
};

UnifiedSkillsPanel.displayName = "UnifiedSkillsPanel";

// ─── 已安装的一行 ────────────────────────────────────────────────────────
interface InstalledRowProps {
  skill: InstalledSkill;
  virtualStart?: number;
  syncEntry?: SkillSyncEntry;
  autoSyncActive: boolean;
  pluginNames: string[];
  pluginApps: string[];
  excludedApps: string[];
  onOpenPlugins?: () => void;
  onEdit: () => void;
  onToggleHidden: (hidden: boolean) => void;
  onDeletePermanently: () => void;
  catalogKey: string;
  catalogEntry?: CatalogEntry;
  isVi: boolean;
  isTranslating: boolean;
  translateError?: string;
  onSaveNote: (key: string, note: string | null) => Promise<unknown>;
  onTranslate: () => void;
  onRetryTranslate: () => void;
  onOpenAi: () => void;
  first: boolean;
  appIds: AppId[];
  checked: boolean;
  hasUpdate: boolean;
  isUpdating: boolean;
  highlighted: boolean;
  /** 闪烁结束后清掉，下次跳到同一行还能再闪 */
  onHighlightDone: () => void;
  fails: Record<string, WriteFailure>;
  disabled: boolean;
  sourceText: string;
  onPick: (checked: boolean) => void;
  /** 主副本已经不在，只剩记录 */
  missing: boolean;
  onCell: (app: AppId) => void;
  onOpenSource: () => void;
  onFixSync: () => void;
  onUpdate: () => void;
  onOpenDocs: () => void;
  onCopyName: () => void;
  onOpenDir: () => void;
  onUninstall: () => void;
}

const InstalledRow = React.memo(function InstalledRow({
  skill,
  virtualStart,
  syncEntry,
  autoSyncActive,
  pluginNames,
  pluginApps,
  excludedApps,
  onOpenPlugins,
  onEdit,
  onToggleHidden,
  onDeletePermanently,
  catalogKey: rowCatalogKey,
  catalogEntry,
  isVi,
  isTranslating,
  translateError,
  onSaveNote,
  onTranslate,
  onRetryTranslate,
  onOpenAi,
  first,
  appIds,
  checked,
  hasUpdate,
  missing,
  isUpdating,
  highlighted,
  onHighlightDone,
  fails,
  disabled,
  sourceText,
  onPick,
  onCell,
  onOpenSource,
  onFixSync,
  onUpdate,
  onOpenDocs,
  onCopyName,
  onOpenDir,
  onUninstall,
}: InstalledRowProps) {
  const { t } = useTranslation();
  const { ct } = useCatalogText();
  const enabled = APP_IDS_WITH.skills.some(
    (app) => skill.apps[app] || pluginApps.includes(app),
  );
  const isPlugin = isPluginEntry(syncEntry);
  const isHidden = Boolean(syncEntry?.hidden);
  const isLocalOverride = Boolean(syncEntry?.localOverride);
  const failedApp = appIds.find((app) => fails[failKey(skill.id, app)]);
  const failure = failedApp ? fails[failKey(skill.id, failedApp)] : undefined;
  const failId = `sk-fail-${skill.id}`;
  const hasRepo = Boolean(skill.repoOwner && skill.repoName);

  return (
    <li
      id={`sk-row-${skill.id}`}
      tabIndex={-1}
      style={
        virtualStart !== undefined
          ? { transform: `translateY(${virtualStart}px)` }
          : undefined
      }
      className={cn(
        "group flex h-14 items-center pe-2 outline-none transition-colors duration-150 hover:bg-subtle",
        virtualStart !== undefined ? "absolute inset-x-0 top-0" : "relative",
        !first && "border-t border-border",
        // 黄色垫在内容下面的一层，靠它的透明度闪
        highlighted &&
          "isolate before:pointer-events-none before:absolute before:inset-0 before:-z-10 before:bg-warning-soft before:opacity-0 before:content-[''] before:animate-row-flash motion-reduce:before:animate-row-fade",
      )}
      onAnimationEnd={(event) => {
        if (highlighted && event.target === event.currentTarget) {
          onHighlightDone();
        }
      }}
    >
      {/* 横向滚动时这一块钉在左边，自带底色盖住滚过去的应用列；
          底色会挡住行上的闪烁层，所以这里自己再垫一层同步闪 */}
      <div
        className={cn(
          "sticky left-0 z-[1] flex min-w-0 flex-1 items-center self-stretch bg-surface ps-2 transition-colors duration-150 group-hover:bg-subtle",
          highlighted &&
            "isolate before:pointer-events-none before:absolute before:inset-0 before:-z-10 before:bg-warning-soft before:opacity-0 before:content-[''] before:animate-row-flash motion-reduce:before:animate-row-fade",
        )}
      >
        <span className="flex w-6 shrink-0 justify-center">
          <input
            type="checkbox"
            // 勾选框一直显示，不等悬停（批量操作入口要看得见）
            className="ui-checkbox"
            aria-label={t("skillsPage.selectAria", { name: skill.name })}
            checked={checked}
            onChange={(event) => onPick(event.target.checked)}
          />
        </span>
        <div className="ms-2 flex min-w-0 flex-1 flex-col pe-3">
          <div className="flex min-w-0 items-center gap-1.5">
            <button
              type="button"
              onClick={onCopyName}
              className="min-w-0 cursor-copy truncate text-start text-body font-medium hover:text-fg-1 hover:underline hover:underline-offset-[3px]"
            >
              {skill.name}
            </button>
            {hasRepo ? (
              <button
                type="button"
                onClick={onOpenSource}
                title={sourceText}
                className="min-w-0 shrink truncate font-mono text-caption text-fg-3 hover:text-fg-1 hover:underline hover:underline-offset-[3px]"
              >
                {sourceText}
              </button>
            ) : (
              <span className="shrink-0 text-caption text-fg-3">
                {sourceText}
              </span>
            )}
            {/* 「可更新」本身就是更新按钮，不用再去「⋯」里找 */}
            {hasUpdate && (
              <HoverTip content={t("skills.update")}>
                <button
                  type="button"
                  aria-label={t("skillsPage.rowUpdateAria", {
                    name: skill.name,
                  })}
                  disabled={disabled || isUpdating}
                  onClick={onUpdate}
                  className="inline-flex h-[18px] shrink-0 items-center gap-0.5 whitespace-nowrap rounded-full border border-transparent bg-warning-soft px-1.5 text-badge font-medium text-warning-text transition-colors duration-150 hover:border-warning focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-60"
                >
                  {isUpdating ? (
                    <Loader2 className="h-3 w-3 animate-spin" />
                  ) : (
                    <ArrowUpCircle className="h-3 w-3" strokeWidth={2} />
                  )}
                  {t("skills.updateAvailable")}
                </button>
              </HoverTip>
            )}
            {isPlugin && (
              <HoverTip
                content={
                  pluginNames.length > 0
                    ? ct(
                        "skills.plugin.badgeTipNamed",
                        `Provided by plugin: ${pluginNames.join(", ")}`,
                        `Được cung cấp bởi plugin: ${pluginNames.join(", ")}`,
                        { plugins: pluginNames.join(", ") },
                      )
                    : ct(
                        "skills.plugin.badgeTip",
                        "Provided by an enabled plugin",
                        "Được cung cấp bởi một plugin đang bật",
                      )
                }
              >
                <span className="inline-flex h-[18px] shrink-0 items-center gap-0.5 whitespace-nowrap rounded-full bg-subtle px-1.5 text-badge font-medium text-fg-2">
                  <Puzzle className="h-3 w-3" strokeWidth={1.75} />
                  {pluginNames[0] ??
                    ct("skills.plugin.badge", "Plugin", "Plugin")}
                </span>
              </HoverTip>
            )}
            {isLocalOverride && (
              <span className="inline-flex h-[18px] shrink-0 items-center whitespace-nowrap rounded-full bg-warning-soft px-1.5 text-badge font-medium text-warning-text">
                {ct(
                  "skills.editor.localOverrideBadge",
                  "Local Override",
                  "Ghi đè cục bộ",
                )}
              </span>
            )}
            {isHidden && (
              <NeutralBadge>
                {ct("skills.plugin.hiddenBadge", "Hidden", "Đã ẩn")}
              </NeutralBadge>
            )}
            {missing && (
              <NeutralBadge>{t("skillsPage.missing.badge")}</NeutralBadge>
            )}
            {!enabled && <NeutralBadge>{t("mcpPage.notEnabled")}</NeutralBadge>}
          </div>
          {/* 写入失败时整行第二行换成失败原因：接在描述后面会先被截掉 */}
          {failure && failedApp ? (
            <div className="flex min-w-0 whitespace-nowrap text-caption text-warning-text">
              <span
                id={failId}
                className="min-w-0 truncate"
                title={failure.error}
              >
                {t("skillsPage.rowFail", {
                  app: APP_DISPLAY_NAME[failedApp],
                  error: failure.error,
                })}
              </span>
              <span aria-hidden="true" className="shrink-0">
                &nbsp;·&nbsp;
              </span>
              <button
                type="button"
                aria-describedby={failId}
                onClick={onFixSync}
                className="shrink-0 underline underline-offset-[3px]"
              >
                {t("skillsPage.fixSync")}
              </button>
            </div>
          ) : (
            <CatalogDescription
              catalogKey={rowCatalogKey}
              itemLabel={skill.name}
              entry={catalogEntry}
              fallbackDescription={skill.description}
              isVi={isVi}
              isTranslating={isTranslating}
              error={translateError}
              onSaveNote={onSaveNote}
              onTranslate={onTranslate}
              onRetry={onRetryTranslate}
            />
          )}
        </div>
      </div>
      <div className="flex shrink-0">
        {appIds.map((app) => {
          const fail = fails[failKey(skill.id, app)];
          const suppliedByPlugin = pluginApps.includes(app);
          const excludedException =
            autoSyncActive && !suppliedByPlugin && excludedApps.includes(app);
          const on = Boolean(skill.apps[app]) || suppliedByPlugin;
          const state = fail ? "fail" : on ? "on" : "off";
          if (suppliedByPlugin) {
            const label = ct(
              "skills.plugin.cellLabel",
              `${skill.name} · ${APP_DISPLAY_NAME[app]}: provided by plugin`,
              `${skill.name} · ${APP_DISPLAY_NAME[app]}: cung cấp bởi plugin`,
              { name: skill.name, app: APP_DISPLAY_NAME[app] },
            );
            return (
              <span
                key={app}
                className="flex w-9 shrink-0 items-center justify-center"
              >
                <HoverTip content={label}>
                  <button
                    type="button"
                    disabled
                    aria-disabled="true"
                    aria-label={label}
                    data-plugin-managed="true"
                    className="flex h-7 w-7 cursor-not-allowed items-center justify-center rounded-control text-fg-2 opacity-75"
                  >
                    <span className="flex h-4 w-4 items-center justify-center rounded-[4px] border-[1.5px] border-border-strong bg-subtle">
                      <Puzzle className="h-2.5 w-2.5" strokeWidth={2} />
                    </span>
                  </button>
                </HoverTip>
              </span>
            );
          }
          const cellLabel = excludedException
            ? ct(
                "skills.sync.excludedCellLabel",
                `${t(`appMatrix.cell.${state}`, {
                  name: skill.name,
                  app: APP_DISPLAY_NAME[app],
                })} (excluded from auto-sync)`,
                `${t(`appMatrix.cell.${state}`, {
                  name: skill.name,
                  app: APP_DISPLAY_NAME[app],
                })} (ngoại lệ tự động đồng bộ)`,
              )
            : t(`appMatrix.cell.${state}`, {
                name: skill.name,
                app: APP_DISPLAY_NAME[app],
              });
          return (
            <span
              key={app}
              data-excluded-exception={excludedException ? "true" : undefined}
              className={cn(
                "relative flex w-9 shrink-0 justify-center",
                excludedException &&
                  "after:pointer-events-none after:absolute after:right-1.5 after:top-1 after:h-1.5 after:w-1.5 after:rounded-full after:bg-warning",
              )}
            >
              <MatrixCell
                app={app}
                state={state}
                disabled={disabled}
                label={cellLabel}
                onClick={() => onCell(app)}
              />
            </span>
          );
        })}
      </div>
      {/* 行尾「⋯」：编辑、AI、文档、目录、隐藏/卸载/永久删除 */}
      <div className="flex w-16 shrink-0 items-center justify-end gap-0.5">
        <HoverTip content={ct("skills.editor.editButton", "Edit", "Sửa")}>
          <Button
            type="button"
            variant="quiet"
            size="icon-compact"
            aria-label={ct(
              "skills.editor.rowEditAria",
              `Edit ${skill.name}`,
              `Chỉnh sửa ${skill.name}`,
              { name: skill.name },
            )}
            disabled={disabled}
            onClick={onEdit}
          >
            <Pencil className="h-[14px] w-[14px]" strokeWidth={1.5} />
          </Button>
        </HoverTip>
        <DropdownMenu>
          <HoverTip content={t("common.more")}>
            <DropdownMenuTrigger asChild>
              <Button
                type="button"
                variant="quiet"
                size="icon-compact"
                aria-label={t("skillsPage.rowMoreAria", { name: skill.name })}
                disabled={disabled}
              >
                <MoreHorizontal
                  className="h-[15px] w-[15px]"
                  strokeWidth={1.5}
                />
              </Button>
            </DropdownMenuTrigger>
          </HoverTip>
          <DropdownMenuContent align="end" className="min-w-[200px]">
            <DropdownMenuItem onSelect={onEdit}>
              {ct("skills.editor.menuEdit", "Edit skill…", "Chỉnh sửa skill…")}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={onOpenAi}>
              {ct(
                "catalog.ai.menuItem",
                "AI Translate / Explain…",
                "AI dịch / giải thích…",
              )}
            </DropdownMenuItem>
            {(skill.readmeUrl || hasRepo) && (
              <DropdownMenuItem onSelect={onOpenDocs}>
                {t("mcpPage.openDocs")}
              </DropdownMenuItem>
            )}
            <DropdownMenuItem onSelect={onOpenDir}>
              {t("skillsPage.openDir")}
            </DropdownMenuItem>
            {isPlugin && onOpenPlugins && (
              <DropdownMenuItem onSelect={onOpenPlugins}>
                <Puzzle className="h-3.5 w-3.5" strokeWidth={1.75} />
                {ct("skills.plugin.openPlugins", "Open Plugins", "Mở Plugins")}
              </DropdownMenuItem>
            )}
            <DropdownMenuSeparator />
            {isPlugin ? (
              <DropdownMenuItem onSelect={() => onToggleHidden(!isHidden)}>
                {isHidden ? (
                  <>
                    <Eye className="h-3.5 w-3.5" strokeWidth={1.75} />
                    {ct("skills.plugin.unhide", "Show skill", "Hiện lại skill")}
                  </>
                ) : (
                  <>
                    <EyeOff className="h-3.5 w-3.5" strokeWidth={1.75} />
                    {ct("skills.plugin.hide", "Hide skill", "Ẩn skill")}
                  </>
                )}
              </DropdownMenuItem>
            ) : (
              <>
                <DropdownMenuItem
                  className="text-danger-text focus:text-danger-text"
                  onSelect={onUninstall}
                >
                  {t("skillsPage.uninstallEllipsis")}
                </DropdownMenuItem>
                <DropdownMenuItem
                  className="text-danger-text focus:text-danger-text"
                  onSelect={onDeletePermanently}
                >
                  {ct(
                    "skills.deletePermanent.menuItem",
                    "Delete permanently…",
                    "Xóa vĩnh viễn…",
                  )}
                </DropdownMenuItem>
              </>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </li>
  );
});

// ─── 统一筛选菜单（合并状态与来源，平时保持工具栏安静） ──────────────────
interface FilterOption {
  key: string;
  label: string;
  checked: boolean;
  onSelect: () => void;
  count?: number;
  mono?: boolean;
}

function InstalledFilterMenu({
  active,
  statusItems,
  sourceItems,
}: {
  active: boolean;
  statusItems: FilterOption[];
  sourceItems: FilterOption[];
}) {
  const { t } = useTranslation();
  const renderItem = (item: FilterOption) => (
    <DropdownMenuItem key={item.key} onSelect={item.onSelect}>
      <span className="flex w-4 shrink-0 justify-center">
        {item.checked && <Check className="h-3.5 w-3.5" strokeWidth={2} />}
      </span>
      <span
        className={cn(
          "min-w-0 flex-1 truncate",
          item.mono && "font-mono text-caption",
        )}
      >
        {item.label}
      </span>
      {item.count !== undefined && (
        <span className="shrink-0 text-caption tabular-nums text-fg-3">
          {item.count}
        </span>
      )}
    </DropdownMenuItem>
  );
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="quiet"
          size="compact"
          className={cn(
            "shrink-0 px-2.5",
            active ? "bg-subtle text-fg-1" : "text-fg-2",
          )}
        >
          <ListFilter className="h-3.5 w-3.5" strokeWidth={2} />
          {t("skillsPage.filter.button")}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="min-w-[220px] max-w-[280px]"
      >
        <DropdownMenuLabel className="text-caption font-medium text-fg-3">
          {t("skillsPage.filter.statusHeading")}
        </DropdownMenuLabel>
        {statusItems.map(renderItem)}
        <DropdownMenuSeparator />
        <DropdownMenuLabel className="text-caption font-medium text-fg-3">
          {t("skillsPage.filter.sourceHeading")}
        </DropdownMenuLabel>
        {sourceItems.map(renderItem)}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// ─── 多选条的「启用到 / 停用」应用菜单 ────────────────────────────────────
function AppMenuButton({
  label,
  ariaLabel,
  apps,
  disabled,
  onPick,
}: {
  label: string;
  ariaLabel: string;
  apps: AppId[];
  disabled: boolean;
  onPick: (app: AppId) => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="quiet"
          size="compact"
          className="shrink-0 pe-1.5 ps-2"
          disabled={disabled}
        >
          {label}
          <ChevronDown className="h-3.5 w-3.5" strokeWidth={2} />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        aria-label={ariaLabel}
        className="min-w-[200px]"
      >
        {apps.map((app) => (
          <DropdownMenuItem key={app} onSelect={() => onPick(app)}>
            <AppGlyph app={app} size={16} badgeClassName="bg-surface" />
            {APP_DISPLAY_NAME[app]}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// ─── 仓库管理抽屉（打开时才挂载，避免进页面就去读仓库） ─────────────────────
function RepoManagerContainer({ onClose }: { onClose: () => void }) {
  const { data: repos = [] } = useSkillRepos();
  const { data: discoverable = [] } = useDiscoverableSkills();
  const { data: failures = [] } = useDiscoverableSkillsFailures();
  const { addRepo, removeRepo, setRepoEnabled } = useSkillRepoActions();
  const { data: repoTokens } = useSkillRepoTokens();
  const { setToken, deleteToken } = useSkillRepoTokenActions();
  return (
    <RepoManagerPanel
      repos={repos}
      skills={discoverable}
      failures={failures}
      onAdd={addRepo}
      onRemove={removeRepo}
      onToggle={setRepoEnabled}
      tokens={{
        hosts: repoTokens?.hosts ?? [],
        secureStorage: repoTokens?.secureStorage ?? true,
        onSave: setToken,
        onRemove: deleteToken,
      }}
      onClose={onClose}
    />
  );
}

export default UnifiedSkillsPanel;
