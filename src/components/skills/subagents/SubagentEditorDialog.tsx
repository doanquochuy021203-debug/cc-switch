import { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  Loader2,
  Puzzle,
  RotateCw,
  Save,
  Sparkles,
} from "lucide-react";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { V7ConfirmDialog, V7Dialog } from "@/components/mcp/formBits";
import MarkdownEditor from "@/components/MarkdownEditor";
import {
  CatalogAiPane,
  CatalogNoteEditor,
  useCatalogText,
  type CatalogEntry,
} from "@/components/catalog";
import {
  subagentsApi,
  type AgentRow,
  type SubagentSaveResponse,
} from "@/lib/api/subagents";
import {
  parseSkillFrontmatter,
  updateSkillFrontmatter,
} from "@/lib/skillFrontmatter";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useSaveSubagent } from "./useSubagents";

function buildInitialAgentMarkdown(name: string, description: string): string {
  const safeName = name.trim() || "my-agent";
  const safeDesc = description.trim();
  const base = [
    "---",
    `name: ${safeName}`,
    ...(safeDesc ? [`description: ${safeDesc}`] : []),
    "---",
    "",
    `# ${safeName}`,
    "",
    safeDesc || "Describe this sub-agent's role, tools, and instructions.",
    "",
  ].join("\n");
  return updateSkillFrontmatter(base, {
    name: safeName,
    ...(safeDesc ? { description: safeDesc } : {}),
  });
}

function useDocumentDarkMode(): boolean {
  const [dark, setDark] = useState(() =>
    typeof document !== "undefined"
      ? document.documentElement.classList.contains("dark")
      : false,
  );
  useEffect(() => {
    if (
      typeof document === "undefined" ||
      typeof MutationObserver === "undefined"
    ) {
      return;
    }
    const observer = new MutationObserver(() => {
      setDark(document.documentElement.classList.contains("dark"));
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
    return () => observer.disconnect();
  }, []);
  return dark;
}

export interface SubagentEditorDialogProps {
  open: boolean;
  /** `null` creates a new sub-agent; non-null edits an existing agent. */
  agent: AgentRow | null;
  /** Active application identifier passed to `CatalogAiPane`. */
  app: string;
  catalogKey?: string;
  catalogEntry?: CatalogEntry;
  onSaveNote?: (key: string, note: string | null) => Promise<unknown>;
  onSaved?: (saved: SubagentSaveResponse) => void;
  onClose: () => void;
}

export function SubagentEditorDialog({
  open,
  agent,
  app,
  catalogKey,
  catalogEntry,
  onSaveNote,
  onSaved,
  onClose,
}: SubagentEditorDialogProps) {
  const { ct } = useCatalogText();
  const darkMode = useDocumentDarkMode();
  const saveMutation = useSaveSubagent();
  const isCreate = agent === null;

  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [baselineMarkdown, setBaselineMarkdown] = useState("");
  const [markdown, setMarkdown] = useState("");
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [saveError, setSaveError] = useState<string | null>(null);
  const [aiOpen, setAiOpen] = useState(true);
  const [discardOpen, setDiscardOpen] = useState(false);

  const loadAgentMarkdown = useCallback(async (id: string) => {
    setLoading(true);
    setLoadError(null);
    try {
      const raw = await subagentsApi.read(id);
      const parsed = parseSkillFrontmatter(raw);
      setBaselineMarkdown(raw);
      setMarkdown(raw);
      setName(parsed.name ?? "");
      setDescription(parsed.description ?? "");
    } catch (error) {
      setLoadError(extractErrorMessage(error) || String(error));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open) return;
    setSaveError(null);
    setDiscardOpen(false);
    setLoadError(null);
    if (isCreate) {
      const initial = buildInitialAgentMarkdown("", "");
      setBaselineMarkdown(initial);
      setMarkdown(initial);
      setName("");
      setDescription("");
      setLoading(false);
      return;
    }
    setName(agent.name);
    setDescription(agent.description);
    setBaselineMarkdown("");
    setMarkdown("");
    void loadAgentMarkdown(agent.id);
  }, [
    open,
    isCreate,
    agent?.id,
    agent?.name,
    agent?.description,
    loadAgentMarkdown,
  ]);

  const isDirty = markdown !== baselineMarkdown;
  const isBusy = loading || saveMutation.isPending;

  const handleNameChange = (nextName: string) => {
    setName(nextName);
    setSaveError(null);
    setMarkdown((prev) => updateSkillFrontmatter(prev, { name: nextName }));
  };

  const handleDescriptionChange = (nextDescription: string) => {
    setDescription(nextDescription);
    setSaveError(null);
    setMarkdown((prev) =>
      updateSkillFrontmatter(prev, { description: nextDescription }),
    );
  };

  const handleMarkdownChange = (nextMarkdown: string) => {
    setSaveError(null);
    setMarkdown(nextMarkdown);
    const parsed = parseSkillFrontmatter(nextMarkdown);
    if (parsed.valid) {
      if (parsed.name !== undefined) setName(parsed.name);
      if (parsed.description !== undefined) setDescription(parsed.description);
    }
  };

  const requestClose = () => {
    if (saveMutation.isPending) return;
    if (isDirty) {
      setDiscardOpen(true);
      return;
    }
    onClose();
  };

  const handleSave = async () => {
    if (isBusy) return;
    const parsed = parseSkillFrontmatter(markdown);
    if (!parsed.valid) {
      setSaveError(
        ct(
          "subagents.editor.invalidFrontmatter",
          "YAML frontmatter is invalid. Fix it before saving.",
          "YAML frontmatter không hợp lệ. Hãy sửa trước khi lưu.",
        ),
      );
      return;
    }
    const canonicalName = (parsed.name ?? name).trim();
    if (!canonicalName) {
      setSaveError(
        ct(
          "subagents.editor.nameRequired",
          "Agent name is required in YAML frontmatter.",
          "Tên agent là bắt buộc trong YAML frontmatter.",
        ),
      );
      return;
    }

    setSaveError(null);
    try {
      const saved = await saveMutation.mutateAsync({
        id: isCreate ? null : agent.id,
        revision: isCreate ? null : agent.revision,
        markdown,
      });
      setBaselineMarkdown(markdown);
      const syncWarnings = saved.syncWarnings ?? [];
      if (syncWarnings.length > 0) {
        toast.warning(
          ct(
            "subagents.editor.savedWithWarnings",
            `Saved "${saved.name}" with ${syncWarnings.length} sync warning(s)`,
            `Đã lưu "${saved.name}" nhưng có ${syncWarnings.length} cảnh báo đồng bộ`,
            { name: saved.name, count: syncWarnings.length },
          ),
          {
            description: syncWarnings.join("; "),
            closeButton: true,
          },
        );
      } else {
        toast.success(
          isCreate
            ? ct(
                "subagents.editor.created",
                `Created sub-agent "${saved.name}"`,
                `Đã tạo sub-agent "${saved.name}"`,
                { name: saved.name },
              )
            : ct(
                "subagents.editor.saved",
                `Saved sub-agent "${saved.name}"`,
                `Đã lưu sub-agent "${saved.name}"`,
                { name: saved.name },
              ),
          { closeButton: true },
        );
      }
      onSaved?.(saved);
      onClose();
    } catch (error) {
      setSaveError(extractErrorMessage(error) || String(error));
    }
  };

  const handleLoadMarkdownForAi = useCallback(async () => {
    if (markdown.trim().length > 0 || !agent) return markdown;
    return await subagentsApi.read(agent.id);
  }, [agent, markdown]);

  const titleText = isCreate
    ? ct("subagents.editor.createTitle", "New Sub-agent", "Sub-agent mới")
    : ct(
        "subagents.editor.editTitle",
        `Edit ${agent.name}`,
        `Chỉnh sửa ${agent.name}`,
        { name: agent.name },
      );

  const displayName = name.trim() || agent?.name || "sub-agent";
  const hasPlugins = Boolean(agent && agent.pluginNames.length > 0);

  return (
    <>
      <V7Dialog
        open={open}
        width={aiOpen ? 1240 : 980}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) requestClose();
        }}
        className="flex h-[88vh] w-[96vw] flex-col overflow-hidden p-0"
      >
        <div className="flex shrink-0 items-center gap-3 border-b border-border px-5 py-3.5 pe-12">
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <DialogTitle className="m-0 truncate text-section text-fg-1">
                {titleText}
              </DialogTitle>
              {hasPlugins && agent && (
                <span className="inline-flex h-[20px] shrink-0 items-center gap-1 rounded-full bg-subtle px-2 text-badge font-medium text-fg-2">
                  <Puzzle className="h-3 w-3" strokeWidth={1.75} />
                  {agent.pluginNames.join(", ")}
                </span>
              )}
              {agent?.localOverride && (
                <span className="inline-flex h-[20px] shrink-0 items-center gap-1 rounded-full bg-warning-soft px-2 text-badge font-medium text-warning-text">
                  <AlertTriangle className="h-3 w-3" strokeWidth={1.75} />
                  {ct(
                    "subagents.badge.localOverride",
                    "Local override",
                    "Ghi đè cục bộ",
                  )}
                </span>
              )}
              {isDirty && (
                <span className="inline-flex h-[20px] shrink-0 items-center rounded-full bg-subtle px-2 text-badge font-medium text-fg-2">
                  {ct("subagents.editor.unsaved", "Unsaved", "Chưa lưu")}
                </span>
              )}
            </div>
            <DialogDescription className="m-0 mt-0.5 truncate text-caption text-fg-2">
              {isCreate
                ? ct(
                    "subagents.editor.createDesc",
                    "Define agent metadata in YAML frontmatter and write its Markdown instructions.",
                    "Khai báo metadata trong YAML frontmatter và viết hướng dẫn Markdown cho agent.",
                  )
                : ct(
                    "subagents.editor.editDesc",
                    "Original Markdown is kept unmodified until you save.",
                    "Nội dung Markdown gốc được giữ nguyên cho tới khi bạn bấm lưu.",
                  )}
            </DialogDescription>
          </div>

          {!isCreate && catalogKey && onSaveNote && (
            <CatalogNoteEditor
              catalogKey={catalogKey}
              itemLabel={agent.name}
              entry={catalogEntry}
              fallbackDescription={agent.description}
              onSaveNote={onSaveNote}
              alwaysVisible
            />
          )}

          <Button
            type="button"
            variant={aiOpen ? "neutral" : "quiet"}
            size="compact"
            aria-pressed={aiOpen}
            onClick={() => setAiOpen((prev) => !prev)}
          >
            <Sparkles className="h-3.5 w-3.5" strokeWidth={1.75} />
            {ct("subagents.editor.aiPaneToggle", "AI pane", "Khung AI")}
          </Button>
        </div>

        <div className="flex min-h-0 flex-1 overflow-hidden">
          <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
            {agent?.localOverride && (
              <div className="flex shrink-0 items-center gap-2 border-b border-warning/25 bg-warning-soft px-5 py-2 text-caption text-warning-text">
                <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                <span>
                  {ct(
                    "subagents.editor.localOverrideHint",
                    "This agent has local edits overriding its plugin origin.",
                    "Agent này có chỉnh sửa cục bộ ghi đè lên nguồn plugin gốc.",
                  )}
                </span>
              </div>
            )}

            <div className="grid shrink-0 grid-cols-1 gap-3 border-b border-border bg-subtle/30 px-5 py-3 sm:grid-cols-2">
              <label className="flex flex-col gap-1">
                <span className="text-caption font-medium text-fg-2">
                  {ct("subagents.editor.nameLabel", "Name", "Tên")}
                </span>
                <Input
                  value={name}
                  disabled={isBusy}
                  placeholder={ct(
                    "subagents.editor.namePlaceholder",
                    "e.g. code-reviewer",
                    "vd: code-reviewer",
                  )}
                  onChange={(event) => handleNameChange(event.target.value)}
                />
              </label>
              <label className="flex flex-col gap-1">
                <span className="text-caption font-medium text-fg-2">
                  {ct(
                    "subagents.editor.descriptionLabel",
                    "Description",
                    "Mô tả",
                  )}
                </span>
                <Input
                  value={description}
                  disabled={isBusy}
                  placeholder={ct(
                    "subagents.editor.descriptionPlaceholder",
                    "Short summary of when to use this sub-agent",
                    "Tóm tắt ngắn gọn khi nào nên dùng sub-agent này",
                  )}
                  onChange={(event) =>
                    handleDescriptionChange(event.target.value)
                  }
                />
              </label>
            </div>

            {saveError && (
              <div
                role="alert"
                className="shrink-0 border-b border-danger/30 bg-danger-soft px-5 py-2 text-caption text-danger-text"
              >
                {saveError}
              </div>
            )}

            <div className="relative flex min-h-0 flex-1 flex-col overflow-auto px-5 py-3">
              {loading ? (
                <div
                  role="status"
                  className="flex flex-1 items-center justify-center gap-2 text-body text-fg-2"
                >
                  <Loader2 className="h-4 w-4 animate-spin" />
                  {ct(
                    "subagents.editor.loading",
                    "Loading sub-agent…",
                    "Đang tải sub-agent…",
                  )}
                </div>
              ) : loadError ? (
                <div
                  role="alert"
                  className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center"
                >
                  <p className="m-0 text-body text-danger-text">{loadError}</p>
                  {!isCreate && (
                    <Button
                      type="button"
                      variant="neutral"
                      size="compact"
                      onClick={() => void loadAgentMarkdown(agent.id)}
                    >
                      <RotateCw className="h-3.5 w-3.5" strokeWidth={1.75} />
                      {ct("common.retry", "Retry", "Thử lại")}
                    </Button>
                  )}
                </div>
              ) : (
                <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-panel border border-border bg-surface">
                  <MarkdownEditor
                    value={markdown}
                    onChange={handleMarkdownChange}
                    darkMode={darkMode}
                    readOnly={saveMutation.isPending}
                    placeholder={ct(
                      "subagents.editor.markdownPlaceholder",
                      "Write YAML frontmatter and sub-agent instructions…",
                      "Nhập YAML frontmatter và hướng dẫn cho sub-agent…",
                    )}
                    minHeight="320px"
                  />
                </div>
              )}
            </div>
          </div>

          {aiOpen && (
            <div className="flex w-[380px] shrink-0 flex-col border-s border-border bg-surface p-3">
              <CatalogAiPane
                variant="panel"
                open={aiOpen}
                onOpenChange={setAiOpen}
                title={displayName}
                markdown={markdown}
                app={app}
                onLoadMarkdown={isCreate ? undefined : handleLoadMarkdownForAi}
                catalogKey={catalogKey}
                entry={catalogEntry}
                onSaveNote={onSaveNote}
                className="flex-1"
              />
            </div>
          )}
        </div>

        <div className="flex shrink-0 items-center justify-end gap-2 border-t border-border px-5 py-3">
          <Button
            type="button"
            variant="neutral"
            size="regular"
            disabled={saveMutation.isPending}
            onClick={requestClose}
          >
            {ct("common.cancel", "Cancel", "Huỷ")}
          </Button>
          <Button
            type="button"
            variant="solid"
            size="regular"
            disabled={isBusy || Boolean(loadError)}
            onClick={() => void handleSave()}
          >
            {saveMutation.isPending ? (
              <Loader2 className="h-4 w-4 animate-spin" />
            ) : (
              <Save className="h-4 w-4" strokeWidth={1.75} />
            )}
            {isCreate
              ? ct("subagents.editor.createButton", "Create", "Tạo mới")
              : ct("subagents.editor.saveButton", "Save", "Lưu")}
          </Button>
        </div>
      </V7Dialog>

      <V7ConfirmDialog
        open={discardOpen}
        title={ct(
          "subagents.editor.discardTitle",
          "Discard unsaved changes?",
          "Huỷ bỏ các thay đổi chưa lưu?",
        )}
        body={ct(
          "subagents.editor.discardBody",
          "You have unsaved edits to this sub-agent. Closing will discard them.",
          "Bạn có chỉnh sửa chưa lưu cho sub-agent này. Đóng cửa sổ sẽ làm mất các thay đổi đó.",
        )}
        confirmLabel={ct(
          "subagents.editor.discardConfirm",
          "Discard changes",
          "Huỷ thay đổi",
        )}
        onConfirm={() => {
          setDiscardOpen(false);
          onClose();
        }}
        onCancel={() => setDiscardOpen(false)}
      />
    </>
  );
}
