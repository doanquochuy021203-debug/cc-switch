import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  buildCatalogGithubRef,
  catalogApi,
  catalogKey,
  normalizeCatalogNote,
  type CatalogEntry,
  type CatalogItem,
} from "@/lib/api/catalog";
import {
  resetCatalogCache,
  useCatalogTranslations,
} from "@/hooks/useCatalogTranslations";
import { useVisibleItems } from "@/hooks/useVisibleItems";

vi.mock("@/lib/api/catalog", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/catalog")>();
  return {
    ...actual,
    catalogApi: {
      lookup: vi.fn(),
      translate: vi.fn(),
      setNote: vi.fn(),
      getAiSettings: vi.fn(),
      setAiSettings: vi.fn(),
      runAi: vi.fn(),
    },
  };
});

const lookupMock = vi.mocked(catalogApi.lookup);
const translateMock = vi.mocked(catalogApi.translate);
const setNoteMock = vi.mocked(catalogApi.setNote);

describe("catalog key and helper functions", () => {
  it("builds canonical keys for all five contexts", () => {
    expect(catalogKey.skill("owner/repo:alpha")).toBe("skill:owner/repo:alpha");
    expect(catalogKey.repo("acme", "skills", "/sub/dir/")).toBe(
      "repo:acme/skills/sub/dir",
    );
    expect(catalogKey.skillssh("acme/tools", "browser")).toBe(
      "skillssh:acme/tools/browser",
    );
    expect(catalogKey.plugin("claude", "frontend@official")).toBe(
      "plugin:claude:frontend@official",
    );
    expect(catalogKey.agent("reviewer")).toBe("agent:reviewer");
  });

  it("omits empty or HEAD branches from github refs and normalizes notes", () => {
    expect(
      buildCatalogGithubRef("acme", "skills", "/skills/browser/", ""),
    ).toEqual({
      owner: "acme",
      repo: "skills",
      path: "skills/browser",
    });
    expect(
      buildCatalogGithubRef("acme", "skills", "skills/browser", "HEAD"),
    ).toEqual({
      owner: "acme",
      repo: "skills",
      path: "skills/browser",
    });
    expect(
      buildCatalogGithubRef("acme", "skills", "skills/browser", "main"),
    ).toEqual({
      owner: "acme",
      repo: "skills",
      branch: "main",
      path: "skills/browser",
    });
    expect(normalizeCatalogNote("   ")).toBeNull();
    expect(normalizeCatalogNote("  Ghi chú  ")).toBe("Ghi chú");
    expect(normalizeCatalogNote(null)).toBeNull();
  });
});

describe("useCatalogTranslations", () => {
  beforeEach(() => {
    resetCatalogCache();
    lookupMock.mockReset().mockResolvedValue([]);
    translateMock.mockReset().mockResolvedValue([]);
    setNoteMock.mockReset();
  });

  it("batches cache-only lookup for offscreen keys and supports bilingual search", async () => {
    lookupMock.mockResolvedValueOnce([
      {
        key: "skill:a",
        original: "Generate commit messages",
        translated: "Tạo thông điệp commit",
        customViNote: null,
      },
      {
        key: "skill:b",
        original: "Review pull requests",
        translated: "Đánh giá PR",
        customViNote: "Kiểm tra code trước khi merge",
      },
    ]);

    const { result } = renderHook(() =>
      useCatalogTranslations({
        lookupKeys: ["skill:a", "skill:b"],
        visibleItems: [],
        enabled: true,
        isVi: true,
        lookupBatchSize: 1,
      }),
    );

    await waitFor(() => {
      expect(lookupMock).toHaveBeenCalledTimes(2);
    });
    expect(lookupMock).toHaveBeenNthCalledWith(1, ["skill:a"]);
    expect(lookupMock).toHaveBeenNthCalledWith(2, ["skill:b"]);

    // Wait for store update after first batch
    await waitFor(() => {
      expect(result.current.entries["skill:a"]?.translated).toBe(
        "Tạo thông điệp commit",
      );
    });

    // No visible items -> zero translate calls
    expect(translateMock).not.toHaveBeenCalled();
    expect(
      result.current.matchesQuery(
        "commit",
        ["alpha"],
        "skill:a",
        "Generate commit messages",
      ),
    ).toBe(true);
    expect(
      result.current.matchesQuery(
        "thông điệp",
        ["alpha"],
        "skill:a",
        "Generate commit messages",
      ),
    ).toBe(true);
    expect(
      result.current.matchesQuery(
        "trước khi merge",
        ["beta"],
        "skill:b",
        "Review pull requests",
      ),
    ).toBe(true);
  });

  it("does not auto-translate by default and translates only uncached items on manual translateItems", async () => {
    lookupMock.mockResolvedValueOnce([
      {
        key: "repo:a/b/cached",
        original: "Cached description",
        translated: "Mô tả đã lưu",
        customViNote: null,
      },
    ]);
    translateMock.mockResolvedValueOnce([
      {
        key: "skillssh:owner/repo/browser",
        original: "Automates browser testing",
        translated: "Tự động kiểm thử trình duyệt",
        customViNote: null,
      },
    ]);

    const visibleItems: CatalogItem[] = [
      { key: "repo:a/b/cached", description: "Cached description" },
      {
        key: "skillssh:owner/repo/browser",
        description: "",
        github: { owner: "owner", repo: "repo", path: "browser" },
      },
    ];

    const { result } = renderHook(() =>
      useCatalogTranslations({
        lookupKeys: [
          "repo:a/b/cached",
          "skillssh:owner/repo/browser",
          "repo:a/b/offscreen",
        ],
        visibleItems,
        enabled: true,
        isVi: true,
      }),
    );

    await waitFor(() => {
      expect(lookupMock).toHaveBeenCalledTimes(1);
    });
    expect(translateMock).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.translateItems(visibleItems);
    });

    expect(translateMock).toHaveBeenCalledTimes(1);
    expect(translateMock).toHaveBeenCalledWith(
      [
        {
          key: "skillssh:owner/repo/browser",
          description: "",
          github: { owner: "owner", repo: "repo", path: "browser" },
        },
      ],
      true,
    );
    await waitFor(() => {
      expect(
        result.current.getDisplayDescription("skillssh:owner/repo/browser", ""),
      ).toBe("Tự động kiểm thử trình duyệt");
    });
    expect(
      result.current.getOriginalDescription("skillssh:owner/repo/browser", ""),
    ).toBe("Automates browser testing");
  });

  it("re-translates when source description changes on translateItem and overlays partial responses safely", async () => {
    lookupMock.mockResolvedValueOnce([
      {
        key: "skill:one",
        original: "Old description",
        translated: "Mô tả cũ",
        customViNote: "Ghi chú ghim",
      },
    ]);
    translateMock.mockResolvedValueOnce([
      {
        key: "skill:one",
        original: "New description",
        translated: "Mô tả mới",
        customViNote: undefined as unknown as string | null,
      },
    ]);

    const { result, rerender } = renderHook(
      ({ desc }: { desc: string }) =>
        useCatalogTranslations({
          lookupKeys: ["skill:one"],
          visibleItems: [{ key: "skill:one", description: desc }],
          enabled: true,
          isVi: true,
        }),
      { initialProps: { desc: "Old description" } },
    );

    await waitFor(() => {
      expect(result.current.entries["skill:one"]?.original).toBe(
        "Old description",
      );
    });
    expect(translateMock).not.toHaveBeenCalled();

    rerender({ desc: "New description" });
    expect(translateMock).not.toHaveBeenCalled();

    await act(async () => {
      await result.current.translateItem({
        key: "skill:one",
        description: "New description",
      });
    });

    expect(translateMock).toHaveBeenCalledWith(
      [{ key: "skill:one", description: "New description" }],
      true,
    );
    await waitFor(() => {
      expect(result.current.entries["skill:one"]?.translated).toBe("Mô tả mới");
    });
    // Partial response omitted customViNote -> preserved
    expect(result.current.entries["skill:one"]?.customViNote).toBe(
      "Ghi chú ghim",
    );
  });

  it("does not loop on translate failure when autoTranslate is enabled and allows explicit retry", async () => {
    lookupMock.mockResolvedValueOnce([]);
    translateMock.mockRejectedValueOnce(new Error("Rate limited"));

    const item: CatalogItem = {
      key: "plugin:claude:lint",
      description: "Lint markdown files",
    };

    const { result } = renderHook(() =>
      useCatalogTranslations({
        lookupKeys: [item.key],
        visibleItems: [item],
        enabled: true,
        autoTranslate: true,
        isVi: true,
      }),
    );

    await waitFor(() => {
      expect(result.current.errors[item.key]).toContain("Rate limited");
    });
    expect(translateMock).toHaveBeenCalledTimes(1);

    translateMock.mockResolvedValueOnce([
      {
        key: item.key,
        original: item.description,
        translated: "Kiểm tra tệp markdown",
        customViNote: null,
      },
    ]);

    await act(async () => {
      await result.current.retryItem(item);
    });

    expect(translateMock).toHaveBeenCalledTimes(2);
    expect(result.current.errors[item.key]).toBeUndefined();
    expect(result.current.entries[item.key]?.translated).toBe(
      "Kiểm tra tệp markdown",
    );
  });

  it("pins and clears custom Vietnamese notes cleanly", async () => {
    lookupMock.mockResolvedValueOnce([]);
    const pinned: CatalogEntry = {
      key: "agent:reviewer",
      original: "Reviews diffs",
      translated: "Duyệt diff",
      customViNote: "Soi lỗi trước khi merge",
    };
    const cleared: CatalogEntry = { ...pinned, customViNote: null };
    setNoteMock.mockResolvedValueOnce(pinned).mockResolvedValueOnce(cleared);

    const { result } = renderHook(() =>
      useCatalogTranslations({
        lookupKeys: ["agent:reviewer"],
        enabled: true,
        isVi: true,
      }),
    );

    await act(async () => {
      await result.current.saveNote(
        "agent:reviewer",
        "  Soi lỗi trước khi merge  ",
      );
    });
    expect(setNoteMock).toHaveBeenLastCalledWith(
      "agent:reviewer",
      "Soi lỗi trước khi merge",
    );
    expect(result.current.getDisplayDescription("agent:reviewer")).toBe(
      "Soi lỗi trước khi merge",
    );

    await act(async () => {
      await result.current.saveNote("agent:reviewer", null);
    });
    expect(setNoteMock).toHaveBeenLastCalledWith("agent:reviewer", null);
    expect(result.current.getDisplayDescription("agent:reviewer")).toBe(
      "Duyệt diff",
    );
  });

  it("passes translateToVi=false for non-vi missing-description header fetches", async () => {
    lookupMock.mockResolvedValueOnce([]);
    translateMock.mockResolvedValueOnce([
      {
        key: "skillssh:owner/repo/browser",
        original: "Automates browser testing",
        translated: null,
        customViNote: null,
      },
    ]);

    const item: CatalogItem = {
      key: "skillssh:owner/repo/browser",
      description: "",
      github: { owner: "owner", repo: "repo", path: "browser" },
    };

    const { result } = renderHook(() =>
      useCatalogTranslations({
        lookupKeys: [item.key],
        visibleItems: [item],
        enabled: true,
        autoTranslate: true,
        isVi: false,
      }),
    );

    await waitFor(() => {
      expect(translateMock).toHaveBeenCalledWith([item], false);
    });
    await waitFor(() => {
      expect(result.current.getDisplayDescription(item.key, "")).toBe(
        "Automates browser testing",
      );
    });
  });
});

describe("useVisibleItems", () => {
  it("rebinds IntersectionObserver when rootRef mounts late", async () => {
    const instances: Array<{
      root: Element | Document | null;
      observed: Element[];
      disconnected: boolean;
    }> = [];
    const OriginalIO = globalThis.IntersectionObserver;

    class MockIO {
      root: Element | Document | null;
      observed: Element[] = [];
      disconnected = false;
      constructor(
        _cb: IntersectionObserverCallback,
        options?: IntersectionObserverInit,
      ) {
        this.root = options?.root ?? null;
        instances.push(this);
      }
      observe(el: Element) {
        this.observed.push(el);
      }
      unobserve() {}
      disconnect() {
        this.disconnected = true;
      }
    }
    globalThis.IntersectionObserver =
      MockIO as unknown as typeof IntersectionObserver;

    try {
      const rootRef = { current: null as HTMLElement | null };
      const rowEl = document.createElement("div");
      const scrollEl = document.createElement("div");

      const { result } = renderHook(() => useVisibleItems({ rootRef }));
      expect(instances).toHaveLength(1);
      expect(instances[0].root).toBeNull();

      // Simulate scroll container mounting after initial effect
      rootRef.current = scrollEl;
      act(() => {
        result.current.observeElement("plugin:claude:a")(rowEl);
      });

      expect(instances).toHaveLength(2);
      expect(instances[0].disconnected).toBe(true);
      expect(instances[1].root).toBe(scrollEl);
      expect(instances[1].observed).toContain(rowEl);
    } finally {
      globalThis.IntersectionObserver = OriginalIO;
    }
  });
});
