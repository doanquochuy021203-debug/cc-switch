import { useMutation, useQueryClient } from "@tanstack/react-query";
import {
  skillEditorApi,
  type SkillConfirmUpdateRequest,
  type SkillWorkspaceSaveRequest,
} from "@/lib/api/skillEditor";
import type { InstalledSkill, SkillUpdateCheckResult } from "@/lib/api/skills";
import { SKILL_SYNC_QUERY_KEY } from "./useSkillSync";

export function useSaveSkillWorkspace() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: SkillWorkspaceSaveRequest) =>
      skillEditorApi.saveWorkspace(request),
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", "missing"],
        }),
        queryClient.invalidateQueries({ queryKey: ["skills", "unmanaged"] }),
      ]),
  });
}

export function useConfirmSkillUpdate() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: SkillConfirmUpdateRequest) =>
      skillEditorApi.confirmUpdate(request),
    onSuccess: (_data, request) => {
      queryClient.setQueryData<SkillUpdateCheckResult>(
        ["skills", "updates"],
        (oldData) =>
          oldData && {
            ...oldData,
            updates: oldData.updates.filter((u) => u.id !== request.id),
          },
      );
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: ["skills", "updates"] }),
        queryClient.invalidateQueries({ queryKey: ["skills", "backups"] }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", "missing"],
        }),
      ]),
  });
}

export function useDeleteSkillPermanently() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => skillEditorApi.deletePermanently(id),
    onSuccess: (_data, id) => {
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed"],
        (oldData) => oldData?.filter((skill) => skill.id !== id),
      );
      queryClient.setQueryData<SkillUpdateCheckResult>(
        ["skills", "updates"],
        (oldData) =>
          oldData && {
            ...oldData,
            updates: oldData.updates.filter((u) => u.id !== id),
          },
      );
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
        queryClient.invalidateQueries({ queryKey: SKILL_SYNC_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: ["skills", "unmanaged"] }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", "missing"],
        }),
      ]),
  });
}
