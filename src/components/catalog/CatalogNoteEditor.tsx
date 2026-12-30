import { useEffect, useState } from "react";
import { Loader2, Lock, Pencil, Pin, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Textarea } from "@/components/ui/textarea";
import type { CatalogEntry } from "@/lib/api/catalog";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import { useCatalogText } from "./catalogText";

export interface CatalogNoteEditorProps {
  /** Canonical catalog key (e.g. `skill:<id>`, `plugin:<app>:<id>`). */
  catalogKey: string;
  /** Human-readable item name for accessible button labels. */
  itemLabel: string;
  /** Current cached/pinned catalog entry, if loaded. */
  entry?: CatalogEntry;
  /** Fallback source description when `entry.original` is not populated. */
  fallbackDescription?: string;
  /** Save (`string`) or unlock/clear (`null`) the custom Vietnamese note. */
  onSaveNote: (key: string, note: string | null) => Promise<unknown>;
  /** Keep the trigger button visibly prominent even before hover. */
  alwaysVisible?: boolean;
  /** Optional custom trigger button text. */
  triggerLabel?: string;
  className?: string;
}

/**
 * Popover editor for pinning, editing, or unlocking a custom Vietnamese note
 * (`customViNote`) that auto-translation will never overwrite.
 */
export function CatalogNoteEditor({
  catalogKey,
  itemLabel,
  entry,
  fallbackDescription,
  onSaveNote,
  alwaysVisible = false,
  triggerLabel,
  className,
}: CatalogNoteEditorProps) {
  const { ct } = useCatalogText();
  const pinnedNote = entry?.customViNote?.trim() ?? "";
  const isPinned = pinnedNote.length > 0;
  const originalText =
    entry?.original?.trim() || fallbackDescription?.trim() || "";
  const translatedText = entry?.translated?.trim() ?? "";

  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(pinnedNote);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setDraft(pinnedNote);
      setError(null);
    }
  }, [open, pinnedNote]);

  const stopEvent = (event: React.SyntheticEvent) => {
    event.stopPropagation();
  };

  const handleSave = async () => {
    if (saving) return;
    const trimmed = draft.trim();
    setSaving(true);
    setError(null);
    try {
      await onSaveNote(catalogKey, trimmed.length > 0 ? trimmed : null);
      setOpen(false);
    } catch (err) {
      setError(extractErrorMessage(err) || String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleUnlock = async () => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      await onSaveNote(catalogKey, null);
      setDraft("");
      setOpen(false);
    } catch (err) {
      setError(extractErrorMessage(err) || String(err));
    } finally {
      setSaving(false);
    }
  };

  const ariaLabel = isPinned
    ? ct(
        "catalog.note.editPinnedAria",
        `Edit pinned Vietnamese note for ${itemLabel}`,
        `Sửa ghi chú Tiếng Việt đã ghim cho ${itemLabel}`,
        { name: itemLabel },
      )
    : ct(
        "catalog.note.addAria",
        `Add custom Vietnamese note for ${itemLabel}`,
        `Thêm ghi chú Tiếng Việt riêng cho ${itemLabel}`,
        { name: itemLabel },
      );

  const tipText = isPinned
    ? ct(
        "catalog.note.pinnedTooltip",
        "Pinned note (locked from auto-translate). Click to edit or unlock.",
        "Ghi chú đã ghim (khoá khỏi dịch tự động). Bấm để sửa hoặc mở khoá.",
      )
    : ct(
        "catalog.note.addTooltip",
        "Pin custom Vietnamese note",
        "Ghim ghi chú Tiếng Việt cá nhân",
      );

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <HoverTip content={tipText}>
        <PopoverTrigger asChild>
          <button
            type="button"
            aria-label={ariaLabel}
            aria-pressed={isPinned}
            onClick={stopEvent}
            onPointerDown={stopEvent}
            className={cn(
              "inline-flex shrink-0 items-center gap-1 rounded-control text-caption transition-opacity focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
              triggerLabel ? "h-6 px-2" : "h-5 w-5 justify-center",
              isPinned
                ? "text-accent-text opacity-100 hover:bg-subtle"
                : alwaysVisible
                  ? "text-fg-3 opacity-80 hover:bg-subtle hover:text-fg-1 hover:opacity-100"
                  : "text-fg-3 opacity-0 hover:bg-subtle hover:text-fg-1 group-hover:opacity-100",
              className,
            )}
          >
            {isPinned ? (
              <Pin className="h-3 w-3 shrink-0" strokeWidth={2} />
            ) : (
              <Pencil className="h-3 w-3 shrink-0" strokeWidth={1.75} />
            )}
            {triggerLabel && <span>{triggerLabel}</span>}
          </button>
        </PopoverTrigger>
      </HoverTip>
      <PopoverContent
        align="start"
        sideOffset={6}
        collisionPadding={8}
        onClick={stopEvent}
        onKeyDown={(event) => {
          if (event.key === "Escape") return;
          event.stopPropagation();
        }}
        className="z-[120] flex max-h-[min(80vh,520px)] w-[340px] flex-col gap-3 overflow-y-auto rounded-panel border border-border bg-surface p-3.5 text-fg-1 shadow-v7-md outline-none"
      >
        <div className="flex items-center gap-1.5">
          <Lock className="h-3.5 w-3.5 shrink-0 text-fg-2" strokeWidth={2} />
          <h3 className="m-0 min-w-0 flex-1 truncate text-body font-semibold text-fg-1">
            {ct(
              "catalog.note.title",
              "Custom Vietnamese note",
              "Ghi chú Tiếng Việt cá nhân",
            )}
          </h3>
        </div>

        {(originalText || translatedText) && (
          <div className="flex max-h-[160px] flex-col gap-1.5 overflow-y-auto scroll-stable rounded-control bg-subtle px-2.5 py-2 text-caption">
            {originalText && (
              <div className="min-w-0">
                <span className="font-medium text-fg-3">
                  {ct("catalog.note.originalLabel", "Original: ", "Gốc: ")}
                </span>
                <span className="text-fg-2">{originalText}</span>
              </div>
            )}
            {translatedText && translatedText !== originalText && (
              <div className="min-w-0">
                <span className="font-medium text-fg-3">
                  {ct("catalog.note.autoLabel", "Auto VI: ", "Dịch tự động: ")}
                </span>
                <span className="text-fg-2">{translatedText}</span>
              </div>
            )}
          </div>
        )}

        <label className="flex flex-col gap-1.5">
          <span className="text-caption font-medium text-fg-2">
            {ct(
              "catalog.note.fieldLabel",
              "Pinned description / note (locked from auto-translate)",
              "Mô tả / ghi chú ghim (khoá khỏi dịch tự động)",
            )}
          </span>
          <Textarea
            value={draft}
            disabled={saving}
            rows={3}
            onChange={(event) => setDraft(event.target.value)}
            placeholder={ct(
              "catalog.note.placeholder",
              "Enter a custom Vietnamese summary or usage note…",
              "Nhập tóm tắt hoặc ghi chú cách dùng bằng Tiếng Việt…",
            )}
            className="min-h-[76px] resize-y text-body"
          />
        </label>

        {error && (
          <p role="alert" className="m-0 text-caption text-danger-text">
            {error}
          </p>
        )}

        <div className="flex items-center gap-2 pt-0.5">
          {isPinned && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              disabled={saving}
              onClick={() => void handleUnlock()}
              className="text-danger-text hover:text-danger-text"
            >
              <Trash2 className="h-3.5 w-3.5" strokeWidth={1.75} />
              {ct("catalog.note.unlock", "Unlock", "Mở khoá")}
            </Button>
          )}
          <div className="flex-1" />
          <Button
            type="button"
            variant="neutral"
            size="compact"
            disabled={saving}
            onClick={() => setOpen(false)}
          >
            {ct("catalog.note.cancel", "Cancel", "Huỷ")}
          </Button>
          <Button
            type="button"
            variant="solid"
            size="compact"
            disabled={saving}
            onClick={() => void handleSave()}
          >
            {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {draft.trim().length > 0
              ? ct("catalog.note.saveLock", "Save & lock", "Lưu & khoá")
              : ct("catalog.note.clear", "Clear", "Xoá ghim")}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}
