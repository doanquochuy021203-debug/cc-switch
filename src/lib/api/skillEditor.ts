import { invoke } from "@tauri-apps/api/core";

export interface SkillWorkspace {
  id: string;
  directory: string;
  name: string;
  description: string;
  files: string[];
  modified: boolean;
  plugin: boolean;
  localOverride: boolean;
  revision: string;
}

export interface SkillWorkspaceFileWrite {
  path: string;
  content: string;
}

export interface SkillWorkspaceSaveRequest {
  id: string | null;
  directory: string;
  revision: string | null;
  writes: SkillWorkspaceFileWrite[];
  deletes: string[];
}

export interface SkillUpdatePreview {
  before: string;
  after: string;
  files: string[];
  revision: string;
  sourceRevision: string;
}

export interface SkillConfirmUpdateRequest {
  id: string;
  revision: string;
  sourceRevision: string;
}

export const skillEditorApi = {
  /** Load metadata, file listing, modification flags, and revision for a Skill workspace. */
  async getWorkspace(id: string): Promise<SkillWorkspace> {
    return await invoke<SkillWorkspace>("skill_workspace", { id });
  },

  /** Read a UTF-8 text file scoped inside the managed SSOT directory for `id`. */
  async readFile(id: string, path: string): Promise<string> {
    return await invoke<string>("skill_read_file", { id, path });
  },

  /** Create (`id: null`) or atomically save (`id: string`) a Skill workspace. */
  async saveWorkspace(
    request: SkillWorkspaceSaveRequest,
  ): Promise<SkillWorkspace> {
    return await invoke<SkillWorkspace>("skill_save_workspace", { request });
  },

  /** Fetch upstream changes and return a diff preview before updating a protected Skill. */
  async previewUpdate(id: string): Promise<SkillUpdatePreview> {
    return await invoke<SkillUpdatePreview>("skill_update_preview", { id });
  },

  /** Confirm and apply a previously previewed upstream update if revisions still match. */
  async confirmUpdate(request: SkillConfirmUpdateRequest): Promise<void> {
    await invoke<void>("skill_confirm_update", {
      id: request.id,
      revision: request.revision,
      sourceRevision: request.sourceRevision,
    });
  },

  /** Permanently delete a non-plugin Skill without creating a backup. */
  async deletePermanently(id: string): Promise<void> {
    await invoke<void>("skill_delete_permanently", { id });
  },
};

const WINDOWS_RESERVED_NAMES = new Set([
  "CON",
  "PRN",
  "AUX",
  "NUL",
  "COM1",
  "COM2",
  "COM3",
  "COM4",
  "COM5",
  "COM6",
  "COM7",
  "COM8",
  "COM9",
  "LPT1",
  "LPT2",
  "LPT3",
  "LPT4",
  "LPT5",
  "LPT6",
  "LPT7",
  "LPT8",
  "LPT9",
]);

const MAX_PATH_LEN = 240;
const MAX_SEGMENT_LEN = 128;
const MAX_PATH_DEPTH = 16;

function validateSafeSegment(segment: string): string | null {
  if (!segment || segment === "." || segment === "..") {
    return "empty_or_relative";
  }
  if (segment.length > MAX_SEGMENT_LEN) {
    return "segment_too_long";
  }
  if (segment.toLowerCase() === ".git") {
    return "git_forbidden";
  }
  if (
    segment.startsWith(" ") ||
    segment.endsWith(" ") ||
    segment.endsWith(".")
  ) {
    return "unsafe_edge";
  }
  for (let i = 0; i < segment.length; i += 1) {
    const code = segment.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return "invalid_char";
    const ch = segment[i];
    if ('<>:"/\\|?*'.includes(ch)) return "invalid_char";
  }
  const stem = segment.split(".")[0]?.toUpperCase() ?? "";
  if (WINDOWS_RESERVED_NAMES.has(stem)) {
    return "reserved_name";
  }
  return null;
}

/** Validate a skill directory name against backend safety constraints. */
export function validateSkillDirectory(directory: string): string | null {
  const trimmed = directory.trim();
  if (!trimmed) return "empty";
  if (trimmed !== directory) return "unsafe_edge";
  return validateSafeSegment(trimmed);
}

/** Validate a workspace-relative POSIX file path against backend safety constraints. */
export function validateSkillRelativePath(raw: string): string | null {
  if (!raw || raw.length > MAX_PATH_LEN) return "invalid_path";
  if (raw.includes("\\") || raw.startsWith("/") || raw.endsWith("/")) {
    return "invalid_path";
  }
  const segments = raw.split("/");
  if (segments.length > MAX_PATH_DEPTH) return "too_deep";
  for (const segment of segments) {
    const error = validateSafeSegment(segment);
    if (error) return error;
  }
  return null;
}

/** Convert a display skill name into a safe POSIX directory slug. */
export function slugifySkillDirectory(name: string): string {
  return name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .replace(/\.+$/g, "");
}
