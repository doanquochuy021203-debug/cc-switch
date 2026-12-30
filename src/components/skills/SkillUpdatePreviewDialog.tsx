import { useCallback, useEffect, useMemo, useState } from "react";
import { AlertTriangle, FileText, Loader2, RotateCw } from "lucide-react";
import { toast } from "@/lib/toast";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { V7Dialog } from "@/components/mcp/formBits";
import { useCatalogText } from "@/components/catalog";
import { skillEditorApi, type SkillUpdatePreview } from "@/lib/api/skillEditor";
import { useConfirmSkillUpdate } from "@/hooks/useSkillEditor";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";

export interface SkillUpdatePreviewTarget {
  id: string;
  name: string;
  localOverride?: boolean;
  pluginNames?: string[];
}

export interface SkillUpdatePreviewDialogProps {
  open: boolean;
  queue: SkillUpdatePreviewTarget[];
  onClose: () => void;
  onCompleted?: (updatedCount: number) => void;
}

interface DiffLine {
  kind: "context" | "removed" | "added";
  text: string;
  beforeLine?: number;
  afterLine?: number;
}

const MAX_LCS_CELLS = 400_000;

function computeLineDiff(
  before: string,
  after: string,
): {
  lines: DiffLine[];
  truncated: boolean;
} {
  const a = before.replace(/\r\n/g, "\n").split("\n");
  const b = after.replace(/\r\n/g, "\n").split("\n");

  if (before === after) {
    return {
      lines: a.map((text, idx) => ({
        kind: "context",
        text,
        beforeLine: idx + 1,
        afterLine: idx + 1,
      })),
      truncated: false,
    };
  }

  // Trim shared prefix & suffix to keep DP matrix tiny on large docs
  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < a.length - prefix &&
    suffix < b.length - prefix &&
    a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const midA = a.slice(prefix, a.length - suffix);
  const midB = b.slice(prefix, b.length - suffix);
  const lines: DiffLine[] = [];

  for (let i = 0; i < prefix; i += 1) {
    lines.push({
      kind: "context",
      text: a[i],
      beforeLine: i + 1,
      afterLine: i + 1,
    });
  }

  if (midA.length * midB.length > MAX_LCS_CELLS) {
    for (let i = 0; i < midA.length; i += 1) {
      lines.push({
        kind: "removed",
        text: midA[i],
        beforeLine: prefix + i + 1,
      });
    }
    for (let j = 0; j < midB.length; j += 1) {
      lines.push({
        kind: "added",
        text: midB[j],
        afterLine: prefix + j + 1,
      });
    }
    for (let i = 0; i < suffix; i += 1) {
      lines.push({
        kind: "context",
        text: a[a.length - suffix + i],
        beforeLine: a.length - suffix + i + 1,
        afterLine: b.length - suffix + i + 1,
      });
    }
    return { lines, truncated: true };
  }

  const m = midA.length;
  const n = midB.length;
  const dp = new Int32Array((m + 1) * (n + 1));
  const cols = n + 1;
  for (let i = m - 1; i >= 0; i -= 1) {
    for (let j = n - 1; j >= 0; j -= 1) {
      dp[i * cols + j] =
        midA[i] === midB[j]
          ? dp[(i + 1) * cols + j + 1] + 1
          : Math.max(dp[(i + 1) * cols + j], dp[i * cols + j + 1]);
    }
  }

  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    if (midA[i] === midB[j]) {
      lines.push({
        kind: "context",
        text: midA[i],
        beforeLine: prefix + i + 1,
        afterLine: prefix + j + 1,
      });
      i += 1;
      j += 1;
    } else if (dp[(i + 1) * cols + j] >= dp[i * cols + j + 1]) {
      lines.push({
        kind: "removed",
        text: midA[i],
        beforeLine: prefix + i + 1,
      });
      i += 1;
    } else {
      lines.push({
        kind: "added",
        text: midB[j],
        afterLine: prefix + j + 1,
      });
      j += 1;
    }
  }
  while (i < m) {
    lines.push({
      kind: "removed",
      text: midA[i],
      beforeLine: prefix + i + 1,
    });
    i += 1;
  }
  while (j < n) {
    lines.push({
      kind: "added",
      text: midB[j],
      afterLine: prefix + j + 1,
    });
    j += 1;
  }

  for (let k = 0; k < suffix; k += 1) {
    lines.push({
      kind: "context",
      text: a[a.length - suffix + k],
      beforeLine: a.length - suffix + k + 1,
      afterLine: b.length - suffix + k + 1,
    });
  }

  return { lines, truncated: false };
}

function shortRev(rev: string): string {
  return rev.length > 12 ? rev.slice(0, 12) : rev;
}

/**
 * Guarded update preview dialog for protected skills (Local Override, plugin-
 * supplied updates, or upstream changes requiring explicit confirmation).
 * Confirms overwrite using exact `revision` + `sourceRevision` preconditions.
 */
export function SkillUpdatePreviewDialog({
  open,
  queue,
  onClose,
  onCompleted,
}: SkillUpdatePreviewDialogProps) {
  const { ct } = useCatalogText();
  const confirmMutation = useConfirmSkillUpdate();

  const [index, setIndex] = useState(0);
  const [updatedCount, setUpdatedCount] = useState(0);
  const [loading, setLoading] = useState(false);
  const [preview, setPreview] = useState<SkillUpdatePreview | null>(null);
  const [error, setError] = useState<string | null>(null);

  const current = queue[index];

  const loadPreview = useCallback(async (id: string) => {
    setLoading(true);
    setError(null);
    setPreview(null);
    try {
      const result = await skillEditorApi.previewUpdate(id);
      setPreview(result);
    } catch (err) {
      setError(extractErrorMessage(err) || String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open) {
      setIndex(0);
      setUpdatedCount(0);
      setPreview(null);
      setError(null);
      return;
    }
    if (current) {
      void loadPreview(current.id);
    }
  }, [open, current?.id, loadPreview]);

  const diff = useMemo(() => {
    if (!preview) return null;
    return computeLineDiff(preview.before, preview.after);
  }, [preview]);

  const counts = useMemo(() => {
    if (!diff) return { added: 0, removed: 0 };
    let added = 0;
    let removed = 0;
    for (const line of diff.lines) {
      if (line.kind === "added") added += 1;
      if (line.kind === "removed") removed += 1;
    }
    return { added, removed };
  }, [diff]);

  const advance = (nextUpdatedCount: number) => {
    if (index + 1 < queue.length) {
      setIndex(index + 1);
      setUpdatedCount(nextUpdatedCount);
      return;
    }
    onCompleted?.(nextUpdatedCount);
    onClose();
  };

  const handleConfirm = async () => {
    if (!current || !preview || confirmMutation.isPending) return;
    setError(null);
    try {
      await confirmMutation.mutateAsync({
        id: current.id,
        revision: preview.revision,
        sourceRevision: preview.sourceRevision,
      });
      toast.success(
        ct(
          "skills.updatePreview.updatedOne",
          `Updated ${current.name}`,
          `Đã cập nhật ${current.name}`,
          { name: current.name },
        ),
        { closeButton: true },
      );
      advance(updatedCount + 1);
    } catch (err) {
      setError(extractErrorMessage(err) || String(err));
    }
  };

  const busy = loading || confirmMutation.isPending;
  const hasMore = index + 1 < queue.length;

  return (
    <V7Dialog
      open={open && Boolean(current)}
      width={780}
      className="flex max-h-[calc(100vh-48px)] flex-col overflow-hidden"
      onOpenChange={(next) => {
        if (!next && !confirmMutation.isPending) onClose();
      }}
    >
      <div className="flex shrink-0 flex-col gap-1">
        <div className="flex items-center gap-2">
          <DialogTitle className="min-w-0 truncate text-section">
            {ct(
              "skills.updatePreview.title",
              `Review update: ${current?.name ?? ""}`,
              `Xem trước cập nhật: ${current?.name ?? ""}`,
              { name: current?.name ?? "" },
            )}
          </DialogTitle>
          {queue.length > 1 && (
            <span className="shrink-0 rounded-full bg-subtle px-2 py-0.5 text-caption tabular-nums text-fg-2">
              {index + 1} / {queue.length}
            </span>
          )}
        </div>
        <DialogDescription className="text-caption text-fg-2">
          {ct(
            "skills.updatePreview.subtitle",
            "Review the upstream changes below before overwriting your local files.",
            "Xem lại thay đổi từ nguồn gốc bên dưới trước khi ghi đè tệp cục bộ.",
          )}
        </DialogDescription>
      </div>

      {(current?.localOverride || (current?.pluginNames?.length ?? 0) > 0) && (
        <div
          role="note"
          className="flex shrink-0 items-start gap-2 rounded-control border border-warning/40 bg-warning-soft px-3 py-2 text-caption text-warning-text"
        >
          <AlertTriangle
            className="mt-0.5 h-3.5 w-3.5 shrink-0"
            strokeWidth={2}
          />
          <div className="min-w-0 space-y-0.5">
            {current?.localOverride && (
              <p className="m-0 font-medium">
                {ct(
                  "skills.updatePreview.localOverrideWarning",
                  "This skill has local modifications (Local Override). Confirming will overwrite local changes with upstream content.",
                  "Skill này đã được sửa cục bộ (Ghi đè cục bộ). Xác nhận sẽ ghi đè thay đổi cục bộ bằng nội dung từ nguồn gốc.",
                )}
              </p>
            )}
            {(current?.pluginNames?.length ?? 0) > 0 && (
              <p className="m-0">
                {ct(
                  "skills.updatePreview.pluginOrigin",
                  `Origin plugin: ${current.pluginNames!.join(", ")}`,
                  `Plugin nguồn: ${current.pluginNames!.join(", ")}`,
                  { plugins: current.pluginNames!.join(", ") },
                )}
              </p>
            )}
          </div>
        </div>
      )}

      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto">
        {loading ? (
          <div
            role="status"
            className="flex items-center justify-center gap-2 py-12 text-body text-fg-2"
          >
            <Loader2 className="h-4 w-4 animate-spin" />
            {ct(
              "skills.updatePreview.loading",
              "Fetching upstream diff…",
              "Đang tải bản so sánh cập nhật…",
            )}
          </div>
        ) : error ? (
          <div
            role="alert"
            className="flex flex-col items-start gap-2 rounded-control border border-danger/30 bg-danger-soft px-3.5 py-3 text-body text-danger-text"
          >
            <span>{error}</span>
            {current && (
              <Button
                type="button"
                variant="neutral"
                size="compact"
                disabled={confirmMutation.isPending}
                onClick={() => void loadPreview(current.id)}
              >
                <RotateCw className="h-3.5 w-3.5" strokeWidth={1.75} />
                {ct(
                  "skills.updatePreview.reload",
                  "Reload preview",
                  "Tải lại bản xem trước",
                )}
              </Button>
            )}
          </div>
        ) : preview && diff ? (
          <>
            <div className="flex flex-wrap items-center gap-2 text-caption text-fg-2">
              <span className="inline-flex items-center gap-1 rounded-control bg-subtle px-2 py-0.5 font-mono text-fg-1">
                {ct(
                  "skills.updatePreview.localRev",
                  `Local: ${shortRev(preview.revision)}`,
                  `Cục bộ: ${shortRev(preview.revision)}`,
                  { rev: shortRev(preview.revision) },
                )}
              </span>
              <span aria-hidden="true">→</span>
              <span className="inline-flex items-center gap-1 rounded-control bg-subtle px-2 py-0.5 font-mono text-fg-1">
                {ct(
                  "skills.updatePreview.upstreamRev",
                  `Upstream: ${shortRev(preview.sourceRevision)}`,
                  `Nguồn gốc: ${shortRev(preview.sourceRevision)}`,
                  { rev: shortRev(preview.sourceRevision) },
                )}
              </span>
              <div className="flex-1" />
              <span className="font-mono text-fg-2">
                +{counts.added} / -{counts.removed}
              </span>
            </div>

            {preview.files.length > 0 && (
              <div className="rounded-control border border-border bg-subtle/40 p-2.5">
                <div className="mb-1.5 text-caption font-semibold text-fg-2">
                  {ct(
                    "skills.updatePreview.filesHeading",
                    `Affected files (${preview.files.length})`,
                    `Tệp bị ảnh hưởng (${preview.files.length})`,
                    { count: preview.files.length },
                  )}
                </div>
                <ul
                  aria-label={ct(
                    "skills.updatePreview.filesAria",
                    "Affected files",
                    "Danh sách tệp bị ảnh hưởng",
                  )}
                  className="m-0 flex max-h-24 list-none flex-wrap gap-1.5 overflow-y-auto p-0"
                >
                  {preview.files.map((file) => (
                    <li
                      key={file}
                      className="inline-flex items-center gap-1 rounded-control border border-border bg-surface px-2 py-0.5 font-mono text-caption text-fg-1"
                    >
                      <FileText
                        className="h-3 w-3 shrink-0 text-fg-3"
                        strokeWidth={1.75}
                      />
                      <span>{file}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            <div className="min-h-[200px] overflow-auto rounded-control border border-border bg-surface font-mono text-caption">
              {diff.truncated && (
                <div className="border-b border-border bg-subtle px-3 py-1.5 text-caption text-fg-2">
                  {ct(
                    "skills.updatePreview.simplifiedDiff",
                    "Large file diff shown as removed/added sections.",
                    "Tệp lớn được hiển thị theo khối dòng xóa/thêm.",
                  )}
                </div>
              )}
              <table
                aria-label={ct(
                  "skills.updatePreview.diffAria",
                  "Before and after diff",
                  "So sánh trước và sau",
                )}
                className="w-full border-collapse"
              >
                <tbody>
                  {diff.lines.map((line, idx) => (
                    <tr
                      key={idx}
                      className={cn(
                        line.kind === "removed" &&
                          "bg-danger-soft/70 text-danger-text",
                        line.kind === "added" &&
                          "bg-success-soft/70 text-fg-1 dark:text-fg-1",
                        line.kind === "context" && "text-fg-2",
                      )}
                    >
                      <td className="w-10 select-none px-2 py-0.5 text-right text-fg-3 tabular-nums">
                        {line.beforeLine ?? ""}
                      </td>
                      <td className="w-10 select-none px-2 py-0.5 text-right text-fg-3 tabular-nums">
                        {line.afterLine ?? ""}
                      </td>
                      <td className="w-5 select-none px-1 py-0.5 text-center font-semibold">
                        {line.kind === "removed"
                          ? "−"
                          : line.kind === "added"
                            ? "+"
                            : " "}
                      </td>
                      <td className="whitespace-pre-wrap break-all pe-3 py-0.5">
                        {line.text || " "}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </>
        ) : null}
      </div>

      <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 pt-1">
        {hasMore && (
          <Button
            type="button"
            variant="quiet"
            size="regular"
            disabled={confirmMutation.isPending}
            onClick={() => advance(updatedCount)}
          >
            {ct("skills.updatePreview.skip", "Skip this skill", "Bỏ qua skill")}
          </Button>
        )}
        <Button
          type="button"
          variant="neutral"
          size="regular"
          disabled={confirmMutation.isPending}
          onClick={onClose}
        >
          {ct("common.cancel", "Cancel", "Hủy")}
        </Button>
        <Button
          type="button"
          variant="solid"
          size="regular"
          disabled={busy || !preview}
          onClick={() => void handleConfirm()}
        >
          {confirmMutation.isPending && (
            <Loader2 className="h-4 w-4 animate-spin" />
          )}
          {ct(
            "skills.updatePreview.confirmOverwrite",
            "Confirm update",
            "Xác nhận cập nhật",
          )}
        </Button>
      </div>
    </V7Dialog>
  );
}
