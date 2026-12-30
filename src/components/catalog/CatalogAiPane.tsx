import { useCallback, useEffect, useState } from "react";
import {
  Copy,
  Languages,
  Loader2,
  RotateCw,
  Settings2,
  Sparkles,
  X,
} from "lucide-react";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Sheet, SheetContent } from "@/components/ui/sheet";
import { Textarea } from "@/components/ui/textarea";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  catalogApi,
  isCatalogTauriRuntime,
  type CatalogAiAction,
  type CatalogAiSettings,
  type CatalogEntry,
} from "@/lib/api/catalog";
import type { AppId } from "@/lib/api/types";
import { copyText } from "@/lib/clipboard";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import { CatalogAiSettingsCard } from "./CatalogAiSettingsCard";
import { CatalogNoteEditor } from "./CatalogNoteEditor";
import { useCatalogText } from "./catalogText";

export interface CatalogAiPaneProps {
  /** Whether the pane is visible (`variant="sheet"` controls Radix Sheet `open`). */
  open?: boolean;
  /** Called when the sheet/panel requests close. */
  onOpenChange?: (open: boolean) => void;
  /** Heading title for the item (skill, agent, or plugin name). */
  title: string;
  /** Raw Markdown source content (SKILL.md / AGENT.md). Never sent automatically. */
  markdown: string;
  /** Active application identifier passed to `catalog_ai`. */
  app: string;
  /** Optional lazy loader used by editors to read full SKILL.md/AGENT.md on demand. */
  onLoadMarkdown?: () => Promise<string>;
  /** Optional editable fallback input when no full-file loader exists yet. */
  allowMarkdownEdit?: boolean;
  /** Optional helper caption explaining the Markdown source (e.g. pending editor note). */
  sourceHint?: string;
  /** Optional catalog key + note handler to pin/edit `customViNote` directly in the pane. */
  catalogKey?: string;
  entry?: CatalogEntry;
  onSaveNote?: (key: string, note: string | null) => Promise<unknown>;
  /** `"sheet"` renders a right-side drawer; `"panel"` renders an inline side pane for editors. */
  variant?: "sheet" | "panel";
  /** Override whether IPC settings load automatically. Defaults to `isTauri()`. */
  settingsEnabled?: boolean;
  /** Callback invoked when pinned AI settings are updated inside this pane. */
  onSettingsChanged?: (settings: CatalogAiSettings) => void;
  className?: string;
}

/**
 * Reusable side pane for user-triggered full-Markdown AI translation and deep
 * explanation. Strict privacy invariant: document content is sent to
 * `catalog_ai` ONLY when the user explicitly clicks Translate or Explain.
 */
export function CatalogAiPane({
  open = true,
  onOpenChange,
  title,
  markdown,
  app,
  onLoadMarkdown,
  allowMarkdownEdit = false,
  sourceHint,
  catalogKey,
  entry,
  onSaveNote,
  variant = "sheet",
  settingsEnabled,
  onSettingsChanged,
  className,
}: CatalogAiPaneProps) {
  const { ct } = useCatalogText();
  const ipcSettingsEnabled = settingsEnabled ?? isCatalogTauriRuntime();

  const [sourceText, setSourceText] = useState(markdown);
  const [loadingSource, setLoadingSource] = useState(false);
  const [sourceError, setSourceError] = useState<string | null>(null);

  const [activeAction, setActiveAction] = useState<CatalogAiAction | null>(
    null,
  );
  const [runningAction, setRunningAction] = useState<CatalogAiAction | null>(
    null,
  );
  const [result, setResult] = useState<string>("");
  const [aiError, setAiError] = useState<string | null>(null);

  const [showSettings, setShowSettings] = useState(false);
  const [aiSettings, setAiSettings] = useState<CatalogAiSettings | null>(null);

  useEffect(() => {
    setSourceText(markdown);
  }, [markdown]);

  // Reset transient output when switching to a different item/document
  useEffect(() => {
    setResult("");
    setAiError(null);
    setActiveAction(null);
    setSourceError(null);
  }, [title, catalogKey]);

  // Load non-secret pinned provider metadata when pane opens (never calls AI)
  useEffect(() => {
    if (!open || !ipcSettingsEnabled) return;
    let cancelled = false;
    catalogApi
      .getAiSettings()
      .then((settings) => {
        if (!cancelled) setAiSettings(settings);
      })
      .catch(() => {
        if (!cancelled) setAiSettings(null);
      });
    return () => {
      cancelled = true;
    };
  }, [open, ipcSettingsEnabled]);

  const ensureMarkdownLoaded = useCallback(async (): Promise<string> => {
    if (sourceText.trim().length > 0 || !onLoadMarkdown) {
      return sourceText;
    }
    setLoadingSource(true);
    setSourceError(null);
    try {
      const loaded = await onLoadMarkdown();
      setSourceText(loaded);
      return loaded;
    } catch (error) {
      const message = extractErrorMessage(error) || String(error);
      setSourceError(message);
      throw error;
    } finally {
      setLoadingSource(false);
    }
  }, [onLoadMarkdown, sourceText]);

  const runAction = useCallback(
    async (action: CatalogAiAction) => {
      if (runningAction || loadingSource) return;
      let doc = sourceText;
      if (doc.trim().length === 0 && onLoadMarkdown) {
        try {
          doc = await ensureMarkdownLoaded();
        } catch {
          return;
        }
      }
      if (doc.trim().length === 0) {
        setAiError(
          ct(
            "catalog.ai.emptyMarkdown",
            "No Markdown content to process.",
            "Chưa có nội dung Markdown để xử lý.",
          ),
        );
        return;
      }

      setActiveAction(action);
      setRunningAction(action);
      setAiError(null);
      try {
        const output = await catalogApi.runAi({
          markdown: doc,
          action,
          app,
        });
        setResult(typeof output === "string" ? output : String(output ?? ""));
      } catch (error) {
        setAiError(extractErrorMessage(error) || String(error));
      } finally {
        setRunningAction(null);
      }
    },
    [
      app,
      ct,
      ensureMarkdownLoaded,
      loadingSource,
      onLoadMarkdown,
      runningAction,
      sourceText,
    ],
  );

  const handleCopy = async () => {
    if (!result) return;
    try {
      await copyText(result);
      toast.success(
        ct("catalog.ai.copied", "Copied result", "Đã sao chép kết quả"),
        { closeButton: true },
      );
    } catch (error) {
      toast.error(
        ct("catalog.ai.copyFailed", "Copy failed", "Sao chép thất bại"),
        {
          description: extractErrorMessage(error) || String(error),
        },
      );
    }
  };

  const effectiveApp = aiSettings?.app || app;
  const targetAppName = APP_DISPLAY_NAME[effectiveApp as AppId] ?? effectiveApp;
  const pinnedBadgeText =
    aiSettings?.mode === "cli"
      ? `${targetAppName} · CLI${aiSettings.model ? ` / ${aiSettings.model}` : ""}`
      : aiSettings?.providerId
        ? `${targetAppName} · ${aiSettings.providerId}${aiSettings.model ? ` / ${aiSettings.model}` : ""}`
        : aiSettings?.model
          ? `${targetAppName} · ${aiSettings.model}`
          : ct(
              "catalog.ai.usingActiveDefault",
              `Active default (${targetAppName})`,
              `Mặc định (${targetAppName})`,
              { app: targetAppName },
            );

  const body = (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-start gap-2 border-b border-border px-4 py-3 pe-11">
        <div className="min-w-0 flex-1">
          {variant === "sheet" ? (
            <>
              <DialogTitle className="truncate text-section text-fg-1">
                {title}
              </DialogTitle>
              <DialogDescription className="mt-0.5 truncate text-caption text-fg-2">
                {pinnedBadgeText}
              </DialogDescription>
            </>
          ) : (
            <>
              <h2 className="m-0 truncate text-section text-fg-1">{title}</h2>
              <p className="m-0 mt-0.5 truncate text-caption text-fg-2">
                {pinnedBadgeText}
              </p>
            </>
          )}
        </div>
        {catalogKey && onSaveNote && (
          <CatalogNoteEditor
            catalogKey={catalogKey}
            itemLabel={title}
            entry={entry}
            onSaveNote={onSaveNote}
            alwaysVisible
          />
        )}
        <Button
          type="button"
          variant="quiet"
          size="icon-compact"
          aria-expanded={showSettings}
          aria-label={ct(
            "catalog.ai.settingsAria",
            "AI provider settings",
            "Cài đặt Provider AI",
          )}
          onClick={() => setShowSettings((prev) => !prev)}
        >
          <Settings2 className="h-4 w-4" strokeWidth={1.75} />
        </Button>
        {variant === "panel" && onOpenChange && (
          <Button
            type="button"
            variant="quiet"
            size="icon-compact"
            aria-label={ct(
              "catalog.ai.closeAria",
              "Close AI pane",
              "Đóng khung AI",
            )}
            onClick={() => onOpenChange(false)}
          >
            <X className="h-4 w-4" strokeWidth={1.75} />
          </Button>
        )}
      </div>

      {showSettings && (
        <div className="shrink-0 border-b border-border bg-subtle/40 p-3">
          <CatalogAiSettingsCard
            compact
            enabled={ipcSettingsEnabled}
            onSaved={(next) => {
              setAiSettings(next);
              onSettingsChanged?.(next);
            }}
          />
        </div>
      )}

      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-4 py-2.5">
        <Button
          type="button"
          variant="solid"
          size="compact"
          disabled={Boolean(runningAction) || loadingSource}
          onClick={() => void runAction("translate")}
        >
          {runningAction === "translate" ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <Languages className="h-3.5 w-3.5" strokeWidth={1.75} />
          )}
          {ct(
            "catalog.ai.translateButton",
            "Translate Markdown",
            "Dịch tài liệu",
          )}
        </Button>
        <Button
          type="button"
          variant="neutral"
          size="compact"
          disabled={Boolean(runningAction) || loadingSource}
          onClick={() => void runAction("explain")}
        >
          {runningAction === "explain" ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <Sparkles className="h-3.5 w-3.5" strokeWidth={1.75} />
          )}
          {ct("catalog.ai.explainButton", "AI Explain", "AI giải thích")}
        </Button>
        <div className="flex-1" />
        {result && (
          <Button
            type="button"
            variant="quiet"
            size="compact"
            onClick={() => void handleCopy()}
          >
            <Copy className="h-3.5 w-3.5" strokeWidth={1.75} />
            {ct("catalog.ai.copy", "Copy", "Sao chép")}
          </Button>
        )}
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-4">
        {allowMarkdownEdit && (
          <label className="flex flex-col gap-1.5">
            <span className="text-caption font-medium text-fg-2">
              {ct(
                "catalog.ai.sourceInputLabel",
                "Markdown content to send on click",
                "Nội dung Markdown gửi khi bấm",
              )}
            </span>
            <Textarea
              value={sourceText}
              rows={5}
              onChange={(event) => setSourceText(event.target.value)}
              placeholder={ct(
                "catalog.ai.sourceInputPlaceholder",
                "Paste or edit Markdown here…",
                "Dán hoặc sửa nội dung Markdown tại đây…",
              )}
              className="font-mono text-caption"
            />
          </label>
        )}

        {sourceHint && (
          <p className="m-0 rounded-control bg-subtle px-3 py-2 text-caption text-fg-2">
            {sourceHint}
          </p>
        )}

        {sourceError && (
          <div
            role="alert"
            className="rounded-control border border-danger/30 bg-danger-soft px-3 py-2 text-caption text-danger-text"
          >
            {sourceError}
          </div>
        )}

        {runningAction ? (
          <div
            role="status"
            className="flex items-center gap-2 py-8 text-body text-fg-2"
          >
            <Loader2 className="h-4 w-4 animate-spin" />
            {runningAction === "translate"
              ? ct(
                  "catalog.ai.translating",
                  "Translating document…",
                  "Đang dịch tài liệu…",
                )
              : ct(
                  "catalog.ai.explaining",
                  "Generating explanation…",
                  "Đang tạo giải thích…",
                )}
          </div>
        ) : aiError ? (
          <div
            role="alert"
            className="flex flex-col items-start gap-2 rounded-control border border-danger/30 bg-danger-soft px-3 py-3"
          >
            <span className="text-body text-danger-text">{aiError}</span>
            {activeAction && (
              <Button
                type="button"
                variant="neutral"
                size="compact"
                onClick={() => void runAction(activeAction)}
              >
                <RotateCw className="h-3.5 w-3.5" strokeWidth={1.75} />
                {ct("catalog.ai.retry", "Retry", "Thử lại")}
              </Button>
            )}
          </div>
        ) : result ? (
          <div className="min-w-0 rounded-panel border border-border bg-subtle/30 p-3.5">
            <div className="mb-2 text-caption font-semibold text-fg-2">
              {activeAction === "explain"
                ? ct(
                    "catalog.ai.explainHeading",
                    "AI Explanation",
                    "Giải thích từ AI",
                  )
                : ct(
                    "catalog.ai.translateHeading",
                    "Vietnamese Translation",
                    "Bản dịch Tiếng Việt",
                  )}
            </div>
            <SessionMarkdown content={result} />
          </div>
        ) : (
          <div className="py-8 text-center text-body text-fg-2">
            {ct(
              "catalog.ai.idleHint",
              "Click Translate Markdown or AI Explain to send this document on demand. Nothing is sent automatically.",
              "Bấm Dịch tài liệu hoặc AI giải thích để gửi nội dung theo yêu cầu. Không có dữ liệu nào được gửi tự động.",
            )}
          </div>
        )}
      </div>
    </div>
  );

  if (variant === "panel") {
    if (!open) return null;
    return (
      <aside
        aria-label={ct(
          "catalog.ai.paneAria",
          `AI translation and explanation for ${title}`,
          `Dịch và giải thích AI cho ${title}`,
          { name: title },
        )}
        className={cn(
          "flex min-h-0 flex-col overflow-hidden rounded-panel border border-border bg-surface text-fg-1",
          className,
        )}
      >
        {body}
      </aside>
    );
  }

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent
        width={520}
        closeLabel={ct(
          "catalog.ai.closeAria",
          "Close AI pane",
          "Đóng khung AI",
        )}
        dismissOnOutsideClick
        className={cn("p-0", className)}
      >
        {body}
      </SheetContent>
    </Sheet>
  );
}
