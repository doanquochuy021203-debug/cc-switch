import { invoke, isTauri } from "@tauri-apps/api/core";

export interface CatalogGithubRef {
  owner: string;
  repo: string;
  /** Omit to let the backend resolve the repository default branch. */
  branch?: string;
  /** Skill folder path inside the repository. */
  path: string;
}

export interface CatalogItem {
  key: string;
  description: string;
  github?: CatalogGithubRef;
}

export interface CatalogEntry {
  key: string;
  original: string;
  translated: string | null;
  customViNote: string | null;
}

export type CatalogAiMode = "cli" | "api";

export interface CatalogAiSettings {
  app: string | null;
  providerId: string | null;
  model: string | null;
  mode?: CatalogAiMode | null;
}

export type CatalogAiAction = "translate" | "explain";

export interface CatalogAiRequest {
  markdown: string;
  action: CatalogAiAction;
  app: string;
}

function normalizePathSegment(value: string): string {
  return value
    .trim()
    .replace(/\\/g, "/")
    .replace(/^\/+|\/+$/g, "");
}

/**
 * Canonical catalog key builders shared across skills, repos, skills.sh,
 * plugins, and sub-agents.
 */
export const catalogKey = {
  skill(id: string): string {
    return `skill:${id}`;
  },
  repo(owner: string, repo: string, directory: string): string {
    const dir = normalizePathSegment(directory);
    return `repo:${owner.trim()}/${repo.trim()}/${dir}`;
  },
  skillssh(source: string, skillId: string): string {
    const cleanSource = normalizePathSegment(source);
    const cleanSkillId = normalizePathSegment(skillId);
    return `skillssh:${cleanSource}/${cleanSkillId}`;
  },
  plugin(app: string, id: string): string {
    return `plugin:${app}:${id}`;
  },
  agent(id: string): string {
    return `agent:${id}`;
  },
} as const;

export function isCatalogTauriRuntime(): boolean {
  return typeof isTauri === "function" && isTauri();
}

export function normalizeCatalogNote(
  note: string | null | undefined,
): string | null {
  if (typeof note !== "string") return null;
  const trimmed = note.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export function buildCatalogGithubRef(
  owner: string | undefined,
  repo: string | undefined,
  path: string | undefined,
  branch?: string | null,
): CatalogGithubRef | undefined {
  const cleanOwner = owner?.trim();
  const cleanRepo = repo?.trim();
  const cleanPath = path ? normalizePathSegment(path) : "";
  if (!cleanOwner || !cleanRepo) return undefined;
  const cleanBranch = branch?.trim();
  return {
    owner: cleanOwner,
    repo: cleanRepo,
    ...(cleanBranch && cleanBranch.toUpperCase() !== "HEAD"
      ? { branch: cleanBranch }
      : {}),
    path: cleanPath,
  };
}

export const catalogApi = {
  /** Cache-only batched lookup for bilingual search including offscreen rows. */
  async lookup(keys: string[]): Promise<CatalogEntry[]> {
    if (keys.length === 0) return [];
    return await invoke<CatalogEntry[]>("catalog_lookup", { keys });
  },

  /** Translate (and optionally fetch GitHub SKILL.md headers for) visible items only. */
  async translate(
    items: CatalogItem[],
    translateToVi = true,
  ): Promise<CatalogEntry[]> {
    if (items.length === 0) return [];
    return await invoke<CatalogEntry[]>("catalog_translate", {
      items,
      translateToVi,
    });
  },

  /** Save or clear (null/empty removes lock) a custom Vietnamese note for a catalog key. */
  async setNote(key: string, note: string | null): Promise<CatalogEntry> {
    return await invoke<CatalogEntry>("catalog_note", {
      key,
      note: normalizeCatalogNote(note),
    });
  },

  /** Read the provider/model pin used for explicit AI document translation/explanation. */
  async getAiSettings(): Promise<CatalogAiSettings> {
    return await invoke<CatalogAiSettings>("catalog_ai_settings");
  },

  /** Persist the provider/model pin used for explicit AI document translation/explanation. */
  async setAiSettings(settings: CatalogAiSettings): Promise<void> {
    await invoke<void>("catalog_set_ai_settings", {
      settings: {
        app: settings.app?.trim() || null,
        providerId: settings.providerId?.trim() || null,
        model: settings.model?.trim() || null,
        mode: settings.mode?.trim() || null,
      },
    });
  },

  /** Explicitly run full-Markdown translation or explanation. Never call automatically. */
  async runAi(request: CatalogAiRequest): Promise<string> {
    return await invoke<string>("catalog_ai", {
      markdown: request.markdown,
      action: request.action,
      app: request.app,
    });
  },
};
