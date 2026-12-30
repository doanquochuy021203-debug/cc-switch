import { Languages, Loader2, Pin, RotateCw } from "lucide-react";
import type { CatalogEntry } from "@/lib/api/catalog";
import { HoverTip } from "@/components/ui/hover-tip";
import { cn } from "@/lib/utils";
import { CatalogNoteEditor } from "./CatalogNoteEditor";
import {
  getCatalogDisplayDescription,
  getCatalogOriginalDescription,
  isCatalogSourceChanged,
  useCatalogText,
} from "./catalogText";

export interface CatalogDescriptionProps {
  /** Canonical catalog key (`skill:<id>`, `repo:...`, `skillssh:...`, `plugin:...`, `agent:<id>`). */
  catalogKey: string;
  /** Human-readable item name for accessible labels. */
  itemLabel: string;
  /** Cached/translated catalog entry, if available. */
  entry?: CatalogEntry;
  /** Original description supplied by the list data source (may be empty for skills.sh). */
  fallbackDescription?: string;
  /** Whether the active UI locale should prefer Vietnamese translations. */
  isVi: boolean;
  /** True while this row is actively translating or fetching SKILL.md header. */
  isTranslating?: boolean;
  /** Translation/fetch error message, if the last attempt failed. */
  error?: string;
  /** Save or clear (`null` removes pin lock) a custom Vietnamese note. */
  onSaveNote: (key: string, note: string | null) => Promise<unknown>;
  /** Optional explicit translate handler for manual per-row translation. */
  onTranslate?: () => void;
  /** Override whether this row can be translated (e.g. skills.sh with GitHub ref). */
  canTranslate?: boolean;
  /** Optional explicit retry handler when `error` is set. */
  onRetry?: () => void;
  /** Fallback text displayed when no description is available yet (e.g. `"skills.sh · owner/repo"`). */
  emptyLabel?: string;
  /** Optional DOM id on the description text span (for `aria-describedby`). */
  descriptionId?: string;
  /** Truncate to a single line for dense list rows. Defaults to `true`. */
  singleLine?: boolean;
  /** Always show the note edit button without requiring row hover. */
  alwaysShowEdit?: boolean;
  /** Root element tag (`"p"` keeps semantic paragraph structure in plugin rows). */
  as?: "div" | "p";
  className?: string;
}

/**
 * Displays a localized catalog description while preserving the original English
 * text on hover and providing an inline edit/lock/unlock control for custom
 * Vietnamese notes.
 */
export function CatalogDescription({
  catalogKey,
  itemLabel,
  entry,
  fallbackDescription,
  isVi,
  isTranslating = false,
  error,
  onSaveNote,
  onTranslate,
  canTranslate,
  onRetry,
  emptyLabel,
  descriptionId,
  singleLine = true,
  alwaysShowEdit = false,
  as = "div",
  className,
}: CatalogDescriptionProps) {
  const { ct } = useCatalogText();
  const isPinned = Boolean(entry?.customViNote?.trim());
  const displayed = getCatalogDisplayDescription(
    entry,
    fallbackDescription,
    isVi,
  );
  const original = getCatalogOriginalDescription(entry, fallbackDescription);
  const showOriginalHint = Boolean(original && original !== displayed);
  const textToShow = displayed || emptyLabel || "";
  const tooltipContent = showOriginalHint
    ? `${ct("catalog.originalPrefix", "Original: ", "Gốc: ")}${original}`
    : original || undefined;

  const hasTranslated = Boolean(entry?.translated?.trim());
  const sourceChanged = Boolean(
    fallbackDescription?.trim() &&
      isCatalogSourceChanged(entry, fallbackDescription),
  );
  const translatable = canTranslate ?? Boolean(original);
  const showTranslateButton = Boolean(
    isVi &&
      onTranslate &&
      !isTranslating &&
      !error &&
      !isPinned &&
      translatable &&
      (!hasTranslated || sourceChanged),
  );

  const textNode = (
    <span
      id={descriptionId}
      title={showOriginalHint ? undefined : original || textToShow || undefined}
      data-original={original || undefined}
      className={cn(
        "min-w-0 text-caption text-fg-2",
        singleLine ? "truncate" : "break-words",
        !displayed && emptyLabel && "text-fg-3",
      )}
    >
      {isPinned && (
        <Pin
          aria-hidden="true"
          className="me-1 inline-block h-3 w-3 align-[-2px] text-accent-text"
          strokeWidth={2}
        />
      )}
      {textToShow}
    </span>
  );

  const Root = as;

  return (
    <Root
      className={cn(
        "m-0 flex min-w-0 items-center gap-1",
        singleLine ? "whitespace-nowrap" : "flex-wrap",
        className,
      )}
    >
      {textToShow &&
        (showOriginalHint && tooltipContent ? (
          <HoverTip
            align="start"
            contentClassName="max-w-[460px] select-text rounded-md px-3 py-2 text-left font-normal leading-snug whitespace-normal break-words"
            content={
              <span className="block max-h-[132px] overflow-y-auto pe-1">
                {tooltipContent}
              </span>
            }
          >
            <span className={cn("min-w-0", singleLine && "truncate")}>
              {textNode}
            </span>
          </HoverTip>
        ) : (
          textNode
        ))}

      {isTranslating && (
        <span
          role="status"
          aria-label={ct("catalog.translating", "Translating…", "Đang dịch…")}
          className="inline-flex shrink-0 items-center text-fg-3"
        >
          <Loader2 className="h-3 w-3 animate-spin" />
        </span>
      )}

      {!isTranslating && error && onRetry && (
        <HoverTip
          contentClassName="max-w-[360px] rounded-md px-3 py-2 text-left font-normal leading-snug whitespace-normal break-words"
          content={ct(
            "catalog.translateError",
            `Translation failed: ${error}. Click to retry.`,
            `Dịch thất bại: ${error}. Bấm để thử lại.`,
            { error },
          )}
        >
          <button
            type="button"
            aria-label={ct(
              "catalog.retryAria",
              `Retry translation for ${itemLabel}`,
              `Thử dịch lại ${itemLabel}`,
              { name: itemLabel },
            )}
            onClick={(event) => {
              event.stopPropagation();
              onRetry();
            }}
            className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-control text-warning-text transition-colors hover:bg-subtle focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <RotateCw className="h-3 w-3" strokeWidth={2} />
          </button>
        </HoverTip>
      )}

      {showTranslateButton && onTranslate && (
        <button
          type="button"
          aria-label={ct(
            "catalog.translateAria",
            `Translate description for ${itemLabel}`,
            `Dịch mô tả cho ${itemLabel}`,
            { name: itemLabel },
          )}
          onClick={(event) => {
            event.stopPropagation();
            onTranslate();
          }}
          className="inline-flex h-5 shrink-0 items-center gap-1 rounded-control px-1.5 text-[11px] font-medium text-fg-3 transition-colors hover:bg-subtle hover:text-fg-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Languages className="h-3 w-3 shrink-0" strokeWidth={1.75} />
          <span>{ct("catalog.translateButton", "Translate", "Dịch")}</span>
        </button>
      )}

      <CatalogNoteEditor
        catalogKey={catalogKey}
        itemLabel={itemLabel}
        entry={entry}
        fallbackDescription={fallbackDescription}
        onSaveNote={onSaveNote}
        alwaysVisible={alwaysShowEdit}
      />
    </Root>
  );
}
