import {
  render,
  renderHook,
  screen,
  waitFor,
  act,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { SubagentsPanel } from "@/components/skills/subagents/SubagentsPanel";
import { resetCatalogCache } from "@/components/catalog";
import {
  SKILL_SYNC_QUERY_KEY,
  useSetSkillHidden,
  type SkillSyncStatus,
} from "@/hooks/useSkillSync";
import { skillSyncApi } from "@/lib/api/skillSync";
import type { SubagentListResponse } from "@/lib/api/subagents";

const mocks = vi.hoisted(() => ({
  list: vi.fn(),
  read: vi.fn(),
  save: vi.fn(),
  delete: vi.fn(),
  sync: vi.fn(),
  lookup: vi.fn(),
  translate: vi.fn(),
  setNote: vi.fn(),
  runAi: vi.fn(),
  getAiSettings: vi.fn(),
  toastSuccess: vi.fn(),
  toastWarning: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock("@/lib/api/subagents", () => ({
  subagentsApi: {
    list: mocks.list,
    read: mocks.read,
    save: mocks.save,
    delete: mocks.delete,
    sync: mocks.sync,
  },
}));

vi.mock("@/lib/api/catalog", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/catalog")>();
  return {
    ...actual,
    isCatalogTauriRuntime: () => true,
    catalogApi: {
      ...actual.catalogApi,
      lookup: mocks.lookup,
      translate: mocks.translate,
      setNote: mocks.setNote,
      runAi: mocks.runAi,
      getAiSettings: mocks.getAiSettings,
    },
  };
});

vi.mock("sonner", () => ({
  toast: {
    success: mocks.toastSuccess,
    error: mocks.toastError,
    warning: mocks.toastWarning,
    info: vi.fn(),
  },
}));

vi.mock("@/components/MarkdownEditor", () => ({
  default: ({
    value,
    onChange,
    readOnly,
  }: {
    value: string;
    onChange?: (val: string) => void;
    readOnly?: boolean;
  }) => (
    <textarea
      aria-label="Markdown editor"
      value={value}
      readOnly={readOnly}
      onChange={(e) => onChange?.(e.target.value)}
    />
  ),
}));

const sampleResponse: SubagentListResponse = {
  warnings: ["Skipped unreadable plugin manifest"],
  targets: [
    { app: "claude", label: "Claude", native: true, installed: true },
    { app: "codex", label: "Codex", native: true, installed: true },
    { app: "gemini", label: "Gemini", native: false, installed: true },
  ],
  agents: [
    {
      id: "agent-alpha",
      name: "alpha-reviewer",
      description: "Reviews pull requests for defects",
      revision: "rev-alpha",
      pluginNames: ["review-plugin"],
      pluginApps: ["claude"],
      localOverride: true,
      deployments: [{ app: "codex", asSkill: false }],
    },
    {
      id: "agent-beta",
      name: "beta-writer",
      description: "Drafts technical documentation",
      revision: "rev-beta",
      pluginNames: [],
      pluginApps: [],
      localOverride: false,
      deployments: [],
    },
  ],
};

function renderPanel() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <SubagentsPanel active />
    </QueryClientProvider>,
  );
}

describe("SubagentsPanel", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    resetCatalogCache();
    await i18n.changeLanguage("en");
    mocks.list.mockResolvedValue(sampleResponse);
    mocks.read.mockResolvedValue(
      "---\nname: alpha-reviewer\ndescription: Reviews pull requests for defects\nowner: core\n---\n\n# Alpha\n",
    );
    mocks.save.mockImplementation(async (req) => ({
      id: req.id ?? "agent-new",
      name: req.id ? "alpha-updated" : "new-helper",
      description: "Saved description",
      revision: "rev-next",
      pluginNames: [],
      pluginApps: [],
      localOverride: false,
      deployments: [],
    }));
    mocks.delete.mockResolvedValue(undefined);
    mocks.sync.mockResolvedValue(undefined);
    mocks.lookup.mockResolvedValue([]);
    mocks.translate.mockResolvedValue([]);
    mocks.setNote.mockImplementation(
      async (key: string, note: string | null) => ({
        key,
        original: "Reviews pull requests for defects",
        translated: "Đánh giá pull request tìm lỗi",
        customViNote: note,
      }),
    );
    mocks.runAi.mockResolvedValue("AI explanation result");
    mocks.getAiSettings.mockResolvedValue({
      app: "claude",
      providerId: null,
      model: null,
    });
  });

  it("renders provenance badges, warnings, disabled plugin-native toggle, and handles native toggle + explicit asSkill export", async () => {
    const user = userEvent.setup();
    renderPanel();

    expect(await screen.findByText("alpha-reviewer")).toBeInTheDocument();
    expect(screen.getByText("review-plugin")).toBeInTheDocument();
    expect(screen.getByText("Native")).toBeInTheDocument();
    expect(screen.getByText("Local override")).toBeInTheDocument();
    expect(
      screen.getByText("Skipped unreadable plugin manifest"),
    ).toBeInTheDocument();

    // Native plugin-supplied cell must be disabled to prevent duplicate deployments
    const lockedSwitch = screen.getByRole("switch", {
      name: /alpha-reviewer in Claude Code \(plugin native, locked\)/i,
    });
    expect(lockedSwitch).toBeDisabled();
    expect(lockedSwitch).toHaveAttribute("aria-checked", "true");

    // Native non-plugin toggle calls sync with asSkill: false
    const codexSwitch = screen.getByRole("switch", {
      name: /Toggle alpha-reviewer in Codex/i,
    });
    await user.click(codexSwitch);
    await waitFor(() =>
      expect(mocks.sync).toHaveBeenCalledWith({
        id: "agent-alpha",
        app: "codex",
        enabled: false,
        asSkill: false,
      }),
    );

    // Non-native target requires explicit opt-in confirmation before exporting as Skill
    const exportBtn = screen.getByRole("button", {
      name: /Sync beta-writer as Skill to Gemini/i,
    });
    await user.click(exportBtn);
    expect(mocks.sync).toHaveBeenCalledTimes(1);
    expect(
      await screen.findByText(/does not support native sub-agents/i),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Sync as Skill" }));
    await waitFor(() =>
      expect(mocks.sync).toHaveBeenCalledWith({
        id: "agent-beta",
        app: "gemini",
        enabled: true,
        asSkill: true,
      }),
    );
  });

  it("supports vi translations, bilingual search, and pinning a custom note", async () => {
    const user = userEvent.setup();
    await i18n.changeLanguage("vi");
    mocks.lookup.mockResolvedValue([
      {
        key: "agent:agent-alpha",
        original: "Reviews pull requests for defects",
        translated: "Đánh giá pull request tìm lỗi",
        customViNote: null,
      },
    ]);

    renderPanel();
    expect(await screen.findByText("alpha-reviewer")).toBeInTheDocument();
    expect(
      await screen.findByText("Đánh giá pull request tìm lỗi"),
    ).toBeInTheDocument();

    // Bilingual search matches Vietnamese note/translation cache
    const searchInput = screen.getByRole("textbox", {
      name: /Tìm kiếm sub-agent/i,
    });
    await user.type(searchInput, "tìm lỗi");
    expect(screen.getByText("alpha-reviewer")).toBeInTheDocument();
    expect(screen.queryByText("beta-writer")).not.toBeInTheDocument();

    // Open note editor and save pinned note
    await user.click(
      screen.getByRole("button", {
        name: /Thêm ghi chú Tiếng Việt riêng cho alpha-reviewer/i,
      }),
    );
    const noteBox = await screen.findByRole("textbox", {
      name: /Mô tả \/ ghi chú ghim/i,
    });
    await user.type(noteBox, "Ghi chú riêng");
    await user.click(screen.getByRole("button", { name: /Lưu & khoá/i }));

    await waitFor(() =>
      expect(mocks.setNote).toHaveBeenCalledWith(
        "agent:agent-alpha",
        "Ghi chú riêng",
      ),
    );
  });

  it("creates, edits with dirty-state guard, retains input on save error, invokes AI explicitly, and deletes with confirmation", async () => {
    const user = userEvent.setup();
    renderPanel();

    expect(await screen.findByText("alpha-reviewer")).toBeInTheDocument();

    // Open editor for create
    await user.click(screen.getByRole("button", { name: "New sub-agent" }));
    const nameInput = await screen.findByLabelText("Name");
    await user.type(nameInput, "new-helper");
    await user.click(screen.getByRole("button", { name: "Create" }));

    await waitFor(() =>
      expect(mocks.save).toHaveBeenCalledWith(
        expect.objectContaining({
          id: null,
          revision: null,
          markdown: expect.stringContaining("name: new-helper"),
        }),
      ),
    );

    // Open edit dialog, verify save error retains input, invoke AI explicitly, and discard guard
    mocks.save.mockRejectedValueOnce(new Error("Revision conflict"));
    await user.click(
      screen.getByRole("button", { name: "Edit alpha-reviewer" }),
    );
    const mdEditor = await screen.findByLabelText("Markdown editor");
    expect(mdEditor).toHaveValue(
      "---\nname: alpha-reviewer\ndescription: Reviews pull requests for defects\nowner: core\n---\n\n# Alpha\n",
    );

    await user.clear(await screen.findByLabelText("Description"));
    await user.type(
      screen.getByLabelText("Description"),
      "Updated description",
    );
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByText("Revision conflict")).toBeInTheDocument();
    expect(screen.getByLabelText("Description")).toHaveValue(
      "Updated description",
    );

    // AI explain is explicit only
    expect(mocks.runAi).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "AI Explain" }));
    await waitFor(() =>
      expect(mocks.runAi).toHaveBeenCalledWith(
        expect.objectContaining({
          action: "explain",
          app: "claude",
        }),
      ),
    );
    expect(
      await screen.findByText("AI explanation result"),
    ).toBeInTheDocument();

    // Closing dirty editor opens discard confirm
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(
      await screen.findByText("Discard unsaved changes?"),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Discard changes" }));

    // Delete with confirmation
    await user.click(
      screen.getByRole("button", { name: "Delete beta-writer" }),
    );
    expect(
      await screen.findByText(/Delete sub-agent "beta-writer"\?/i),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() =>
      expect(mocks.delete).toHaveBeenCalledWith("agent-beta", "rev-beta"),
    );
  });

  it("shows recoverable error state and retries loading", async () => {
    const user = userEvent.setup();
    mocks.list.mockRejectedValueOnce(new Error("IPC offline"));
    renderPanel();

    expect(
      await screen.findByText("Could not load sub-agents"),
    ).toBeInTheDocument();
    expect(screen.getByText("IPC offline")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("alpha-reviewer")).toBeInTheDocument();
  });

  it("blocks interaction for export confirmation and AI overlays, surfaces save syncWarnings, and invalidates installed skills", async () => {
    const user = userEvent.setup();
    const onBlocked = vi.fn();
    const qc = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    render(
      <QueryClientProvider client={qc}>
        <SubagentsPanel active onInteractionBlockedChange={onBlocked} />
      </QueryClientProvider>,
    );

    expect(await screen.findByText("alpha-reviewer")).toBeInTheDocument();
    expect(onBlocked).toHaveBeenLastCalledWith(false);

    // Export confirmation overlay triggers blocking
    await user.click(
      screen.getByRole("button", {
        name: /Sync beta-writer as Skill to Gemini/i,
      }),
    );
    await waitFor(() => expect(onBlocked).toHaveBeenLastCalledWith(true));
    await user.click(screen.getByRole("button", { name: "Sync as Skill" }));
    await waitFor(() => {
      expect(invalidateSpy).toHaveBeenCalledWith({
        queryKey: ["skills", "installed"],
      });
      expect(invalidateSpy).toHaveBeenCalledWith({
        queryKey: SKILL_SYNC_QUERY_KEY,
      });
    });
    await waitFor(() => expect(onBlocked).toHaveBeenLastCalledWith(false));

    // AI overlay triggers blocking
    await user.click(
      screen.getByRole("button", { name: "Open AI pane for alpha-reviewer" }),
    );
    await waitFor(() => expect(onBlocked).toHaveBeenLastCalledWith(true));
    await user.click(screen.getByRole("button", { name: "Close AI pane" }));
    await waitFor(() => expect(onBlocked).toHaveBeenLastCalledWith(false));

    // Save with top-level syncWarnings closes as saved, surfaces toast + dismissible banner, and strips syncWarnings from cache
    invalidateSpy.mockClear();
    mocks.save.mockResolvedValueOnce({
      ...sampleResponse.agents[0],
      description: "Saved with warning",
      revision: "rev-warn",
      syncWarnings: ["Gemini skill mirror failed"],
    });
    await user.click(
      screen.getByRole("button", { name: "Edit alpha-reviewer" }),
    );
    await user.clear(await screen.findByLabelText("Description"));
    await user.type(screen.getByLabelText("Description"), "Saved with warning");
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(
      await screen.findByText(/saved with 1 sync warning/i),
    ).toBeInTheDocument();
    expect(screen.getByText("Gemini skill mirror failed")).toBeInTheDocument();
    expect(mocks.toastWarning).toHaveBeenCalled();
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["skills", "installed"],
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: SKILL_SYNC_QUERY_KEY,
    });
    const cached = qc.getQueryData<SubagentListResponse>(["subagents", "list"]);
    expect(
      (
        cached?.agents.find((a) => a.id === "agent-alpha") as {
          syncWarnings?: string[];
        }
      )?.syncWarnings,
    ).toBeUndefined();

    // Delete invalidates installed skills and sync status
    invalidateSpy.mockClear();
    await user.click(
      screen.getByRole("button", { name: "Delete beta-writer" }),
    );
    await user.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => {
      expect(invalidateSpy).toHaveBeenCalledWith({
        queryKey: ["skills", "installed"],
      });
      expect(invalidateSpy).toHaveBeenCalledWith({
        queryKey: SKILL_SYNC_QUERY_KEY,
      });
    });
  });

  it("includes modified: false in optimistic SkillSyncEntry created by useSetSkillHidden", async () => {
    const setHiddenSpy = vi
      .spyOn(skillSyncApi, "setHidden")
      .mockResolvedValueOnce(undefined);
    const qc = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    qc.setQueryData<SkillSyncStatus>(SKILL_SYNC_QUERY_KEY, {
      autoSync: true,
      installedApps: ["claude"],
      entries: [],
    });

    const { result } = renderHook(() => useSetSkillHidden(), {
      wrapper: ({ children }) => (
        <QueryClientProvider client={qc}>{children}</QueryClientProvider>
      ),
    });

    await act(async () => {
      await result.current.mutateAsync({ id: "skill-1", hidden: true });
    });

    expect(setHiddenSpy).toHaveBeenCalledWith("skill-1", true);
    const status = qc.getQueryData<SkillSyncStatus>(SKILL_SYNC_QUERY_KEY);
    expect(status?.entries[0]).toEqual({
      id: "skill-1",
      pluginApps: [],
      pluginNames: [],
      hidden: true,
      modified: false,
      localOverride: false,
      updateAvailable: false,
      excludedApps: [],
    });
    setHiddenSpy.mockRestore();
  });

  it("passes explicit responsive width to V7Dialog based on AI pane state", async () => {
    const user = userEvent.setup();
    renderPanel();

    expect(await screen.findByText("alpha-reviewer")).toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: "Edit alpha-reviewer" }),
    );

    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveStyle({ maxWidth: "1240px" });
    expect(dialog.className).toContain("w-[96vw]");
    expect(dialog.className).not.toContain("max-w-none");

    await user.click(screen.getByRole("button", { name: "AI pane" }));
    expect(dialog).toHaveStyle({ maxWidth: "980px" });
  });
});
