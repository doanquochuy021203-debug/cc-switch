import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  SKILL_SYNC_QUERY_KEY,
  useSetSkillAutoSync,
  type SkillSyncStatus,
} from "@/hooks/useSkillSync";
import { skillSyncApi } from "@/lib/api/skillSync";

describe("useSetSkillAutoSync", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  it("strips transient warnings from SKILL_SYNC_QUERY_KEY while returning them to caller", async () => {
    const setAutoSyncSpy = vi
      .spyOn(skillSyncApi, "setAutoSync")
      .mockResolvedValueOnce({
        autoSync: true,
        installedApps: ["claude"],
        entries: [],
        warnings: ["Target mirror skipped"],
      } as SkillSyncStatus & { warnings?: string[] });

    const qc = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });

    const { result } = renderHook(() => useSetSkillAutoSync(), {
      wrapper: ({ children }) => (
        <QueryClientProvider client={qc}>{children}</QueryClientProvider>
      ),
    });

    let response: unknown;
    await act(async () => {
      response = await result.current.mutateAsync(true);
    });

    expect(setAutoSyncSpy).toHaveBeenCalledWith(true);
    expect((response as { warnings?: string[] }).warnings).toEqual([
      "Target mirror skipped",
    ]);

    const cached = qc.getQueryData<SkillSyncStatus & { warnings?: string[] }>(
      SKILL_SYNC_QUERY_KEY,
    );
    expect(cached).toEqual({
      autoSync: true,
      installedApps: ["claude"],
      entries: [],
    });
    expect("warnings" in (cached ?? {})).toBe(false);
  });
});
