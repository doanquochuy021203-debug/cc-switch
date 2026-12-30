import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import en from "@/i18n/locales/en.json";
import UnifiedSkillsPanel from "@/components/skills/UnifiedSkillsPanel";
import type { InstalledSkill, SkillUpdateInfo } from "@/lib/api/skills";
import type { SkillSyncStatus } from "@/lib/api/skillSync";
import { waitForOverlayTransition } from "../utils/overlayTransition";

const m = vi.hoisted(() => ({
  installed: [] as InstalledSkill[],
  updates: [] as SkillUpdateInfo[],
  syncStatus: {
    autoSync: true,
    installedApps: ["claude", "codex"],
    entries: [],
  } as SkillSyncStatus,
  toggle: vi.fn(),
  bulkToggle: vi.fn(),
  uninstall: vi.fn(),
  updateSkill: vi.fn(),
  syncNow: vi.fn(),
  setAutoSync: vi.fn(),
  setHidden: vi.fn(),
  deletePermanently: vi.fn(),
  readFile: vi.fn(),
  previewUpdate: vi.fn(),
  confirmUpdate: vi.fn(),
  runAi: vi.fn(),
  invalidateSync: vi.fn(),
  toastSuccess: vi.fn(),
  toastWarning: vi.fn(),
  toastError: vi.fn(),
  toastInfo: vi.fn(),
}));

vi.mock("sonner", () => ({
  toast: {
    success: m.toastSuccess,
    warning: m.toastWarning,
    error: m.toastError,
    info: m.toastInfo,
  },
}));

vi.mock("@/components/mcp/useVisibleAppIds", () => ({
  useVisibleAppIds: (ids: string[]) =>
    ids.filter((id) => ["claude", "codex"].includes(id)),
}));

vi.mock("@/components/skills/SkillsStorageSheet", () => ({
  SkillsStorageSheet: () => null,
}));

vi.mock("@/lib/api/skillEditor", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/skillEditor")>();
  return {
    ...actual,
    skillEditorApi: {
      ...actual.skillEditorApi,
      readFile: m.readFile,
      previewUpdate: m.previewUpdate,
      confirmUpdate: m.confirmUpdate,
      getWorkspace: vi.fn(),
      saveWorkspace: vi.fn(),
      deletePermanently: m.deletePermanently,
    },
  };
});

vi.mock("@/lib/api/catalog", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/catalog")>();
  return {
    ...actual,
    isCatalogTauriRuntime: () => false,
    catalogApi: {
      ...actual.catalogApi,
      runAi: m.runAi,
      getAiSettings: vi.fn().mockResolvedValue({
        app: "claude",
        providerId: null,
        model: null,
      }),
    },
  };
});

vi.mock("@/hooks/useSkillSync", () => ({
  SKILL_SYNC_QUERY_KEY: ["skills", "syncStatus"],
  useSkillSyncStatus: () => ({
    data: m.syncStatus,
    isError: false,
    error: null,
    refetch: vi.fn(),
  }),
  useSkillSyncNow: () => ({ mutateAsync: m.syncNow, isPending: false }),
  useSetSkillAutoSync: () => ({ mutateAsync: m.setAutoSync, isPending: false }),
  useSetSkillHidden: () => ({ mutateAsync: m.setHidden, isPending: false }),
  useInvalidateSkillSyncStatus: () => m.invalidateSync,
}));

vi.mock("@/hooks/useSkillEditor", () => ({
  useSaveSkillWorkspace: () => ({ mutateAsync: vi.fn(), isPending: false }),
  usePreviewSkillUpdate: () => ({
    mutateAsync: m.previewUpdate,
    isPending: false,
  }),
  useConfirmSkillUpdate: () => ({
    mutateAsync: m.confirmUpdate,
    isPending: false,
  }),
  useDeleteSkillPermanently: () => ({
    mutateAsync: m.deletePermanently,
    isPending: false,
  }),
}));

vi.mock("@/hooks/useSkills", () => ({
  useInstalledSkills: () => ({
    data: m.installed,
    isLoading: false,
    isError: false,
    refetch: vi.fn(),
  }),
  useRefreshLocalSkillMetadata: () => ({}),
  useSkillBackups: () => ({ data: [], refetch: vi.fn(), isFetching: false }),
  useDeleteSkillBackup: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useToggleSkillApp: () => ({ mutateAsync: m.toggle, isPending: false }),
  useBulkToggleSkillApp: () => ({
    mutateAsync: m.bulkToggle,
    isPending: false,
  }),
  useRestoreSkillBackup: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useUninstallSkill: () => ({ mutateAsync: m.uninstall, isPending: false }),
  useMissingSkills: () => ({ data: [] }),
  useRemoveMissingSkills: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useScanUnmanagedSkills: () => ({ data: [], refetch: vi.fn() }),
  useImportSkillsFromApps: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useInstallSkillsFromZip: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useCheckSkillUpdates: () => ({
    data: { updates: m.updates, failures: [] },
    refetch: vi.fn(),
    isFetching: false,
    dataUpdatedAt: 0,
  }),
  useCheckSelectedSkillUpdates: () => ({
    mutateAsync: vi.fn(),
    isPending: false,
  }),
  useUpdateSkill: () => ({ mutateAsync: m.updateSkill, isPending: false }),
  useResyncSkillsToApps: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useIsResyncingSkills: () => false,
  useDiscoverableSkills: () => ({ data: [], refetch: vi.fn() }),
  useIsFetchingDiscoverableSkills: () => false,
  useRefreshDiscoverableSkills: () => vi.fn(),
  useRefreshSkillRepos: () => vi.fn(),
  useDiscoverableSkillsFailures: () => ({ data: [] }),
  useSkillRepos: () => ({ data: [], refetch: vi.fn() }),
  useSkillRepoTokens: () => ({ data: { hosts: [], secureStorage: true } }),
  useSkillRepoTokenActions: () => ({ setToken: vi.fn(), deleteToken: vi.fn() }),
  useAddSkillRepo: () => ({ mutateAsync: vi.fn() }),
  useRemoveSkillRepo: () => ({ mutateAsync: vi.fn() }),
  useSearchSkillsSh: () => ({ data: undefined, isLoading: false }),
  useInstallSkill: () => ({ mutateAsync: vi.fn() }),
}));

const pluginSkill: InstalledSkill = {
  id: "plugin:alpha",
  name: "Plugin Alpha",
  description: "Supplied by plugin",
  directory: "plugin-alpha",
  apps: {
    claude: false,
    codex: false,
    gemini: false,
    opencode: false,
    openclaw: false,
    hermes: false,
    pi: false,
  },
  installedAt: 1,
  updatedAt: 1,
};

const localSkill: InstalledSkill = {
  id: "local:beta",
  name: "Local Beta",
  description: "Edited locally",
  directory: "local-beta",
  apps: {
    claude: true,
    codex: false,
    gemini: false,
    opencode: false,
    openclaw: false,
    hermes: false,
    pi: false,
  },
  installedAt: 1,
  updatedAt: 1,
};

describe("UnifiedSkillsPanel B and C flows", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    if (!i18n.isInitialized) {
      await i18n.init({
        lng: "en",
        fallbackLng: "en",
        resources: { en: { translation: en } },
        interpolation: { escapeValue: false },
      });
    } else {
      await i18n.changeLanguage("en");
    }
    m.installed = [pluginSkill, localSkill];
    m.updates = [];
    m.syncStatus = {
      autoSync: true,
      installedApps: ["claude", "codex"],
      entries: [
        {
          id: "plugin:alpha",
          pluginApps: ["claude"],
          pluginNames: ["CorePack"],
          hidden: false,
          localOverride: false,
          updateAvailable: true,
          excludedApps: [],
        },
        {
          id: "local:beta",
          pluginApps: [],
          pluginNames: [],
          hidden: false,
          localOverride: true,
          updateAvailable: false,
          excludedApps: ["codex"],
        },
      ],
    };
    m.syncNow.mockResolvedValue({
      ...m.syncStatus,
      warnings: ["codex skipped"],
    });
    m.setAutoSync.mockResolvedValue({ ...m.syncStatus, autoSync: false });
    m.setHidden.mockResolvedValue(undefined);
    m.deletePermanently.mockResolvedValue(undefined);
    m.readFile.mockResolvedValue("# Real Skill Markdown\n\nFull content.");
    m.previewUpdate.mockResolvedValue({
      before: "old plugin text",
      after: "new plugin text",
      files: ["SKILL.md"],
      revision: "r-old",
      sourceRevision: "r-new",
    });
    m.confirmUpdate.mockResolvedValue(undefined);
    m.runAi.mockResolvedValue("AI output");
  });

  it("shows plugin badge, disables duplicate plugin cell toggle, hides plugin, and links to Plugins", async () => {
    const user = userEvent.setup();
    const onOpenPlugins = vi.fn();

    render(<UnifiedSkillsPanel onOpenPlugins={onOpenPlugins} />);

    expect(screen.getByText("CorePack")).toBeInTheDocument();
    expect(screen.getByText("Local Override")).toBeInTheDocument();

    // Plugin-supplied cell for Claude is disabled and marked plugin-managed
    const pluginCell = screen.getByRole("button", {
      name: /Plugin Alpha · Claude Code: provided by plugin/i,
    });
    expect(pluginCell).toBeDisabled();
    expect(pluginCell).toHaveAttribute("data-plugin-managed", "true");

    // Excluded auto-sync exception marker is shown on Local Beta -> Codex
    const excludedSpan = document.querySelector(
      '[data-excluded-exception="true"]',
    );
    expect(excludedSpan).not.toBeNull();

    // Open plugin row menu -> Open Plugins shortcut
    await waitForOverlayTransition();
    const moreButtons = screen.getAllByRole("button", {
      name: /skillsPage\.rowMoreAria|More actions/i,
    });
    await user.click(moreButtons[0]);
    await user.click(
      await screen.findByRole("menuitem", { name: "Open Plugins" }),
    );
    expect(onOpenPlugins).toHaveBeenCalledTimes(1);

    // Hide plugin skill instead of uninstall/delete
    await waitForOverlayTransition();
    await user.click(moreButtons[0]);
    await user.click(
      await screen.findByRole("menuitem", { name: "Hide skill" }),
    );
    await waitFor(() =>
      expect(m.setHidden).toHaveBeenCalledWith({
        id: "plugin:alpha",
        hidden: true,
      }),
    );
    expect(m.deletePermanently).not.toHaveBeenCalled();
  });

  it("supports auto-sync toggle, sync now with warnings, and permanent delete confirmation", async () => {
    const user = userEvent.setup();
    render(<UnifiedSkillsPanel />);

    // Auto-sync toggle
    await user.click(
      screen.getByRole("switch", {
        name: /Auto-sync skills to installed apps/i,
      }),
    );
    await waitFor(() => expect(m.setAutoSync).toHaveBeenCalledWith(false));

    // Sync now surfaces warnings
    await user.click(screen.getByRole("button", { name: "Sync now" }));
    await waitFor(() => expect(m.syncNow).toHaveBeenCalledTimes(1));
    expect(m.toastWarning).toHaveBeenCalled();

    // Permanent delete for non-plugin skill asks explicit red confirmation
    await waitForOverlayTransition();
    const moreButtons = screen.getAllByRole("button", {
      name: /skillsPage\.rowMoreAria|More actions/i,
    });
    await user.click(moreButtons[1]);
    await user.click(
      await screen.findByRole("menuitem", { name: "Delete permanently…" }),
    );
    await screen.findByText("Permanently delete skill?");
    await user.click(
      screen.getByRole("button", { name: "Delete permanently" }),
    );
    await waitFor(() =>
      expect(m.deletePermanently).toHaveBeenCalledWith("local:beta"),
    );
  });

  it("routes protected plugin updateAvailable through diff preview instead of silent overwrite", async () => {
    const user = userEvent.setup();
    render(<UnifiedSkillsPanel />);

    const updateBtn = screen.getByRole("button", {
      name: /skillsPage\.rowUpdateAria|Update Plugin Alpha/i,
    });
    await user.click(updateBtn);

    await screen.findByText("new plugin text");
    expect(m.updateSkill).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Confirm update" }));
    await waitFor(() =>
      expect(m.confirmUpdate).toHaveBeenCalledWith({
        id: "plugin:alpha",
        revision: "r-old",
        sourceRevision: "r-new",
      }),
    );
  });

  it("loads real SKILL.md into CatalogAiPane without pending placeholder hint", async () => {
    const user = userEvent.setup();
    render(<UnifiedSkillsPanel />);

    await waitForOverlayTransition();
    const moreButtons = screen.getAllByRole("button", {
      name: /skillsPage\.rowMoreAria|More actions/i,
    });
    await user.click(moreButtons[1]);
    await user.click(
      await screen.findByRole("menuitem", { name: "AI Translate / Explain…" }),
    );

    await waitFor(() =>
      expect(m.readFile).toHaveBeenCalledWith("local:beta", "SKILL.md"),
    );
    expect(
      screen.queryByText(/upcoming Skill Editor/i),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "AI Explain" }));
    await waitFor(() =>
      expect(m.runAi).toHaveBeenCalledWith(
        expect.objectContaining({
          markdown: "# Real Skill Markdown\n\nFull content.",
          action: "explain",
        }),
      ),
    );
  });

  it("routes modified repo skill (without localOverride/updateAvailable) to diff preview", async () => {
    const user = userEvent.setup();
    const repoSkill: InstalledSkill = {
      id: "owner/repo:modified-skill",
      name: "Modified Repo Skill",
      description: "Edited locally",
      directory: "modified-skill",
      repoOwner: "owner",
      repoName: "repo",
      apps: {
        claude: true,
        codex: false,
        gemini: false,
        opencode: false,
        openclaw: false,
        hermes: false,
        pi: false,
      },
      installedAt: 1,
      updatedAt: 1,
    };
    m.installed = [repoSkill];
    m.updates = [
      { id: repoSkill.id, name: repoSkill.name, remoteHash: "remote-1" },
    ];
    m.syncStatus = {
      autoSync: false,
      installedApps: ["claude", "codex"],
      entries: [
        {
          id: repoSkill.id,
          pluginApps: [],
          pluginNames: [],
          hidden: false,
          modified: true,
          localOverride: false,
          updateAvailable: false,
          excludedApps: [],
        },
      ],
    };

    render(<UnifiedSkillsPanel />);

    await user.click(
      screen.getByRole("button", {
        name: /skillsPage\.rowUpdateAria|Update Modified Repo Skill/i,
      }),
    );

    await screen.findByText("new plugin text");
    expect(m.updateSkill).not.toHaveBeenCalled();
    expect(m.previewUpdate).toHaveBeenCalledWith(repoSkill.id);
    expect(screen.getByText(/Local Override/i)).toBeInTheDocument();
  });

  it("falls back to diff preview on SKILL_UPDATE_CONFIRM_REQUIRED without error toast and invalidates sync", async () => {
    const user = userEvent.setup();
    const repoSkill: InstalledSkill = {
      id: "owner/repo:disk-edited",
      name: "Disk Edited Skill",
      description: "Edited on disk",
      directory: "disk-edited",
      repoOwner: "owner",
      repoName: "repo",
      apps: {
        claude: true,
        codex: false,
        gemini: false,
        opencode: false,
        openclaw: false,
        hermes: false,
        pi: false,
      },
      installedAt: 1,
      updatedAt: 1,
    };
    m.installed = [repoSkill];
    m.updates = [
      { id: repoSkill.id, name: repoSkill.name, remoteHash: "remote-2" },
    ];
    m.syncStatus = {
      autoSync: false,
      installedApps: ["claude", "codex"],
      entries: [],
    };
    m.updateSkill.mockRejectedValueOnce(
      new Error(
        "SKILL_UPDATE_CONFIRM_REQUIRED: Skill 'owner/repo:disk-edited' has local modifications",
      ),
    );

    render(<UnifiedSkillsPanel />);

    await user.click(
      screen.getByRole("button", {
        name: /skillsPage\.rowUpdateAria|Update Disk Edited Skill/i,
      }),
    );

    await screen.findByText("new plugin text");
    expect(m.updateSkill).toHaveBeenCalledWith(repoSkill.id);
    expect(m.toastError).not.toHaveBeenCalled();
    expect(m.invalidateSync).toHaveBeenCalled();
    expect(m.previewUpdate).toHaveBeenCalledWith(repoSkill.id);
  });

  it("invalidates sync status after bulk toggle writes", async () => {
    const user = userEvent.setup();
    m.bulkToggle.mockResolvedValueOnce({
      succeeded: ["local:beta"],
      failed: [],
    });

    render(<UnifiedSkillsPanel />);

    const checkboxes = screen.getAllByRole("checkbox", {
      name: /skillsPage\.selectAria|Local Beta/i,
    });
    await user.click(checkboxes[1]);
    await waitForOverlayTransition();
    await user.click(
      screen.getByRole("button", {
        name: /skillsPage\.bulk\.enableTo|Enable in/i,
      }),
    );
    await user.click(await screen.findByRole("menuitem", { name: "Codex" }));

    await waitFor(() => expect(m.bulkToggle).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(m.invalidateSync).toHaveBeenCalledTimes(1));
  });

  it("blocks navigation and interaction while Storage sheet or AI overlay is open", async () => {
    const user = userEvent.setup();
    const onNavBlocked = vi.fn();
    const onInteractionBlocked = vi.fn();

    render(
      <UnifiedSkillsPanel
        onNavigationBlockedChange={onNavBlocked}
        onInteractionBlockedChange={onInteractionBlocked}
      />,
    );

    expect(onNavBlocked).toHaveBeenLastCalledWith(false);
    expect(onInteractionBlocked).toHaveBeenLastCalledWith(false);

    // Open AI Translate / Explain overlay
    await waitForOverlayTransition();
    const moreButtons = screen.getAllByRole("button", {
      name: /skillsPage\.rowMoreAria|More actions/i,
    });
    await user.click(moreButtons[1]);
    await user.click(
      await screen.findByRole("menuitem", { name: "AI Translate / Explain…" }),
    );
    await waitFor(() => expect(onNavBlocked).toHaveBeenLastCalledWith(true));
    expect(onInteractionBlocked).toHaveBeenLastCalledWith(true);

    // Close AI overlay
    await user.click(screen.getByRole("button", { name: "Close AI pane" }));
    await waitFor(() => expect(onNavBlocked).toHaveBeenLastCalledWith(false));
    expect(onInteractionBlocked).toHaveBeenLastCalledWith(false);

    // Open Storage sheet from header more menu
    await waitForOverlayTransition();
    await user.click(
      screen.getByRole("button", {
        name: /skills\.moreActions|More actions/i,
      }),
    );
    await user.click(
      await screen.findByRole("menuitem", {
        name: /skills\.storageSheet\.open|^Storage/i,
      }),
    );
    await waitFor(() => expect(onNavBlocked).toHaveBeenLastCalledWith(true));
    expect(onInteractionBlocked).toHaveBeenLastCalledWith(true);
  });

  it("surfaces warnings returned by auto-sync toggle via warning toast", async () => {
    const user = userEvent.setup();
    m.setAutoSync.mockResolvedValueOnce({
      autoSync: false,
      installedApps: ["claude", "codex"],
      entries: [],
      warnings: ["Codex target skipped"],
    });

    render(<UnifiedSkillsPanel />);

    await user.click(
      screen.getByRole("switch", {
        name: /Auto-sync skills to installed apps/i,
      }),
    );
    await waitFor(() => expect(m.setAutoSync).toHaveBeenCalledWith(false));
    expect(m.toastWarning).toHaveBeenCalledWith(
      expect.stringMatching(/warning/i),
      expect.objectContaining({ description: "Codex target skipped" }),
    );
  });

  it("includes plugin-supplied skills in column header enabled counts", () => {
    m.installed = [
      {
        ...pluginSkill,
        apps: {
          ...pluginSkill.apps,
          claude: false,
          codex: true,
        },
      },
    ];
    m.syncStatus = {
      autoSync: true,
      installedApps: ["claude", "codex"],
      entries: [
        {
          id: "plugin:alpha",
          pluginApps: ["claude"],
          pluginNames: ["ecc"],
          hidden: false,
          modified: false,
          localOverride: false,
          updateAvailable: false,
          excludedApps: [],
        },
      ],
    };

    render(<UnifiedSkillsPanel />);

    const claudeHeader = document.querySelector('[data-column="claude"]');
    const codexHeader = document.querySelector('[data-column="codex"]');
    expect(claudeHeader).toHaveTextContent("1");
    expect(codexHeader).toHaveTextContent("1");
  });
});
