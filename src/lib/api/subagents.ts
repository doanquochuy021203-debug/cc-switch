import { invoke } from "@tauri-apps/api/core";

export interface AgentDeployment {
  app: string;
  asSkill: boolean;
}

export interface AgentRow {
  id: string;
  name: string;
  description: string;
  revision: string;
  pluginNames: string[];
  pluginApps: string[];
  localOverride: boolean;
  deployments: AgentDeployment[];
}

export interface AgentTarget {
  app: string;
  label: string;
  native: boolean;
  installed: boolean;
}

export interface SubagentListResponse {
  agents: AgentRow[];
  targets: AgentTarget[];
  warnings: string[];
}

export interface SubagentSaveRequest {
  id: string | null;
  revision: string | null;
  markdown: string;
}

export interface SubagentSaveResponse extends AgentRow {
  syncWarnings?: string[];
}

export interface SubagentSyncRequest {
  id: string;
  app: string;
  enabled: boolean;
  asSkill: boolean;
}

export const subagentsApi = {
  /** List discovered standalone and plugin sub-agents along with target metadata. */
  async list(refresh = false): Promise<SubagentListResponse> {
    return await invoke<SubagentListResponse>("subagent_list", { refresh });
  },

  /** Read the full original Markdown source for a sub-agent. */
  async read(id: string): Promise<string> {
    return await invoke<string>("subagent_read", { id });
  },

  /** Create (`id: null`) or update a sub-agent from raw Markdown with YAML frontmatter. */
  async save(request: SubagentSaveRequest): Promise<SubagentSaveResponse> {
    return await invoke<SubagentSaveResponse>("subagent_save", { request });
  },

  /** Delete a sub-agent at the expected revision. */
  async delete(id: string, revision: string): Promise<void> {
    await invoke<void>("subagent_delete", { id, revision });
  },

  /** Toggle deployment of a sub-agent for a target app (optionally exported as a skill). */
  async sync(request: SubagentSyncRequest): Promise<void> {
    await invoke<void>("subagent_sync", {
      id: request.id,
      app: request.app,
      enabled: request.enabled,
      asSkill: request.asSkill,
    });
  },
};
