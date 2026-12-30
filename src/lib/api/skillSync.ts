import { invoke, isTauri } from "@tauri-apps/api/core";

export interface SkillSyncEntry {
  id: string;
  pluginApps: string[];
  pluginNames: string[];
  hidden: boolean;
  modified?: boolean;
  localOverride: boolean;
  updateAvailable: boolean;
  excludedApps: string[];
}

export interface SkillSyncStatus {
  autoSync: boolean;
  installedApps: string[];
  entries: SkillSyncEntry[];
}

export interface SkillSyncNowResult extends SkillSyncStatus {
  warnings?: string[];
}

export const EMPTY_SKILL_SYNC_STATUS: SkillSyncStatus = {
  autoSync: false,
  installedApps: [],
  entries: [],
};

export function isSkillSyncTauriRuntime(): boolean {
  return typeof isTauri === "function" && isTauri();
}

export const skillSyncApi = {
  /** Query current automatic sync configuration, installed targets, and per-skill sync metadata. */
  async getStatus(): Promise<SkillSyncStatus> {
    return await invoke<SkillSyncStatus>("skill_sync_status");
  },

  /** Trigger an immediate synchronization pass across installed targets. */
  async syncNow(): Promise<SkillSyncNowResult> {
    return await invoke<SkillSyncNowResult>("skill_sync_now");
  },

  /** Enable or disable automatic synchronization across installed apps. */
  async setAutoSync(enabled: boolean): Promise<SkillSyncStatus> {
    return await invoke<SkillSyncStatus>("skill_set_auto_sync", { enabled });
  },

  /** Hide or unhide a plugin-provided Skill in the matrix UI. */
  async setHidden(id: string, hidden: boolean): Promise<void> {
    await invoke<void>("skill_set_hidden", { id, hidden });
  },
};
