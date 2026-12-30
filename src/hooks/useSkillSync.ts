import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  EMPTY_SKILL_SYNC_STATUS,
  isSkillSyncTauriRuntime,
  skillSyncApi,
  type SkillSyncEntry,
  type SkillSyncStatus,
} from "@/lib/api/skillSync";

export const SKILL_SYNC_QUERY_KEY = ["skills", "syncStatus"] as const;

export function useSkillSyncStatus(options?: { enabled?: boolean }) {
  const runtimeEnabled = options?.enabled ?? isSkillSyncTauriRuntime();
  return useQuery({
    queryKey: SKILL_SYNC_QUERY_KEY,
    queryFn: async (): Promise<SkillSyncStatus> => {
      if (!isSkillSyncTauriRuntime()) return EMPTY_SKILL_SYNC_STATUS;
      return await skillSyncApi.getStatus();
    },
    enabled: runtimeEnabled,
    staleTime: 30 * 1000,
    retry: false,
  });
}

export function useSkillSyncNow() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => skillSyncApi.syncNow(),
    onSuccess: (result) => {
      const { warnings: _warnings, ...status } = result;
      queryClient.setQueryData<SkillSyncStatus>(SKILL_SYNC_QUERY_KEY, status);
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
      ]),
  });
}

export function useSetSkillAutoSync() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (enabled: boolean) => skillSyncApi.setAutoSync(enabled),
    onSuccess: (result) => {
      const { warnings: _warnings, ...status } = result as SkillSyncStatus & {
        warnings?: string[];
      };
      queryClient.setQueryData<SkillSyncStatus>(SKILL_SYNC_QUERY_KEY, status);
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
      ]),
  });
}

export function useSetSkillHidden() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, hidden }: { id: string; hidden: boolean }) =>
      skillSyncApi.setHidden(id, hidden),
    onMutate: async ({ id, hidden }) => {
      await queryClient.cancelQueries({ queryKey: SKILL_SYNC_QUERY_KEY });
      const previous =
        queryClient.getQueryData<SkillSyncStatus>(SKILL_SYNC_QUERY_KEY);
      queryClient.setQueryData<SkillSyncStatus>(
        SKILL_SYNC_QUERY_KEY,
        (current) => {
          if (!current) return current;
          const exists = current.entries.some((entry) => entry.id === id);
          const entries: SkillSyncEntry[] = exists
            ? current.entries.map((entry) =>
                entry.id === id ? { ...entry, hidden } : entry,
              )
            : [
                ...current.entries,
                {
                  id,
                  pluginApps: [],
                  pluginNames: [],
                  hidden,
                  modified: false,
                  localOverride: false,
                  updateAvailable: false,
                  excludedApps: [],
                },
              ];
          return { ...current, entries };
        },
      );
      return { previous };
    },
    onError: (_error, _vars, context) => {
      if (context?.previous) {
        queryClient.setQueryData<SkillSyncStatus>(
          SKILL_SYNC_QUERY_KEY,
          context.previous,
        );
      }
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
      ]),
  });
}

export function useInvalidateSkillSyncStatus() {
  const queryClient = useQueryClient();
  return () =>
    queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY });
}

export type { SkillSyncEntry, SkillSyncStatus };
