import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { SKILL_SYNC_QUERY_KEY } from "@/hooks/useSkillSync";
import {
  subagentsApi,
  type SubagentListResponse,
  type SubagentSaveRequest,
  type SubagentSyncRequest,
} from "@/lib/api/subagents";

export const SUBAGENTS_QUERY_KEY = ["subagents", "list"] as const;
const SKILLS_INSTALLED_QUERY_KEY = ["skills", "installed"] as const;

export function useSubagents(enabled = true) {
  return useQuery<SubagentListResponse>({
    queryKey: SUBAGENTS_QUERY_KEY,
    queryFn: () => subagentsApi.list(false),
    enabled,
  });
}

export function useRefreshSubagents() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => subagentsApi.list(true),
    onSuccess: (data) => {
      queryClient.setQueryData(SUBAGENTS_QUERY_KEY, data);
    },
  });
}

export function useSaveSubagent() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: SubagentSaveRequest) => subagentsApi.save(request),
    onSuccess: (saved) => {
      const { syncWarnings: _syncWarnings, ...row } = saved;
      queryClient.setQueryData<SubagentListResponse>(
        SUBAGENTS_QUERY_KEY,
        (prev) => {
          if (!prev) return prev;
          const idx = prev.agents.findIndex((item) => item.id === row.id);
          if (idx === -1) {
            return { ...prev, agents: [...prev.agents, row] };
          }
          const next = [...prev.agents];
          next[idx] = row;
          return { ...prev, agents: next };
        },
      );
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: SUBAGENTS_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: SKILLS_INSTALLED_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
      ]),
  });
}

export function useDeleteSubagent() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, revision }: { id: string; revision: string }) =>
      subagentsApi.delete(id, revision),
    onSuccess: (_void, { id }) => {
      queryClient.setQueryData<SubagentListResponse>(
        SUBAGENTS_QUERY_KEY,
        (prev) =>
          prev
            ? {
                ...prev,
                agents: prev.agents.filter((item) => item.id !== id),
              }
            : prev,
      );
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: SUBAGENTS_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: SKILLS_INSTALLED_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
      ]),
  });
}

export function useSyncSubagent() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: SubagentSyncRequest) => subagentsApi.sync(request),
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: SUBAGENTS_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: SKILLS_INSTALLED_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
      ]),
  });
}
