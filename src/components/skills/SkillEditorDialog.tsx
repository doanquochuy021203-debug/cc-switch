import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  FilePlus,
  FileText,
  Folder,
  FolderOpen,
  Loader2,
  Puzzle,
  RotateCcw,
  RotateCw,
  Save,
  Sparkles,
  Trash2,
  Undo2,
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
  skillEditorApi,
  slugifySkillDirectory,
  validateSkillDirectory,
  validateSkillRelativePath,
  type SkillWorkspace,
} from "@/lib/api/skillEditor";
import { useSaveSkillWorkspace } from "@/hooks/useSkillEditor";
import {
  buildInitialSkillMarkdown,
  parseSkillFrontmatter,
  updateSkillFrontmatter,
} from "@/lib/skillFrontmatter";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";

const SKILL_MD = "SKILL.md";

interface FileTreeNode {
  name: string;
  path: string;
  kind: "folder" | "file";
  children: FileTreeNode[];
}

function buildFileTree(paths: string[]): FileTreeNode[] {
  const root: FileTreeNode = {
    name: "",
    path: "",
    kind: "folder",
    children: [],
  };

  for (const rawPath of paths) {
    const parts = rawPath.split("/");
    let current = root;
    for (let i = 0; i < parts.length; i += 1) {
      const part = parts[i];
      const isFile = i === parts.length - 1;
      const nodePath = parts.slice(0, i + 1).join("/");
      let existing = current.children.find(
        (child) =>
          child.name === part && child.kind === (isFile ? "file" : "folder"),
      );
      if (!existing) {
        existing = {
          name: part,
          path: nodePath,
          kind: isFile ? "file" : "folder",
          children: [],
        };
        current.children.push(existing);
      }
      current = existing;
    }
  }

  const sortNodes = (nodes: FileTreeNode[]): FileTreeNode[] => {
    nodes.sort((a, b) => {
      if (a.path === SKILL_MD) return -1;
      if (b.path === SKILL_MD) return 1;
      if (a.kind !== b.kind) return a.kind === "folder" ? -1 : 1;
      return a.name.localeCompare(b.name);
    });
    for (const node of nodes) {
      if (node.kind === "folder") sortNodes(node.children);
    }
    return nodes;
  };

  return sortNodes(root.children);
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

export interface SkillEditorDialogProps {
  open: boolean;
  /** `null` creates a new skill; non-null edits an existing skill workspace. */
  skillId: string | null;
  /** Optional display name hint used before workspace finishes loading. */
  initialName?: string;
  /** Active application identifier passed to `CatalogAiPane`. */
  app: string;
  /** Optional catalog key + entry + note callback for pinned notes. */
  catalogKey?: string;
  catalogEntry?: CatalogEntry;
  onSaveNote?: (key: string, note: string | null) => Promise<unknown>;
  /** Origin plugin names if this skill is supplied by plugins. */
  pluginNames?: string[];
  onOpenPlugins?: () => void;
  onSaved?: (workspace: SkillWorkspace) => void;
  onClose: () => void;
}

export function SkillEditorDialog({
  open,
  skillId,
  initialName,
  app,
  catalogKey,
  catalogEntry,
  onSaveNote,
  pluginNames = [],
  onOpenPlugins,
  onSaved,
  onClose,
}: SkillEditorDialogProps) {
  const { ct } = useCatalogText();
  const darkMode = useDocumentDarkMode();
  const saveMutation = useSaveSkillWorkspace();

  const isCreate = skillId === null;

  const [workspace, setWorkspace] = useState<SkillWorkspace | null>(null);
  const [loadingWorkspace, setLoadingWorkspace] = useState(false);
  const [workspaceError, setWorkspaceError] = useState<string | null>(null);

  const [directory, setDirectory] = useState("");
  const [directoryTouched, setDirectoryTouched] = useState(false);
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");

  // Loaded baseline contents from disk (path -> content)
  const [baselineFiles, setBaselineFiles] = useState<Record<string, string>>(
    {},
  );
  // Current edited / newly created contents (path -> content)
  const [stagedContents, setStagedContents] = useState<Record<string, string>>(
    {},
  );
  // Paths staged for deletion
  const [stagedDeletes, setStagedDeletes] = useState<Set<string>>(new Set());
  // Paths created in this editing session (not on disk yet)
  const [createdFiles, setCreatedFiles] = useState<Set<string>>(new Set());

  const [activeFile, setActiveFile] = useState<string>(SKILL_MD);
  const [loadingFile, setLoadingFile] = useState<string | null>(null);
  const [fileError, setFileError] = useState<string | null>(null);

  const [expandedFolders, setExpandedFolders] = useState<Set<string>>(
    new Set(),
  );
  const [newFileOpen, setNewFileOpen] = useState(false);
  const [newFilePath, setNewFilePath] = useState("");
  const [newFileError, setNewFileError] = useState<string | null>(null);

  const [saveError, setSaveError] = useState<string | null>(null);
  const [aiOpen, setAiOpen] = useState(false);
  const [confirmDiscardOpen, setConfirmDiscardOpen] = useState(false);
  const pendingActionRef = useRef<"close" | "reload" | null>(null);

  const resetForCreate = useCallback(() => {
    const starter = buildInitialSkillMarkdown("", "");
    setWorkspace(null);
    setWorkspaceError(null);
    setSaveError(null);
    setFileError(null);
    setDirectory("");
    setDirectoryTouched(false);
    setName("");
    setDescription("");
    setBaselineFiles({});
    setStagedContents({ [SKILL_MD]: starter });
    setStagedDeletes(new Set());
    setCreatedFiles(new Set([SKILL_MD]));
    setActiveFile(SKILL_MD);
    setExpandedFolders(new Set());
    setNewFileOpen(false);
    setNewFilePath("");
    setNewFileError(null);
    setAiOpen(false);
  }, []);

  const loadExistingWorkspace = useCallback(async (id: string) => {
    setLoadingWorkspace(true);
    setWorkspaceError(null);
    setSaveError(null);
    setFileError(null);
    try {
      const ws = await skillEditorApi.getWorkspace(id);
      const skillMd = await skillEditorApi.readFile(id, SKILL_MD);
      const parsed = parseSkillFrontmatter(skillMd);
      setWorkspace(ws);
      setDirectory(ws.directory);
      setDirectoryTouched(true);
      setName(parsed.name ?? ws.name);
      setDescription(parsed.description ?? ws.description);
      setBaselineFiles({ [SKILL_MD]: skillMd });
      setStagedContents({});
      setStagedDeletes(new Set());
      setCreatedFiles(new Set());
      setActiveFile(SKILL_MD);

      // Expand top-level folders by default for discoverability
      const topFolders = new Set<string>();
      for (const filePath of ws.files) {
        const slashIdx = filePath.indexOf("/");
        if (slashIdx > 0) topFolders.add(filePath.slice(0, slashIdx));
      }
      setExpandedFolders(topFolders);
      setNewFileOpen(false);
      setNewFilePath("");
      setNewFileError(null);
    } catch (err) {
      setWorkspaceError(extractErrorMessage(err) || String(err));
    } finally {
      setLoadingWorkspace(false);
    }
  }, []);

  useEffect(() => {
    if (!open) {
      setConfirmDiscardOpen(false);
      pendingActionRef.current = null;
      return;
    }
    if (skillId === null) {
      resetForCreate();
    } else {
      setAiOpen(false);
      void loadExistingWorkspace(skillId);
    }
  }, [open, skillId, resetForCreate, loadExistingWorkspace]);

  // All known paths (server + created, including staged-deleted so user can undo)
  const allFilePaths = useMemo(() => {
    const set = new Set<string>();
    if (workspace) {
      for (const f of workspace.files) set.add(f);
    }
    for (const f of createdFiles) set.add(f);
    set.add(SKILL_MD);
    return [...set];
  }, [workspace, createdFiles]);

  const treeNodes = useMemo(() => buildFileTree(allFilePaths), [allFilePaths]);

  const getCurrentContent = useCallback(
    (path: string): string | undefined => {
      if (path in stagedContents) return stagedContents[path];
      if (path in baselineFiles) return baselineFiles[path];
      return undefined;
    },
    [stagedContents, baselineFiles],
  );

  const isFileDirty = useCallback(
    (path: string): boolean => {
      if (createdFiles.has(path)) return true;
      if (!(path in stagedContents)) return false;
      return stagedContents[path] !== baselineFiles[path];
    },
    [createdFiles, stagedContents, baselineFiles],
  );

  const dirtyWrites = useMemo(() => {
    const writes: Array<{ path: string; content: string }> = [];
    for (const [path, content] of Object.entries(stagedContents)) {
      if (stagedDeletes.has(path)) continue;
      if (createdFiles.has(path) || content !== baselineFiles[path]) {
        writes.push({ path, content });
      }
    }
    return writes;
  }, [stagedContents, stagedDeletes, createdFiles, baselineFiles]);

  const isDirty = isCreate
    ? directory.trim().length > 0 ||
      name.trim().length > 0 ||
      description.trim().length > 0 ||
      dirtyWrites.some(
        (w) =>
          w.path !== SKILL_MD ||
          w.content !== buildInitialSkillMarkdown("", ""),
      ) ||
      createdFiles.size > 1
    : dirtyWrites.length > 0 || stagedDeletes.size > 0;

  const activeContent = getCurrentContent(activeFile) ?? "";
  const skillMdContent = getCurrentContent(SKILL_MD) ?? "";
  const frontmatterStatus = useMemo(
    () => parseSkillFrontmatter(skillMdContent),
    [skillMdContent],
  );

  const directoryValidationError = isCreate
    ? validateSkillDirectory(directory)
    : null;

  const isPlugin = Boolean(workspace?.plugin || pluginNames.length > 0);

  const selectFile = useCallback(
    async (path: string) => {
      setActiveFile(path);
      setFileError(null);
      if (path in stagedContents || path in baselineFiles || !skillId) {
        return;
      }
      setLoadingFile(path);
      try {
        const content = await skillEditorApi.readFile(skillId, path);
        setBaselineFiles((prev) => ({ ...prev, [path]: content }));
      } catch (err) {
        setFileError(extractErrorMessage(err) || String(err));
      } finally {
        setLoadingFile(null);
      }
    },
    [baselineFiles, skillId, stagedContents],
  );

  const updateFileContent = (path: string, value: string) => {
    setSaveError(null);
    setStagedContents((prev) => ({ ...prev, [path]: value }));
    if (path === SKILL_MD) {
      const parsed = parseSkillFrontmatter(value);
      if (parsed.valid) {
        if (parsed.name !== undefined) setName(parsed.name);
        if (parsed.description !== undefined)
          setDescription(parsed.description);
      }
    }
  };

  const handleNameChange = (nextName: string) => {
    setSaveError(null);
    setName(nextName);
    if (isCreate && !directoryTouched) {
      setDirectory(slugifySkillDirectory(nextName));
    }
    const currentMd = getCurrentContent(SKILL_MD) ?? "";
    const updatedMd = updateSkillFrontmatter(currentMd, { name: nextName });
    setStagedContents((prev) => ({ ...prev, [SKILL_MD]: updatedMd }));
  };

  const handleDescriptionChange = (nextDescription: string) => {
    setSaveError(null);
    setDescription(nextDescription);
    const currentMd = getCurrentContent(SKILL_MD) ?? "";
    const updatedMd = updateSkillFrontmatter(currentMd, {
      description: nextDescription,
    });
    setStagedContents((prev) => ({ ...prev, [SKILL_MD]: updatedMd }));
  };

  const handleCreateFile = () => {
    const trimmed = newFilePath.trim();
    const validation = validateSkillRelativePath(trimmed);
    if (validation) {
      setNewFileError(
        ct(
          "skills.editor.invalidPath",
          "Enter a safe relative POSIX path (e.g. references/guide.md).",
          "Nhập đường dẫn POSIX tương đối hợp lệ (vd: references/guide.md).",
        ),
      );
      return;
    }
    const lower = trimmed.toLowerCase();
    const existingLive = allFilePaths.some(
      (p) => !stagedDeletes.has(p) && p.toLowerCase() === lower,
    );
    if (existingLive) {
      setNewFileError(
        ct(
          "skills.editor.fileExists",
          "A file with this path already exists.",
          "Tệp có đường dẫn này đã tồn tại.",
        ),
      );
      return;
    }

    setStagedDeletes((prev) => {
      if (!prev.has(trimmed)) return prev;
      const next = new Set(prev);
      next.delete(trimmed);
      return next;
    });
    setCreatedFiles((prev) => new Set(prev).add(trimmed));
    setStagedContents((prev) => ({ ...prev, [trimmed]: "" }));
    setExpandedFolders((prev) => {
      const next = new Set(prev);
      const parts = trimmed.split("/");
      for (let i = 1; i < parts.length; i += 1) {
        next.add(parts.slice(0, i).join("/"));
      }
      return next;
    });
    setActiveFile(trimmed);
    setNewFilePath("");
    setNewFileError(null);
    setNewFileOpen(false);
    setSaveError(null);
  };

  const handleDeleteFile = (path: string) => {
    if (path === SKILL_MD) return;
    setSaveError(null);
    if (createdFiles.has(path) && !workspace?.files.includes(path)) {
      // Unsaved brand-new file: just remove it cleanly from memory.
      setCreatedFiles((prev) => {
        const next = new Set(prev);
        next.delete(path);
        return next;
      });
      setStagedContents((prev) => {
        const next = { ...prev };
        delete next[path];
        return next;
      });
      if (activeFile === path) setActiveFile(SKILL_MD);
      return;
    }
    setStagedDeletes((prev) => new Set(prev).add(path));
    if (activeFile === path) setActiveFile(SKILL_MD);
  };

  const handleUndoDelete = (path: string) => {
    setSaveError(null);
    setStagedDeletes((prev) => {
      const next = new Set(prev);
      next.delete(path);
      return next;
    });
  };

  const handleSave = async () => {
    if (saveMutation.isPending) return;
    setSaveError(null);

    if (isCreate) {
      const dirErr = validateSkillDirectory(directory);
      if (dirErr) {
        setSaveError(
          ct(
            "skills.editor.invalidDirectory",
            "Enter a valid skill directory name before creating.",
            "Nhập tên thư mục skill hợp lệ trước khi tạo.",
          ),
        );
        return;
      }
    }

    const writes = [...dirtyWrites];
    if (isCreate && !writes.some((w) => w.path === SKILL_MD)) {
      writes.push({
        path: SKILL_MD,
        content:
          getCurrentContent(SKILL_MD) ??
          buildInitialSkillMarkdown(name, description),
      });
    }
    const deletes = [...stagedDeletes].filter((p) => p !== SKILL_MD);

    try {
      const saved = await saveMutation.mutateAsync({
        id: isCreate ? null : (workspace?.id ?? skillId),
        directory: isCreate
          ? directory.trim()
          : (workspace?.directory ?? directory),
        revision: isCreate ? null : (workspace?.revision ?? null),
        writes,
        deletes,
      });

      // Commit local baselines to saved values while retaining loaded untouched files
      setBaselineFiles((prev) => {
        const next = { ...prev };
        for (const w of writes) next[w.path] = w.content;
        for (const d of deletes) delete next[d];
        return next;
      });
      setStagedContents({});
      setStagedDeletes(new Set());
      setCreatedFiles(new Set());
      setWorkspace(saved);
      setDirectory(saved.directory);
      setName(saved.name);
      setDescription(saved.description);

      toast.success(
        isCreate
          ? ct(
              "skills.editor.createdToast",
              `Created skill ${saved.name}`,
              `Đã tạo skill ${saved.name}`,
              { name: saved.name },
            )
          : ct(
              "skills.editor.savedToast",
              `Saved ${saved.name}`,
              `Đã lưu ${saved.name}`,
              { name: saved.name },
            ),
        { closeButton: true },
      );
      onSaved?.(saved);
    } catch (err) {
      // Preserve all user edits on error!
      setSaveError(extractErrorMessage(err) || String(err));
    }
  };

  const requestClose = () => {
    if (saveMutation.isPending) return;
    if (isDirty) {
      pendingActionRef.current = "close";
      setConfirmDiscardOpen(true);
      return;
    }
    onClose();
  };

  const requestReload = () => {
    if (!skillId || saveMutation.isPending) return;
    if (isDirty) {
      pendingActionRef.current = "reload";
      setConfirmDiscardOpen(true);
      return;
    }
    void loadExistingWorkspace(skillId);
  };

  const handleConfirmDiscard = () => {
    const action = pendingActionRef.current;
    pendingActionRef.current = null;
    setConfirmDiscardOpen(false);
    if (action === "reload" && skillId) {
      void loadExistingWorkspace(skillId);
      return;
    }
    onClose();
  };

  const toggleFolder = (folderPath: string) => {
    setExpandedFolders((prev) => {
      const next = new Set(prev);
      if (next.has(folderPath)) next.delete(folderPath);
      else next.add(folderPath);
      return next;
    });
  };

  const renderTree = (nodes: FileTreeNode[], depth = 0) =>
    nodes.map((node) => {
      if (node.kind === "folder") {
        const expanded = expandedFolders.has(node.path);
        return (
          <li key={`folder:${node.path}`}>
            <button
              type="button"
              aria-expanded={expanded}
              onClick={() => toggleFolder(node.path)}
              style={{ paddingLeft: 8 + depth * 12 }}
              className="flex h-7 w-full items-center gap-1 rounded-control pe-2 text-left text-caption font-medium text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              {expanded ? (
                <ChevronDown
                  className="h-3.5 w-3.5 shrink-0"
                  strokeWidth={1.75}
                />
              ) : (
                <ChevronRight
                  className="h-3.5 w-3.5 shrink-0"
                  strokeWidth={1.75}
                />
              )}
              {expanded ? (
                <FolderOpen
                  className="h-3.5 w-3.5 shrink-0 text-fg-3"
                  strokeWidth={1.75}
                />
              ) : (
                <Folder
                  className="h-3.5 w-3.5 shrink-0 text-fg-3"
                  strokeWidth={1.75}
                />
              )}
              <span className="truncate">{node.name}</span>
            </button>
            {expanded && (
              <ul className="m-0 list-none p-0">
                {renderTree(node.children, depth + 1)}
              </ul>
            )}
          </li>
        );
      }

      const deleted = stagedDeletes.has(node.path);
      const dirty = !deleted && isFileDirty(node.path);
      const active = activeFile === node.path;
      const isCanonical = node.path === SKILL_MD;

      return (
        <li
          key={`file:${node.path}`}
          className="group/item flex items-center gap-0.5"
        >
          <button
            type="button"
            aria-current={active ? "true" : undefined}
            disabled={deleted}
            onClick={() => void selectFile(node.path)}
            style={{ paddingLeft: 8 + depth * 12 + (isCanonical ? 4 : 18) }}
            className={cn(
              "flex h-7 min-w-0 flex-1 items-center gap-1.5 rounded-control pe-1.5 text-left text-caption transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
              active && !deleted
                ? "bg-subtle font-semibold text-fg-1"
                : "text-fg-2 hover:bg-subtle hover:text-fg-1",
              deleted && "cursor-not-allowed line-through opacity-55",
            )}
          >
            <FileText
              className="h-3.5 w-3.5 shrink-0 text-fg-3"
              strokeWidth={1.75}
            />
            <span className="min-w-0 flex-1 truncate">{node.name}</span>
            {dirty && (
              <span
                aria-label={ct(
                  "skills.editor.unsavedFile",
                  "Modified",
                  "Đã sửa",
                )}
                className="h-1.5 w-1.5 shrink-0 rounded-full bg-warning"
              />
            )}
          </button>
          {!isCanonical &&
            (deleted ? (
              <Button
                type="button"
                variant="quiet"
                size="icon-compact"
                aria-label={ct(
                  "skills.editor.undoDeleteAria",
                  `Restore ${node.path}`,
                  `Khôi phục ${node.path}`,
                  { path: node.path },
                )}
                onClick={() => handleUndoDelete(node.path)}
                className="h-6 w-6 shrink-0 text-fg-2"
              >
                <Undo2 className="h-3 w-3" strokeWidth={1.75} />
              </Button>
            ) : (
              <Button
                type="button"
                variant="quiet"
                size="icon-compact"
                aria-label={ct(
                  "skills.editor.deleteFileAria",
                  `Delete ${node.path}`,
                  `Xóa ${node.path}`,
                  { path: node.path },
                )}
                onClick={() => handleDeleteFile(node.path)}
                className="h-6 w-6 shrink-0 text-fg-3 opacity-60 hover:text-danger-text group-hover/item:opacity-100 focus-visible:opacity-100"
              >
                <Trash2 className="h-3 w-3" strokeWidth={1.75} />
              </Button>
            ))}
        </li>
      );
    });

  const dialogTitle = isCreate
    ? ct("skills.editor.newTitle", "New Skill", "Skill mới")
    : ct(
        "skills.editor.editTitle",
        `Edit Skill: ${workspace?.name || initialName || directory || ""}`,
        `Chỉnh sửa Skill: ${workspace?.name || initialName || directory || ""}`,
        { name: workspace?.name || initialName || directory || "" },
      );

  const loadSkillMdForAi = useCallback(async (): Promise<string> => {
    const existing = getCurrentContent(SKILL_MD);
    if (existing !== undefined && existing.trim().length > 0) {
      return existing;
    }
    if (!skillId) return existing ?? "";
    const loaded = await skillEditorApi.readFile(skillId, SKILL_MD);
    setBaselineFiles((prev) => ({ ...prev, [SKILL_MD]: loaded }));
    return loaded;
  }, [getCurrentContent, skillId]);

  const activeFileMissingContent =
    !isCreate &&
    !(activeFile in stagedContents) &&
    !(activeFile in baselineFiles) &&
    loadingFile === activeFile;

  return (
    <>
      <V7Dialog
        open={open}
        width={aiOpen ? 1240 : 980}
        className="flex h-[calc(100vh-48px)] max-h-[820px] flex-col gap-3 overflow-hidden p-5"
        onOpenChange={(next) => {
          if (!next) requestClose();
        }}
      >
        {/* Header */}
        <div className="flex shrink-0 flex-wrap items-center gap-2 pe-8">
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <DialogTitle className="min-w-0 truncate text-section">
                {dialogTitle}
              </DialogTitle>
              {isDirty && (
                <span className="shrink-0 rounded-full bg-warning-soft px-2 py-0.5 text-badge font-medium text-warning-text">
                  {ct("skills.editor.unsavedBadge", "Unsaved", "Chưa lưu")}
                </span>
              )}
              {workspace?.revision && (
                <span
                  title={workspace.revision}
                  className="hidden shrink-0 rounded-control bg-subtle px-1.5 py-0.5 font-mono text-badge text-fg-3 sm:inline"
                >
                  rev {workspace.revision.slice(0, 8)}
                </span>
              )}
            </div>
            <DialogDescription className="mt-0.5 truncate text-caption text-fg-2">
              {ct(
                "skills.editor.subtitle",
                "SKILL.md is the canonical manifest. Changes to name or description preserve all other frontmatter fields.",
                "SKILL.md là tệp khai báo chính. Thay đổi tên hoặc mô tả giữ nguyên các trường frontmatter khác.",
              )}
            </DialogDescription>
          </div>

          {!isCreate && catalogKey && onSaveNote && (
            <CatalogNoteEditor
              catalogKey={catalogKey}
              itemLabel={workspace?.name || initialName || directory}
              entry={catalogEntry}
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
            {ct(
              "skills.editor.aiPaneToggle",
              "AI Translate / Explain",
              "AI dịch / giải thích",
            )}
          </Button>

          {!isCreate && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              disabled={loadingWorkspace || saveMutation.isPending}
              onClick={requestReload}
            >
              <RotateCcw className="h-3.5 w-3.5" strokeWidth={1.75} />
              {ct("skills.editor.reload", "Reload", "Tải lại")}
            </Button>
          )}
        </div>

        {/* Provenance / Local Override warnings */}
        {!loadingWorkspace && (workspace?.localOverride || isPlugin) && (
          <div className="flex shrink-0 flex-wrap items-center gap-2">
            {workspace?.localOverride && (
              <div
                role="note"
                className="flex flex-1 min-w-[240px] items-center gap-2 rounded-control border border-warning/40 bg-warning-soft px-3 py-1.5 text-caption text-warning-text"
              >
                <AlertTriangle
                  className="h-3.5 w-3.5 shrink-0"
                  strokeWidth={2}
                />
                <span>
                  {ct(
                    "skills.editor.localOverrideWarning",
                    "Local Override active: upstream updates will require diff confirmation before overwriting your edits.",
                    "Đang có Ghi đè cục bộ: cập nhật từ nguồn gốc sẽ yêu cầu xem diff và xác nhận trước khi ghi đè.",
                  )}
                </span>
              </div>
            )}
            {isPlugin && (
              <div
                role="note"
                className="flex items-center gap-2 rounded-control border border-border bg-subtle px-3 py-1.5 text-caption text-fg-2"
              >
                <Puzzle
                  className="h-3.5 w-3.5 shrink-0 text-fg-1"
                  strokeWidth={1.75}
                />
                <span>
                  {pluginNames.length > 0
                    ? ct(
                        "skills.editor.pluginBannerNamed",
                        `Provided by plugin: ${pluginNames.join(", ")}`,
                        `Được cung cấp bởi plugin: ${pluginNames.join(", ")}`,
                        { plugins: pluginNames.join(", ") },
                      )
                    : ct(
                        "skills.editor.pluginBanner",
                        "Provided by an enabled plugin.",
                        "Được cung cấp bởi một plugin đang bật.",
                      )}
                </span>
                {onOpenPlugins && (
                  <button
                    type="button"
                    onClick={() => {
                      onOpenPlugins();
                      requestClose();
                    }}
                    className="shrink-0 font-medium text-fg-1 underline decoration-border-strong underline-offset-[3px] hover:decoration-fg-1"
                  >
                    {ct(
                      "skills.editor.openPlugins",
                      "Open Plugins",
                      "Mở Plugins",
                    )}
                  </button>
                )}
              </div>
            )}
          </div>
        )}

        {/* Save error alert (preserves all edits!) */}
        {saveError && (
          <div
            role="alert"
            className="flex shrink-0 items-start gap-2 rounded-control border border-danger/30 bg-danger-soft px-3 py-2 text-caption text-danger-text"
          >
            <AlertTriangle
              className="mt-0.5 h-3.5 w-3.5 shrink-0"
              strokeWidth={2}
            />
            <div className="min-w-0 flex-1">
              <div className="font-medium">
                {ct(
                  "skills.editor.saveFailedPreserved",
                  "Save failed. Your local edits are preserved.",
                  "Lưu thất bại. Các chỉnh sửa của bạn vẫn được giữ nguyên.",
                )}
              </div>
              <div className="break-words">{saveError}</div>
            </div>
          </div>
        )}

        {/* Workspace body */}
        {loadingWorkspace ? (
          <div
            role="status"
            className="flex flex-1 items-center justify-center gap-2 text-body text-fg-2"
          >
            <Loader2 className="h-4 w-4 animate-spin" />
            {ct(
              "skills.editor.loading",
              "Loading workspace…",
              "Đang tải workspace…",
            )}
          </div>
        ) : workspaceError ? (
          <div
            role="alert"
            className="flex flex-1 flex-col items-center justify-center gap-3 rounded-panel border border-danger/30 bg-danger-soft p-6 text-center text-danger-text"
          >
            <p className="m-0 text-body">{workspaceError}</p>
            {skillId && (
              <Button
                type="button"
                variant="neutral"
                size="regular"
                onClick={() => void loadExistingWorkspace(skillId)}
              >
                <RotateCw className="h-4 w-4" strokeWidth={1.75} />
                {ct("common.retry", "Retry", "Thử lại")}
              </Button>
            )}
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 gap-3 overflow-hidden">
            {/* Left sidebar: Nested file tree */}
            <aside
              aria-label={ct(
                "skills.editor.filesAria",
                "Skill files",
                "Tệp skill",
              )}
              className="flex w-[220px] shrink-0 flex-col overflow-hidden rounded-panel border border-border bg-subtle/30"
            >
              <div className="flex h-9 shrink-0 items-center justify-between border-b border-border px-2.5">
                <span className="text-caption font-semibold text-fg-2">
                  {ct("skills.editor.filesHeading", "Files", "Tệp")}
                </span>
                <Button
                  type="button"
                  variant="quiet"
                  size="icon-compact"
                  aria-label={ct(
                    "skills.editor.newFileAria",
                    "Add file",
                    "Thêm tệp",
                  )}
                  onClick={() => {
                    setNewFileOpen((prev) => !prev);
                    setNewFileError(null);
                  }}
                  className="h-6 w-6"
                >
                  <FilePlus className="h-3.5 w-3.5" strokeWidth={1.75} />
                </Button>
              </div>

              {newFileOpen && (
                <div className="flex shrink-0 flex-col gap-1.5 border-b border-border bg-surface p-2">
                  <Input
                    value={newFilePath}
                    autoFocus
                    onChange={(event) => {
                      setNewFilePath(event.target.value);
                      setNewFileError(null);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        handleCreateFile();
                      } else if (event.key === "Escape") {
                        event.stopPropagation();
                        setNewFileOpen(false);
                        setNewFileError(null);
                      }
                    }}
                    placeholder="references/guide.md"
                    aria-label={ct(
                      "skills.editor.newFilePathAria",
                      "New relative file path",
                      "Đường dẫn tệp tương đối mới",
                    )}
                    className="h-7 font-mono text-caption"
                  />
                  {newFileError && (
                    <span className="text-[11px] text-danger-text">
                      {newFileError}
                    </span>
                  )}
                  <div className="flex justify-end gap-1">
                    <Button
                      type="button"
                      variant="quiet"
                      size="compact"
                      onClick={() => {
                        setNewFileOpen(false);
                        setNewFileError(null);
                      }}
                      className="h-6 px-2 text-caption"
                    >
                      {ct("common.cancel", "Cancel", "Hủy")}
                    </Button>
                    <Button
                      type="button"
                      variant="solid"
                      size="compact"
                      onClick={handleCreateFile}
                      className="h-6 px-2 text-caption"
                    >
                      {ct("skills.editor.createFile", "Add", "Thêm")}
                    </Button>
                  </div>
                </div>
              )}

              <ul className="m-0 min-h-0 flex-1 list-none overflow-y-auto p-1.5">
                {renderTree(treeNodes)}
              </ul>
            </aside>

            {/* Center: metadata form + MarkdownEditor */}
            <div className="flex min-w-0 flex-1 flex-col gap-2.5 overflow-hidden">
              <div className="grid shrink-0 grid-cols-1 gap-2 rounded-panel border border-border bg-subtle/20 p-3 sm:grid-cols-3">
                <label className="flex flex-col gap-1">
                  <span className="text-caption font-medium text-fg-2">
                    {ct("skills.editor.nameLabel", "Name", "Tên")}
                  </span>
                  <Input
                    value={name}
                    onChange={(event) => handleNameChange(event.target.value)}
                    placeholder={ct(
                      "skills.editor.namePlaceholder",
                      "My Custom Skill",
                      "Skill tùy chỉnh",
                    )}
                    className="h-8 text-body"
                  />
                </label>

                <label className="flex flex-col gap-1">
                  <span className="text-caption font-medium text-fg-2">
                    {ct("skills.editor.directoryLabel", "Directory", "Thư mục")}
                  </span>
                  <Input
                    value={directory}
                    readOnly={!isCreate}
                    onChange={(event) => {
                      setDirectoryTouched(true);
                      setDirectory(event.target.value);
                      setSaveError(null);
                    }}
                    placeholder="my-custom-skill"
                    className={cn(
                      "h-8 font-mono text-caption",
                      !isCreate && "bg-subtle text-fg-2",
                      directoryValidationError &&
                        directory.length > 0 &&
                        "border-danger",
                    )}
                  />
                </label>

                <label className="flex flex-col gap-1">
                  <span className="text-caption font-medium text-fg-2">
                    {ct(
                      "skills.editor.descriptionLabel",
                      "Description",
                      "Mô tả",
                    )}
                  </span>
                  <Input
                    value={description}
                    onChange={(event) =>
                      handleDescriptionChange(event.target.value)
                    }
                    placeholder={ct(
                      "skills.editor.descriptionPlaceholder",
                      "Short summary of when to use this skill",
                      "Mô tả ngắn gọn khi nào dùng skill này",
                    )}
                    className="h-8 text-body"
                  />
                </label>
              </div>

              {activeFile === SKILL_MD && !frontmatterStatus.valid && (
                <p className="m-0 shrink-0 rounded-control bg-warning-soft px-3 py-1.5 text-caption text-warning-text">
                  {ct(
                    "skills.editor.invalidFrontmatter",
                    "Frontmatter YAML is currently invalid. Your raw content is preserved and form fields will not overwrite it until fixed.",
                    "Frontmatter YAML hiện chưa hợp lệ. Nội dung gốc được giữ nguyên và các ô nhập sẽ không ghi đè cho tới khi bạn sửa xong.",
                  )}
                </p>
              )}

              <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-panel border border-border bg-surface">
                <div className="flex h-8 shrink-0 items-center justify-between border-b border-border bg-subtle/40 px-3">
                  <span className="min-w-0 truncate font-mono text-caption font-medium text-fg-1">
                    {activeFile}
                  </span>
                  {isFileDirty(activeFile) && (
                    <span className="text-[11px] font-medium text-warning-text">
                      {ct("skills.editor.modified", "Modified", "Đã sửa")}
                    </span>
                  )}
                </div>

                {fileError ? (
                  <div
                    role="alert"
                    className="flex flex-1 flex-col items-center justify-center gap-2 p-4 text-center text-body text-danger-text"
                  >
                    <span>{fileError}</span>
                    <Button
                      type="button"
                      variant="neutral"
                      size="compact"
                      onClick={() => void selectFile(activeFile)}
                    >
                      {ct("common.retry", "Retry", "Thử lại")}
                    </Button>
                  </div>
                ) : activeFileMissingContent ? (
                  <div
                    role="status"
                    className="flex flex-1 items-center justify-center gap-2 text-body text-fg-2"
                  >
                    <Loader2 className="h-4 w-4 animate-spin" />
                    {ct(
                      "skills.editor.loadingFile",
                      "Loading file…",
                      "Đang tải tệp…",
                    )}
                  </div>
                ) : (
                  <div className="min-h-0 flex-1 overflow-hidden">
                    <MarkdownEditor
                      key={activeFile}
                      value={activeContent}
                      onChange={(next) => updateFileContent(activeFile, next)}
                      darkMode={darkMode}
                      minHeight="100%"
                      maxHeight="100%"
                      className="h-full rounded-none border-0"
                    />
                  </div>
                )}
              </div>
            </div>

            {/* Right inline side-by-side AI pane */}
            {aiOpen && (
              <CatalogAiPane
                variant="panel"
                open={aiOpen}
                onOpenChange={setAiOpen}
                title={name || workspace?.name || initialName || SKILL_MD}
                markdown={skillMdContent}
                app={app}
                onLoadMarkdown={loadSkillMdForAi}
                catalogKey={catalogKey}
                entry={catalogEntry}
                onSaveNote={onSaveNote}
                className="w-[340px] shrink-0"
              />
            )}
          </div>
        )}

        {/* Footer */}
        <div className="flex shrink-0 items-center justify-between gap-2 border-t border-border pt-2.5">
          <span className="min-w-0 truncate text-caption text-fg-3">
            {dirtyWrites.length > 0 || stagedDeletes.size > 0
              ? ct(
                  "skills.editor.stagedSummary",
                  `${dirtyWrites.length} modified · ${stagedDeletes.size} deleted`,
                  `${dirtyWrites.length} đã sửa · ${stagedDeletes.size} đã xóa`,
                  {
                    modified: dirtyWrites.length,
                    deleted: stagedDeletes.size,
                  },
                )
              : ""}
          </span>
          <div className="flex shrink-0 items-center gap-2">
            <Button
              type="button"
              variant="neutral"
              size="regular"
              disabled={saveMutation.isPending}
              onClick={requestClose}
            >
              {ct("common.cancel", "Cancel", "Hủy")}
            </Button>
            <Button
              type="button"
              variant="solid"
              size="regular"
              disabled={
                loadingWorkspace ||
                Boolean(workspaceError) ||
                saveMutation.isPending ||
                (!isCreate && !isDirty)
              }
              onClick={() => void handleSave()}
            >
              {saveMutation.isPending ? (
                <Loader2 className="h-4 w-4 animate-spin" />
              ) : (
                <Save className="h-4 w-4" strokeWidth={1.75} />
              )}
              {isCreate
                ? ct("skills.editor.createButton", "Create Skill", "Tạo Skill")
                : ct(
                    "skills.editor.saveButton",
                    "Save changes",
                    "Lưu thay đổi",
                  )}
            </Button>
          </div>
        </div>
      </V7Dialog>

      <V7ConfirmDialog
        open={confirmDiscardOpen}
        danger
        title={ct(
          "skills.editor.discardTitle",
          "Discard unsaved changes?",
          "Hủy các thay đổi chưa lưu?",
        )}
        body={ct(
          "skills.editor.discardBody",
          "Your staged edits and file changes will be lost if you continue.",
          "Các chỉnh sửa và thay đổi tệp đang chờ sẽ bị mất nếu bạn tiếp tục.",
        )}
        confirmLabel={ct(
          "skills.editor.discardConfirm",
          "Discard",
          "Hủy thay đổi",
        )}
        onConfirm={handleConfirmDiscard}
        onCancel={() => {
          pendingActionRef.current = null;
          setConfirmDiscardOpen(false);
        }}
      />
    </>
  );
}
