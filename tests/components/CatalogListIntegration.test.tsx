import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { catalogApi } from "@/lib/api/catalog";
import { resetCatalogCache } from "@/hooks/useCatalogTranslations";
import type { DiscoverableSkill, SkillsShSearchResult } from "@/lib/api/skills";
import type { PluginEntry } from "@/lib/api/plugins";

const state = vi.hoisted(() => ({
  virtualIndices: [0] as number[],
  discoverable: [] as DiscoverableSkill[],
  skillsSh: undefined as SkillsShSearchResult | undefined,
  installedPlugins: [] as PluginEntry[],
  catalogPlugins: [] as PluginEntry[],
}));

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    warning: vi.fn(),
    info: vi.fn(),
  },
}));

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => true,
}));

vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 56,
    getVirtualItems: () =>
      state.virtualIndices
        .filter((index) => index < count)
        .map((index) => ({
          index,
          key: index,
          start: index * 56,
        })),
  }),
}));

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

vi.mock("@/hooks/useSkills", () => ({
  useDiscoverableSkills: () => ({
    data: state.discoverable,
    isLoading: false,
    isFetching: false,
    isError: false,
  }),
  useRefreshDiscoverableSkills: () => vi.fn(),
  useDiscoverableSkillsFailures: () => ({ data: [] }),
  useInstalledSkills: () => ({ data: [], isLoading: false }),
  useInstallSkill: () => ({ mutateAsync: vi.fn() }),
  useSkillRepos: () => ({
    data: [{ owner: "acme", name: "skills", branch: "main", enabled: true }],
    isLoading: false,
    refetch: vi.fn(),
  }),
  useAddSkillRepo: () => ({ mutateAsync: vi.fn() }),
  useRemoveSkillRepo: () => ({ mutateAsync: vi.fn() }),
  useSearchSkillsSh: () => ({
    data: state.skillsSh,
    isLoading: false,
    isFetching: false,
  }),
}));

vi.mock("@/lib/api/plugins", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/plugins")>()),
  pluginsApi: {
    listInstalled: vi.fn(async () => state.installedPlugins),
    listCatalog: vi.fn(async () => state.catalogPlugins),
    listMarketplaces: vi.fn(async () => []),
    install: vi.fn(),
    uninstall: vi.fn(),
    setEnabled: vi.fn(),
    update: vi.fn(),
    addMarketplace: vi.fn(),
    removeMarketplace: vi.fn(),
    refreshMarketplaces: vi.fn(),
  },
}));

import { SkillsPage } from "@/components/skills/SkillsPage";
import { PluginsPage, filterPlugins } from "@/components/plugins/PluginsPage";

const lookupMock = vi.mocked(catalogApi.lookup);
const translateMock = vi.mocked(catalogApi.translate);

describe("Catalog integration across SkillsPage and PluginsPage", () => {
  beforeEach(async () => {
    resetCatalogCache();
    await i18n.changeLanguage("vi");
    lookupMock.mockReset().mockResolvedValue([]);
    translateMock.mockReset().mockResolvedValue([]);
    state.virtualIndices = [0];
    state.discoverable = [];
    state.skillsSh = undefined;
    state.installedPlugins = [];
    state.catalogPlugins = [];
  });

  it("looks up all repo rows for bilingual search and translates only on manual click", async () => {
    state.discoverable = [
      {
        key: "r1",
        name: "alpha-tool",
        description: "Formats JSON files",
        directory: "alpha-tool",
        repoOwner: "acme",
        repoName: "skills",
        repoBranch: "main",
      },
      {
        key: "r2",
        name: "beta-tool",
        description: "Audits SQL queries",
        directory: "beta-tool",
        repoOwner: "acme",
        repoName: "skills",
        repoBranch: "main",
      },
    ];
    lookupMock.mockResolvedValueOnce([
      {
        key: "repo:acme/skills/beta-tool",
        original: "Audits SQL queries",
        translated: "Kiểm tra truy vấn cơ sở dữ liệu",
        customViNote: null,
      },
    ]);
    translateMock.mockResolvedValueOnce([
      {
        key: "repo:acme/skills/alpha-tool",
        original: "Formats JSON files",
        translated: "Định dạng tệp JSON",
        customViNote: null,
      },
    ]);

    render(
      <SkillsPage
        source="repos"
        visibleAppIds={["claude"]}
        installTargets={["claude"]}
        onInstallTargetsChange={vi.fn()}
        installTo={vi.fn()}
        onShowInstalled={vi.fn()}
        onOpenRepoManager={vi.fn()}
        onEnableFailures={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(lookupMock).toHaveBeenCalledWith([
        "repo:acme/skills/alpha-tool",
        "repo:acme/skills/beta-tool",
      ]);
    });
    expect(translateMock).not.toHaveBeenCalled();

    await userEvent.click(
      screen.getByRole("button", {
        name: /Dịch mô tả cho alpha-tool|Translate description for alpha-tool/i,
      }),
    );

    await waitFor(() => {
      expect(translateMock).toHaveBeenCalledWith(
        [
          {
            key: "repo:acme/skills/alpha-tool",
            description: "Formats JSON files",
            github: {
              owner: "acme",
              repo: "skills",
              branch: "main",
              path: "alpha-tool",
            },
          },
        ],
        true,
      );
    });
    expect(await screen.findByText("Định dạng tệp JSON")).toBeInTheDocument();

    // Offscreen cached Vietnamese entry is searchable
    const search = screen.getByRole("textbox");
    await userEvent.type(search, "cơ sở dữ liệu");
    expect(await screen.findByText("beta-tool")).toBeInTheDocument();
  });

  it("fetches github header and localizes skills.sh rows missing descriptions on manual click", async () => {
    state.skillsSh = {
      query: "browser",
      skills: [
        {
          key: "agent-browser:vercel:skills",
          name: "agent-browser",
          directory: "skills/agent-browser",
          repoOwner: "vercel",
          repoName: "skills",
          repoBranch: "",
          installs: 500,
        },
      ],
    };
    translateMock.mockResolvedValueOnce([
      {
        key: "skillssh:vercel/skills/skills/agent-browser",
        original: "Browser automation skill",
        translated: "Kỹ năng tự động hoá trình duyệt",
        customViNote: null,
      },
    ]);

    render(
      <SkillsPage
        source="skillssh"
        visibleAppIds={["claude"]}
        installTargets={["claude"]}
        onInstallTargetsChange={vi.fn()}
        installTo={vi.fn()}
        onShowInstalled={vi.fn()}
        onOpenRepoManager={vi.fn()}
        onEnableFailures={vi.fn()}
      />,
    );

    const search = screen.getByRole("textbox");
    await userEvent.type(search, "browser{Enter}");

    expect(translateMock).not.toHaveBeenCalled();

    await userEvent.click(
      await screen.findByRole("button", {
        name: /Dịch mô tả cho agent-browser|Translate description for agent-browser/i,
      }),
    );

    await waitFor(() => {
      expect(translateMock).toHaveBeenCalledWith(
        [
          {
            key: "skillssh:vercel/skills/skills/agent-browser",
            description: "",
            github: {
              owner: "vercel",
              repo: "skills",
              path: "skills/agent-browser",
            },
          },
        ],
        true,
      );
    });
    expect(
      await screen.findByText("Kỹ năng tự động hoá trình duyệt"),
    ).toBeInTheDocument();
    // Canonical skill name preserved
    expect(screen.getByText("agent-browser")).toBeInTheDocument();
  });

  it("filters plugins bilingually using cached catalog entries and custom notes", () => {
    const entries: PluginEntry[] = [
      {
        id: "lint@official",
        name: "lint",
        marketplace: "official",
        description: "Check formatting",
        installed: true,
        enabled: true,
        manageable: true,
        installable: true,
      },
    ];
    const catalogEntries = {
      "plugin:claude:lint@official": {
        key: "plugin:claude:lint@official",
        original: "Check formatting",
        translated: "Kiểm tra định dạng mã",
        customViNote: "Dùng trước khi commit",
      },
    };

    expect(
      filterPlugins(entries, "định dạng", catalogEntries, "claude"),
    ).toHaveLength(1);
    expect(
      filterPlugins(entries, "formatting", catalogEntries, "claude"),
    ).toHaveLength(1);
    expect(
      filterPlugins(entries, "trước khi commit", catalogEntries, "claude"),
    ).toHaveLength(1);
    expect(filterPlugins(entries, "formatting")).toHaveLength(1);
  });

  it("retains local Vietnamese skills.sh matches when remote query has no results", async () => {
    state.skillsSh = {
      query: "browser",
      skills: [
        {
          key: "agent-browser:vercel:skills",
          name: "agent-browser",
          directory: "skills/agent-browser",
          repoOwner: "vercel",
          repoName: "skills",
          repoBranch: "main",
          installs: 500,
        },
      ],
    };
    translateMock.mockResolvedValueOnce([
      {
        key: "skillssh:vercel/skills/skills/agent-browser",
        original: "Browser automation skill",
        translated: "Kỹ năng tự động hoá trình duyệt",
        customViNote: null,
      },
    ]);

    const { rerender } = render(
      <SkillsPage
        source="skillssh"
        visibleAppIds={["claude"]}
        installTargets={["claude"]}
        onInstallTargetsChange={vi.fn()}
        installTo={vi.fn()}
        onShowInstalled={vi.fn()}
        onOpenRepoManager={vi.fn()}
        onEnableFailures={vi.fn()}
      />,
    );

    await userEvent.click(
      await screen.findByRole("button", {
        name: /Dịch mô tả cho agent-browser|Translate description for agent-browser/i,
      }),
    );

    expect(
      await screen.findByText("Kỹ năng tự động hoá trình duyệt"),
    ).toBeInTheDocument();

    // Remote server returns empty for Vietnamese query
    state.skillsSh = { query: "trình duyệt", skills: [] };
    const search = screen.getByRole("textbox");
    await userEvent.type(search, "trình duyệt{Enter}");
    rerender(
      <SkillsPage
        source="skillssh"
        visibleAppIds={["claude"]}
        installTargets={["claude"]}
        onInstallTargetsChange={vi.fn()}
        installTo={vi.fn()}
        onShowInstalled={vi.fn()}
        onOpenRepoManager={vi.fn()}
        onEnableFailures={vi.fn()}
      />,
    );

    expect(await screen.findByText("agent-browser")).toBeInTheDocument();
  });

  it("translates visible row with updated branch on manual toolbar click", async () => {
    state.discoverable = [
      {
        key: "r1",
        name: "alpha-tool",
        description: "",
        directory: "alpha-tool",
        repoOwner: "acme",
        repoName: "skills",
        repoBranch: "main",
      },
    ];
    translateMock
      .mockResolvedValueOnce([
        {
          key: "repo:acme/skills/alpha-tool",
          original: "",
          translated: null,
          customViNote: null,
        },
      ])
      .mockResolvedValueOnce([
        {
          key: "repo:acme/skills/alpha-tool",
          original: "Formats JSON files",
          translated: "Định dạng JSON (dev)",
          customViNote: null,
        },
      ]);

    const { rerender } = render(
      <SkillsPage
        source="repos"
        visibleAppIds={["claude"]}
        installTargets={["claude"]}
        onInstallTargetsChange={vi.fn()}
        installTo={vi.fn()}
        onShowInstalled={vi.fn()}
        onOpenRepoManager={vi.fn()}
        onEnableFailures={vi.fn()}
      />,
    );

    await userEvent.click(
      await screen.findByRole("button", { name: /^(Dịch|Translate)$/i }),
    );
    await waitFor(() => {
      expect(translateMock).toHaveBeenCalledTimes(1);
    });

    state.discoverable = [
      {
        ...state.discoverable[0],
        repoBranch: "dev",
      },
    ];
    rerender(
      <SkillsPage
        source="repos"
        visibleAppIds={["claude"]}
        installTargets={["claude"]}
        onInstallTargetsChange={vi.fn()}
        installTo={vi.fn()}
        onShowInstalled={vi.fn()}
        onOpenRepoManager={vi.fn()}
        onEnableFailures={vi.fn()}
      />,
    );

    await userEvent.click(
      await screen.findByRole("button", { name: /^(Dịch|Translate)$/i }),
    );
    await waitFor(() => {
      expect(translateMock).toHaveBeenCalledTimes(2);
    });
    expect(translateMock).toHaveBeenLastCalledWith(
      [
        expect.objectContaining({
          key: "repo:acme/skills/alpha-tool",
          github: expect.objectContaining({ branch: "dev" }),
        }),
      ],
      true,
    );
  });

  it("limits bulk lookup to the active PluginsPage tab", async () => {
    state.installedPlugins = [
      {
        id: "fmt@official",
        name: "fmt",
        marketplace: "official",
        description: "Formats code",
        installed: true,
        enabled: true,
        manageable: true,
        installable: true,
      },
    ];
    state.catalogPlugins = [
      ...state.installedPlugins,
      {
        id: "sec@official",
        name: "sec",
        marketplace: "official",
        description: "Security scan",
        installed: false,
        enabled: false,
        manageable: false,
        installable: true,
      },
    ];

    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={client}>
        <PluginsPage apps={["claude"]} initialApp="claude" />
      </QueryClientProvider>,
    );

    await waitFor(() => {
      expect(lookupMock).toHaveBeenCalledWith(["plugin:claude:fmt@official"]);
    });
    expect(lookupMock).not.toHaveBeenCalledWith(
      expect.arrayContaining(["plugin:claude:sec@official"]),
    );

    await userEvent.click(
      screen.getByRole("tab", { name: /pluginsPage\.viewDiscover/i }),
    );
    await waitFor(() => {
      expect(lookupMock).toHaveBeenCalledWith(["plugin:claude:sec@official"]);
    });
  });
});
