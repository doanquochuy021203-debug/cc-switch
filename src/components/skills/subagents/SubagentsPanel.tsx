import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowUpRight,
  Languages,
  Loader2,
  Pencil,
  Plus,
  Puzzle,
  RefreshCw,
  Sparkles,
  Trash2,
} from "lucide-react";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Notice, NoticeSlot } from "@/components/ui/notice";
import { Switch } from "@/components/ui/switch";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { MatrixSearch } from "@/components/mcp/AppMatrix";
import { V7ConfirmDialog } from "@/components/mcp/formBits";
import {
  CatalogAiPane,
  CatalogDescription,
  catalogKey,
  matchesCatalogQuery,
  shouldFetchCatalogItem,
  useCatalogText,
  useCatalogTranslations,
  type CatalogItem,
} from "@/components/catalog";
import type { AppId } from "@/lib/api/types";
import {
  subagentsApi,
  type AgentRow,
  type AgentTarget,
} from "@/lib/api/subagents";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import { SubagentEditorDialog } from "./SubagentEditorDialog";
import {
  useDeleteSubagent,
  useRefreshSubagents,
  useSubagents,
  useSyncSubagent,
} from "./useSubagents";

export interface SubagentsRefreshHandle {
  canRefresh: boolean;
  refreshing: boolean;
  refresh: () => void;
}

export interface SubagentsPanelProps {
  active?: boolean;
  onRefreshChange?: (handle: SubagentsRefreshHandle) => void;
  onInteractionBlockedChange?: (blocked: boolean) => void;
}

const NAME_MIN_WIDTH = 260;
const TARGET_COLUMN_WIDTH = 92;
const ACTIONS_WIDTH = 112;
const matrixMinWidth = (targetCount: number) =>
  16 + NAME_MIN_WIDTH + targetCount * TARGET_COLUMN_WIDTH + ACTIONS_WIDTH;

const cellKey = (id: string, app: string) => `${id}\u0000${app}`;

function targetDisplayName(target: AgentTarget): string {
  return APP_DISPLAY_NAME[target.app as AppId] ?? target.label;
}

export function SubagentsPanel({
  onRefreshChange,
  onInteractionBlockedChange,
}: SubagentsPanelProps) {
  const { ct } = useCatalogText();
  const scrollRef = useRef<HTMLDivElement>(null);

  const {
    data,
    isLoading,
    isError,
    error: loadError,
    refetch,
  } = useSubagents(true);
  const refreshMutation = useRefreshSubagents();
  const deleteMutation = useDeleteSubagent();
  const syncMutation = useSyncSubagent();

  const [searchQuery, setSearchQuery] = useState("");
  const [cellErrors, setCellErrors] = useState<Record<string, string>>({});
  const [pendingCell, setPendingCell] = useState<string | null>(null);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const [saveWarnings, setSaveWarnings] = useState<string[]>([]);
  const [editorState, setEditorState] = useState<{
    open: boolean;
    agent: AgentRow | null;
  }>({ open: false, agent: null });
  const [deleteTarget, setDeleteTarget] = useState<AgentRow | null>(null);
  const [skillExportConfirm, setSkillExportConfirm] = useState<{
    agent: AgentRow;
    target: AgentTarget;
  } | null>(null);
  const [aiAgent, setAiAgent] = useState<AgentRow | null>(null);
  const [aiMarkdown, setAiMarkdown] = useState("");
  const [aiLoadError, setAiLoadError] = useState<string | null>(null);

  const agents = data?.agents ?? [];
  const targets = data?.targets ?? [];
  const warnings = data?.warnings ?? [];

  const isBusy =
    refreshMutation.isPending ||
    deleteMutation.isPending ||
    syncMutation.isPending;

  useEffect(() => {
    onInteractionBlockedChange?.(
      isBusy ||
        editorState.open ||
        deleteTarget !== null ||
        skillExportConfirm !== null ||
        aiAgent !== null,
    );
  }, [
    isBusy,
    editorState.open,
    deleteTarget,
    skillExportConfirm,
    aiAgent,
    onInteractionBlockedChange,
  ]);

  const handleRefresh = useCallback(async () => {
    if (refreshMutation.isPending) return;
    setRefreshError(null);
    try {
      await refreshMutation.mutateAsync();
    } catch (error) {
      const message = extractErrorMessage(error) || String(error);
      setRefreshError(message);
      toast.error(
        ct(
          "subagents.refreshFailed",
          "Failed to refresh sub-agents",
          "Làm mới sub-agent thất bại",
        ),
        { description: message },
      );
    }
  }, [ct, refreshMutation]);

  useEffect(() => {
    onRefreshChange?.({
      canRefresh: !refreshMutation.isPending,
      refreshing: refreshMutation.isPending,
      refresh: () => void handleRefresh(),
    });
  }, [handleRefresh, onRefreshChange, refreshMutation.isPending]);

  useEffect(() => {
    if (!aiAgent) {
      setAiMarkdown("");
      setAiLoadError(null);
      return;
    }
    let cancelled = false;
    setAiMarkdown("");
    setAiLoadError(null);
    subagentsApi
      .read(aiAgent.id)
      .then((content) => {
        if (!cancelled) setAiMarkdown(content);
      })
      .catch((error) => {
        if (!cancelled) {
          setAiLoadError(extractErrorMessage(error) || String(error));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [aiAgent]);

  const lookupKeys = useMemo(
    () => agents.map((agent) => catalogKey.agent(agent.id)),
    [agents],
  );

  const catalog = useCatalogTranslations({
    lookupKeys,
  });

  const filteredAgents = useMemo(() => {
    const normalized = searchQuery.trim();
    if (!normalized) return agents;
    return agents.filter((agent) =>
      matchesCatalogQuery(
        normalized,
        [agent.name, agent.id, ...agent.pluginNames, ...agent.pluginApps],
        catalog.entries[catalogKey.agent(agent.id)],
        agent.description,
      ),
    );
  }, [agents, searchQuery, catalog.entries]);

  const untranslatedAgents = useMemo<CatalogItem[]>(() => {
    if (!catalog.isVi) return [];
    const items: CatalogItem[] = [];
    for (const agent of filteredAgents) {
      const key = catalogKey.agent(agent.id);
      const item: CatalogItem = { key, description: agent.description ?? "" };
      if (shouldFetchCatalogItem(catalog.entries[key], item, true)) {
        items.push(item);
      }
    }
    return items;
  }, [filteredAgents, catalog.entries, catalog.isVi]);

  const performSync = useCallback(
    async (
      agent: AgentRow,
      target: AgentTarget,
      enabled: boolean,
      asSkill: boolean,
    ) => {
      const key = cellKey(agent.id, target.app);
      setPendingCell(key);
      setCellErrors((prev) => {
        const next = { ...prev };
        delete next[key];
        return next;
      });
      try {
        await syncMutation.mutateAsync({
          id: agent.id,
          app: target.app,
          enabled,
          asSkill,
        });
      } catch (error) {
        const message = extractErrorMessage(error) || String(error);
        setCellErrors((prev) => ({ ...prev, [key]: message }));
        toast.error(
          ct(
            "subagents.syncFailed",
            `Failed to update ${agent.name} for ${targetDisplayName(target)}`,
            `Cập nhật ${agent.name} cho ${targetDisplayName(target)} thất bại`,
            { name: agent.name, app: targetDisplayName(target) },
          ),
          { description: message },
        );
      } finally {
        setPendingCell((prev) => (prev === key ? null : prev));
      }
    },
    [ct, syncMutation],
  );

  const handleToggleTarget = (agent: AgentRow, target: AgentTarget) => {
    if (agent.pluginApps.includes(target.app)) return;
    if (pendingCell !== null || syncMutation.isPending) return;
    const deployment = agent.deployments.find((d) => d.app === target.app);
    const isDeployed = Boolean(deployment);

    if (!target.native && !isDeployed) {
      // Explicit opt-in before exporting a sub-agent as a skill.
      setSkillExportConfirm({ agent, target });
      return;
    }

    const asSkill = target.native
      ? false
      : Boolean(deployment?.asSkill ?? true);
    void performSync(agent, target, !isDeployed, asSkill);
  };

  const confirmDelete = async () => {
    if (!deleteTarget || deleteMutation.isPending) return;
    try {
      await deleteMutation.mutateAsync({
        id: deleteTarget.id,
        revision: deleteTarget.revision,
      });
      toast.success(
        ct(
          "subagents.deleted",
          `Deleted sub-agent "${deleteTarget.name}"`,
          `Đã xóa sub-agent "${deleteTarget.name}"`,
          { name: deleteTarget.name },
        ),
        { closeButton: true },
      );
      setDeleteTarget(null);
    } catch (error) {
      toast.error(
        ct(
          "subagents.deleteFailed",
          "Failed to delete sub-agent",
          "Xóa sub-agent thất bại",
        ),
        { description: extractErrorMessage(error) || String(error) },
      );
    }
  };

  const resolveAppContext = (agent: AgentRow | null): string => {
    if (!agent) return targets[0]?.app ?? "claude";
    return (
      agent.pluginApps[0] ??
      agent.deployments[0]?.app ??
      targets.find((t) => t.native)?.app ??
      targets[0]?.app ??
      "claude"
    );
  };

  const renderBody = () => {
    if (isLoading) {
      return (
        <div
          role="status"
          className="flex flex-1 items-center justify-center gap-2 py-12 text-body text-fg-2"
        >
          <Loader2 className="h-4 w-4 animate-spin" />
          {ct(
            "subagents.loading",
            "Loading sub-agents…",
            "Đang tải sub-agent…",
          )}
        </div>
      );
    }

    if (isError) {
      return (
        <div
          role="alert"
          className="flex flex-1 flex-col items-center justify-center gap-2.5 px-10 pb-12 text-center"
        >
          <h2 className="m-0 text-section">
            {ct(
              "subagents.loadFailed",
              "Could not load sub-agents",
              "Không thể tải danh sách sub-agent",
            )}
          </h2>
          <code className="max-w-[520px] rounded-[8px] bg-subtle px-3 py-2 text-left font-mono text-caption text-fg-2 [overflow-wrap:anywhere]">
            {extractErrorMessage(loadError) || String(loadError)}
          </code>
          <Button
            type="button"
            variant="neutral"
            size="regular"
            onClick={() => void refetch()}
          >
            {ct("common.retry", "Retry", "Thử lại")}
          </Button>
        </div>
      );
    }

    if (agents.length === 0) {
      return (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 px-10 pb-12 text-center">
          <h2 className="m-0 text-section">
            {ct(
              "subagents.emptyTitle",
              "No sub-agents found",
              "Chưa tìm thấy sub-agent nào",
            )}
          </h2>
          <p className="m-0 max-w-[460px] text-body text-fg-2">
            {ct(
              "subagents.emptyBody",
              "Create a new sub-agent or refresh to scan standalone and plugin agent definitions.",
              "Tạo sub-agent mới hoặc bấm làm mới để quét các agent độc lập và từ plugin.",
            )}
          </p>
          <div className="mt-2 flex gap-2">
            <Button
              type="button"
              variant="solid"
              size="regular"
              onClick={() => setEditorState({ open: true, agent: null })}
            >
              <Plus className="h-4 w-4" strokeWidth={2} />
              {ct("subagents.newButton", "New sub-agent", "Sub-agent mới")}
            </Button>
            <Button
              type="button"
              variant="neutral"
              size="regular"
              disabled={refreshMutation.isPending}
              onClick={() => void handleRefresh()}
            >
              <RefreshCw
                className={cn(
                  "h-4 w-4",
                  refreshMutation.isPending && "animate-spin",
                )}
                strokeWidth={2}
              />
              {ct("common.refresh", "Refresh", "Làm mới")}
            </Button>
          </div>
        </div>
      );
    }

    return (
      <div
        ref={scrollRef}
        data-testid="subagents-matrix"
        className="min-h-0 overflow-auto scroll-stable rounded-panel border border-border bg-surface"
      >
        <div style={{ minWidth: matrixMinWidth(targets.length) }}>
          <div className="sticky top-0 z-20 flex h-12 items-center border-b border-border bg-subtle px-3">
            <div className="min-w-[260px] flex-1 truncate text-caption font-semibold text-fg-2">
              {ct("subagents.column.agent", "Sub-agent", "Sub-agent")}
            </div>
            <div className="flex shrink-0 items-center">
              {targets.map((target) => {
                const label = targetDisplayName(target);
                return (
                  <div
                    key={target.app}
                    className="flex w-[92px] shrink-0 flex-col items-center justify-center gap-0.5 px-1 text-center"
                  >
                    <div className="flex items-center gap-1">
                      <AppGlyph
                        app={target.app as AppId}
                        size={14}
                        badgeClassName="bg-surface"
                      />
                      <span
                        className={cn(
                          "max-w-[66px] truncate text-caption font-medium",
                          target.installed ? "text-fg-1" : "text-fg-3",
                        )}
                      >
                        {label}
                      </span>
                    </div>
                    {!target.native && (
                      <span className="text-[10px] leading-none text-fg-3">
                        {ct(
                          "subagents.target.asSkill",
                          "As skill",
                          "Dạng skill",
                        )}
                      </span>
                    )}
                  </div>
                );
              })}
            </div>
            <div className="w-[112px] shrink-0 text-end text-caption font-semibold text-fg-2">
              {ct("subagents.column.actions", "Actions", "Thao tác")}
            </div>
          </div>

          {filteredAgents.length === 0 ? (
            <div className="py-10 text-center text-body text-fg-2">
              {ct(
                "subagents.noMatches",
                "No sub-agents match your search.",
                "Không có sub-agent nào khớp tìm kiếm.",
              )}
            </div>
          ) : (
            <ul className="m-0 list-none p-0">
              {filteredAgents.map((agent, index) => {
                const rowKey = catalogKey.agent(agent.id);
                const rowEntry = catalog.entries[rowKey];
                const isPlugin =
                  agent.pluginNames.length > 0 || agent.pluginApps.length > 0;
                const rowErrorApp = targets.find(
                  (target) => cellErrors[cellKey(agent.id, target.app)],
                );
                const rowErrorMessage = rowErrorApp
                  ? cellErrors[cellKey(agent.id, rowErrorApp.app)]
                  : undefined;

                return (
                  <li
                    key={agent.id}
                    data-testid={`subagent-row-${agent.id}`}
                    className={cn(
                      "group flex min-h-[60px] items-center px-3 py-2 transition-colors hover:bg-subtle",
                      index > 0 && "border-t border-border",
                    )}
                  >
                    <div className="flex min-w-[260px] flex-1 flex-col gap-0.5 pe-3">
                      <div className="flex min-w-0 items-center gap-1.5">
                        <HoverTip content={agent.name}>
                          <button
                            type="button"
                            onClick={() =>
                              setEditorState({ open: true, agent })
                            }
                            className="min-w-0 truncate text-start text-body font-medium text-fg-1 hover:underline hover:underline-offset-[3px]"
                          >
                            {agent.name}
                          </button>
                        </HoverTip>
                        {isPlugin && (
                          <HoverTip
                            content={ct(
                              "subagents.badge.pluginTip",
                              `Provided by plugin: ${agent.pluginNames.join(", ") || "Plugin"}`,
                              `Được cung cấp bởi plugin: ${agent.pluginNames.join(", ") || "Plugin"}`,
                              {
                                plugins:
                                  agent.pluginNames.join(", ") || "Plugin",
                              },
                            )}
                          >
                            <span className="inline-flex h-[18px] shrink-0 items-center gap-0.5 rounded-full bg-subtle px-1.5 text-badge font-medium text-fg-2">
                              <Puzzle className="h-3 w-3" strokeWidth={1.75} />
                              {agent.pluginNames[0] ?? "Plugin"}
                            </span>
                          </HoverTip>
                        )}
                        {agent.pluginApps.length > 0 && (
                          <span className="inline-flex h-[18px] shrink-0 items-center rounded-full bg-subtle px-1.5 text-badge font-medium text-fg-2">
                            {ct("subagents.badge.native", "Native", "Gốc")}
                          </span>
                        )}
                        {agent.localOverride && (
                          <span className="inline-flex h-[18px] shrink-0 items-center gap-0.5 rounded-full bg-warning-soft px-1.5 text-badge font-medium text-warning-text">
                            <AlertTriangle
                              className="h-3 w-3"
                              strokeWidth={1.75}
                            />
                            {ct(
                              "subagents.badge.localOverride",
                              "Local override",
                              "Ghi đè cục bộ",
                            )}
                          </span>
                        )}
                      </div>

                      <CatalogDescription
                        catalogKey={rowKey}
                        itemLabel={agent.name}
                        entry={rowEntry}
                        fallbackDescription={agent.description}
                        isVi={catalog.isVi}
                        isTranslating={catalog.translatingKeys.has(rowKey)}
                        error={catalog.errors[rowKey]}
                        onSaveNote={catalog.saveNote}
                        onTranslate={() =>
                          void catalog.translateItem({
                            key: rowKey,
                            description: agent.description ?? "",
                          })
                        }
                        onRetry={() =>
                          void catalog.retryItem({
                            key: rowKey,
                            description: agent.description ?? "",
                          })
                        }
                      />

                      {rowErrorMessage && (
                        <span
                          role="alert"
                          className="text-caption text-danger-text"
                        >
                          {rowErrorMessage}
                        </span>
                      )}
                    </div>

                    <div className="flex shrink-0 items-center">
                      {targets.map((target) => {
                        const label = targetDisplayName(target);
                        const isPluginNative = agent.pluginApps.includes(
                          target.app,
                        );
                        const deployment = agent.deployments.find(
                          (d) => d.app === target.app,
                        );
                        const isDeployed = Boolean(deployment);
                        const key = cellKey(agent.id, target.app);
                        const isPending = pendingCell === key;

                        if (isPluginNative) {
                          return (
                            <div
                              key={target.app}
                              className="flex w-[92px] shrink-0 items-center justify-center"
                            >
                              <HoverTip
                                content={ct(
                                  "subagents.cell.pluginNativeTip",
                                  `Provided natively by plugin in ${label}. Duplicate deployment is disabled.`,
                                  `Được plugin cung cấp gốc trong ${label}. Không tạo bản sao trùng lặp.`,
                                  { app: label },
                                )}
                              >
                                <span>
                                  <Switch
                                    size="sm"
                                    checked
                                    disabled
                                    aria-label={ct(
                                      "subagents.cell.pluginNativeAria",
                                      `${agent.name} in ${label} (plugin native, locked)`,
                                      `${agent.name} trong ${label} (plugin gốc, đã khoá)`,
                                      { name: agent.name, app: label },
                                    )}
                                  />
                                </span>
                              </HoverTip>
                            </div>
                          );
                        }

                        if (!target.native && !isDeployed) {
                          return (
                            <div
                              key={target.app}
                              className="flex w-[92px] shrink-0 items-center justify-center"
                            >
                              <HoverTip
                                content={ct(
                                  "subagents.cell.syncAsSkillTip",
                                  `Export ${agent.name} as a Skill to ${label}`,
                                  `Xuất ${agent.name} dưới dạng Skill tới ${label}`,
                                  { name: agent.name, app: label },
                                )}
                              >
                                <Button
                                  type="button"
                                  variant="quiet"
                                  size="compact"
                                  disabled={isPending || syncMutation.isPending}
                                  aria-label={ct(
                                    "subagents.cell.syncAsSkillAria",
                                    `Sync ${agent.name} as Skill to ${label}`,
                                    `Đồng bộ ${agent.name} dạng Skill tới ${label}`,
                                    { name: agent.name, app: label },
                                  )}
                                  onClick={() =>
                                    handleToggleTarget(agent, target)
                                  }
                                  className="h-6 gap-1 px-1.5 text-[11px]"
                                >
                                  {isPending ? (
                                    <Loader2 className="h-3 w-3 animate-spin" />
                                  ) : (
                                    <ArrowUpRight className="h-3 w-3" />
                                  )}
                                  {ct(
                                    "subagents.cell.exportShort",
                                    "Skill",
                                    "Skill",
                                  )}
                                </Button>
                              </HoverTip>
                            </div>
                          );
                        }

                        return (
                          <div
                            key={target.app}
                            className="flex w-[92px] shrink-0 items-center justify-center"
                          >
                            <HoverTip
                              content={
                                !target.native
                                  ? ct(
                                      "subagents.cell.skillActiveTip",
                                      `Exported as Skill in ${label}. Toggle off to remove export.`,
                                      `Đang xuất dạng Skill trong ${label}. Tắt để gỡ bản xuất.`,
                                      { app: label },
                                    )
                                  : isDeployed
                                    ? ct(
                                        "subagents.cell.disableTip",
                                        `Disable ${agent.name} in ${label}`,
                                        `Tắt ${agent.name} trong ${label}`,
                                        { name: agent.name, app: label },
                                      )
                                    : ct(
                                        "subagents.cell.enableTip",
                                        `Enable ${agent.name} in ${label}`,
                                        `Bật ${agent.name} trong ${label}`,
                                        { name: agent.name, app: label },
                                      )
                              }
                            >
                              <span>
                                <Switch
                                  size="sm"
                                  checked={isDeployed}
                                  disabled={isPending || syncMutation.isPending}
                                  aria-label={ct(
                                    target.native
                                      ? "subagents.cell.toggleAria"
                                      : "subagents.cell.toggleSkillAria",
                                    target.native
                                      ? `Toggle ${agent.name} in ${label}`
                                      : `Toggle ${agent.name} as Skill in ${label}`,
                                    target.native
                                      ? `Bật/tắt ${agent.name} trong ${label}`
                                      : `Bật/tắt ${agent.name} dạng Skill trong ${label}`,
                                    { name: agent.name, app: label },
                                  )}
                                  onCheckedChange={() =>
                                    handleToggleTarget(agent, target)
                                  }
                                />
                              </span>
                            </HoverTip>
                          </div>
                        );
                      })}
                    </div>

                    <div className="flex w-[112px] shrink-0 items-center justify-end gap-0.5">
                      <HoverTip
                        content={ct(
                          "subagents.action.edit",
                          "Edit sub-agent",
                          "Chỉnh sửa sub-agent",
                        )}
                      >
                        <Button
                          type="button"
                          variant="quiet"
                          size="icon-compact"
                          aria-label={ct(
                            "subagents.action.editAria",
                            `Edit ${agent.name}`,
                            `Chỉnh sửa ${agent.name}`,
                            { name: agent.name },
                          )}
                          onClick={() => setEditorState({ open: true, agent })}
                        >
                          <Pencil className="h-3.5 w-3.5" strokeWidth={1.75} />
                        </Button>
                      </HoverTip>
                      <HoverTip
                        content={ct(
                          "subagents.action.ai",
                          "AI explain or translate",
                          "AI giải thích hoặc dịch",
                        )}
                      >
                        <Button
                          type="button"
                          variant="quiet"
                          size="icon-compact"
                          aria-label={ct(
                            "subagents.action.aiAria",
                            `Open AI pane for ${agent.name}`,
                            `Mở khung AI cho ${agent.name}`,
                            { name: agent.name },
                          )}
                          onClick={() => setAiAgent(agent)}
                        >
                          <Sparkles
                            className="h-3.5 w-3.5"
                            strokeWidth={1.75}
                          />
                        </Button>
                      </HoverTip>
                      <HoverTip
                        content={ct(
                          "subagents.action.delete",
                          "Delete sub-agent",
                          "Xóa sub-agent",
                        )}
                      >
                        <Button
                          type="button"
                          variant="quiet"
                          size="icon-compact"
                          disabled={deleteMutation.isPending}
                          aria-label={ct(
                            "subagents.action.deleteAria",
                            `Delete ${agent.name}`,
                            `Xóa ${agent.name}`,
                            { name: agent.name },
                          )}
                          className="text-danger-text hover:text-danger-text"
                          onClick={() => setDeleteTarget(agent)}
                        >
                          <Trash2 className="h-3.5 w-3.5" strokeWidth={1.75} />
                        </Button>
                      </HoverTip>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </div>
    );
  };

  const showNotices =
    Boolean(refreshError) || saveWarnings.length > 0 || warnings.length > 0;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-14 shrink-0 flex-wrap items-center gap-x-3 gap-y-2 px-6 py-2">
        <MatrixSearch
          className="w-[320px] min-w-[180px] shrink"
          value={searchQuery}
          onValueChange={setSearchQuery}
          placeholder={ct(
            "subagents.searchPlaceholder",
            "Search sub-agents (name, plugin, EN/VI)…",
            "Tìm sub-agent (tên, plugin, EN/VI)…",
          )}
          ariaLabel={ct(
            "subagents.searchAria",
            "Search sub-agents",
            "Tìm kiếm sub-agent",
          )}
          status={
            searchQuery.trim()
              ? ct(
                  "subagents.searchCount",
                  `${filteredAgents.length} found`,
                  `Tìm thấy ${filteredAgents.length}`,
                  { count: filteredAgents.length },
                )
              : ""
          }
        />
        <span className="shrink-0 whitespace-nowrap text-caption tabular-nums text-fg-2">
          {filteredAgents.length === agents.length
            ? ct(
                "subagents.count",
                `${agents.length} sub-agents`,
                `${agents.length} sub-agent`,
                { count: agents.length },
              )
            : ct(
                "subagents.countFiltered",
                `${filteredAgents.length} of ${agents.length}`,
                `${filteredAgents.length} / ${agents.length}`,
                { shown: filteredAgents.length, count: agents.length },
              )}
        </span>
        {catalog.isVi &&
          (untranslatedAgents.length > 0 || catalog.loadingTranslate) && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              disabled={catalog.loadingTranslate}
              onClick={() => void catalog.translateItems(untranslatedAgents)}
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
                    `Translate (${untranslatedAgents.length})`,
                    `Dịch (${untranslatedAgents.length})`,
                    { count: untranslatedAgents.length },
                  )}
            </Button>
          )}
        <div className="flex-1" />
        <Button
          type="button"
          variant="quiet"
          size="compact"
          disabled={refreshMutation.isPending}
          onClick={() => void handleRefresh()}
        >
          <RefreshCw
            className={cn(
              "h-3.5 w-3.5",
              refreshMutation.isPending && "animate-spin",
            )}
            strokeWidth={2}
          />
          {ct("common.refresh", "Refresh", "Làm mới")}
        </Button>
        <Button
          type="button"
          variant="solid"
          size="compact"
          disabled={isLoading || isBusy}
          onClick={() => setEditorState({ open: true, agent: null })}
        >
          <Plus className="h-3.5 w-3.5" strokeWidth={2} />
          {ct("subagents.newButton", "New sub-agent", "Sub-agent mới")}
        </Button>
      </div>

      <NoticeSlot className={cn(showNotices && "px-6 pb-3")}>
        {refreshError && (
          <Notice
            tone="warning"
            title={ct(
              "subagents.refreshErrorTitle",
              "Sub-agent refresh encountered an error",
              "Làm mới sub-agent gặp lỗi",
            )}
            onDismiss={() => setRefreshError(null)}
            dismissLabel={ct("common.close", "Close", "Đóng")}
          >
            {refreshError}
          </Notice>
        )}
        {saveWarnings.length > 0 && (
          <Notice
            tone="warning"
            title={ct(
              "subagents.saveWarningsTitle",
              `Sub-agent saved with ${saveWarnings.length} sync warning(s)`,
              `Đã lưu sub-agent nhưng có ${saveWarnings.length} cảnh báo đồng bộ`,
              { count: saveWarnings.length },
            )}
            onDismiss={() => setSaveWarnings([])}
            dismissLabel={ct("common.close", "Close", "Đóng")}
          >
            <ul className="m-0 list-disc ps-4">
              {saveWarnings.map((warning, idx) => (
                <li key={idx}>{warning}</li>
              ))}
            </ul>
          </Notice>
        )}
        {warnings.length > 0 && (
          <Notice
            tone="warning"
            title={ct(
              "subagents.warningsTitle",
              `${warnings.length} warning(s) while scanning sub-agents`,
              `Có ${warnings.length} cảnh báo khi quét sub-agent`,
              { count: warnings.length },
            )}
          >
            <ul className="m-0 list-disc ps-4">
              {warnings.map((warning, idx) => (
                <li key={idx}>{warning}</li>
              ))}
            </ul>
          </Notice>
        )}
      </NoticeSlot>

      <div className="flex min-h-0 flex-1 flex-col px-6 pb-5">
        {renderBody()}
      </div>

      <SubagentEditorDialog
        open={editorState.open}
        agent={editorState.agent}
        app={resolveAppContext(editorState.agent)}
        catalogKey={
          editorState.agent ? catalogKey.agent(editorState.agent.id) : undefined
        }
        catalogEntry={
          editorState.agent
            ? catalog.entries[catalogKey.agent(editorState.agent.id)]
            : undefined
        }
        onSaveNote={catalog.saveNote}
        onSaved={(saved) => setSaveWarnings(saved.syncWarnings ?? [])}
        onClose={() => setEditorState({ open: false, agent: null })}
      />

      <V7ConfirmDialog
        open={deleteTarget !== null}
        danger
        title={
          deleteTarget
            ? ct(
                "subagents.delete.title",
                `Delete sub-agent "${deleteTarget.name}"?`,
                `Xóa sub-agent "${deleteTarget.name}"?`,
                { name: deleteTarget.name },
              )
            : ""
        }
        body={ct(
          "subagents.delete.body",
          "This permanently removes the sub-agent definition at its current revision.",
          "Thao tác này sẽ xóa vĩnh viễn định nghĩa sub-agent ở phiên bản hiện tại.",
        )}
        confirmLabel={ct("subagents.delete.confirm", "Delete", "Xóa")}
        pending={deleteMutation.isPending}
        onConfirm={() => void confirmDelete()}
        onCancel={() => setDeleteTarget(null)}
      />

      <V7ConfirmDialog
        open={skillExportConfirm !== null}
        danger={false}
        title={
          skillExportConfirm
            ? ct(
                "subagents.export.title",
                `Sync "${skillExportConfirm.agent.name}" as Skill to ${targetDisplayName(skillExportConfirm.target)}?`,
                `Đồng bộ "${skillExportConfirm.agent.name}" dạng Skill tới ${targetDisplayName(skillExportConfirm.target)}?`,
                {
                  name: skillExportConfirm.agent.name,
                  app: targetDisplayName(skillExportConfirm.target),
                },
              )
            : ""
        }
        body={
          skillExportConfirm
            ? ct(
                "subagents.export.body",
                `${targetDisplayName(skillExportConfirm.target)} does not support native sub-agents. Exporting creates a Skill copy explicitly requested by you.`,
                `${targetDisplayName(skillExportConfirm.target)} không hỗ trợ sub-agent gốc. Thao tác này sẽ chủ động xuất một bản Skill theo yêu cầu của bạn.`,
                { app: targetDisplayName(skillExportConfirm.target) },
              )
            : ""
        }
        confirmLabel={ct(
          "subagents.export.confirm",
          "Sync as Skill",
          "Đồng bộ dạng Skill",
        )}
        pending={syncMutation.isPending}
        onConfirm={() => {
          if (!skillExportConfirm) return;
          const { agent, target } = skillExportConfirm;
          setSkillExportConfirm(null);
          void performSync(agent, target, true, true);
        }}
        onCancel={() => setSkillExportConfirm(null)}
      />

      {aiAgent && (
        <CatalogAiPane
          open={aiAgent !== null}
          onOpenChange={(open) => {
            if (!open) setAiAgent(null);
          }}
          title={aiAgent.name}
          markdown={aiMarkdown}
          app={resolveAppContext(aiAgent)}
          onLoadMarkdown={() => subagentsApi.read(aiAgent.id)}
          sourceHint={aiLoadError ?? undefined}
          catalogKey={catalogKey.agent(aiAgent.id)}
          entry={catalog.entries[catalogKey.agent(aiAgent.id)]}
          onSaveNote={catalog.saveNote}
        />
      )}
    </div>
  );
}
