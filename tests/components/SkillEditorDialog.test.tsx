import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { SkillEditorDialog } from "@/components/skills/SkillEditorDialog";
import type { SkillWorkspace } from "@/lib/api/skillEditor";

const mocks = vi.hoisted(() => ({
  getWorkspace: vi.fn(),
  readFile: vi.fn(),
  saveWorkspace: vi.fn(),
  runAi: vi.fn(),
  getAiSettings: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock("@/lib/api/skillEditor", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/skillEditor")>();
  return {
    ...actual,
    skillEditorApi: {
      ...actual.skillEditorApi,
      getWorkspace: mocks.getWorkspace,
      readFile: mocks.readFile,
      saveWorkspace: mocks.saveWorkspace,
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
      runAi: mocks.runAi,
      getAiSettings: mocks.getAiSettings,
    },
  };
});

vi.mock("sonner", () => ({
  toast: {
    success: mocks.toastSuccess,
    error: mocks.toastError,
    warning: vi.fn(),
    info: vi.fn(),
  },
}));

vi.mock("@/components/MarkdownEditor", () => ({
  default: ({
    value,
    onChange,
  }: {
    value: string;
    onChange?: (val: string) => void;
  }) => (
    <textarea
      aria-label="Markdown editor"
      value={value}
      onChange={(e) => onChange?.(e.target.value)}
    />
  ),
}));

const sampleWorkspace: SkillWorkspace = {
  id: "local:alpha",
  directory: "alpha",
  name: "Alpha",
  description: "Original desc",
  files: ["SKILL.md", "references/guide.md"],
  modified: true,
  plugin: false,
  localOverride: true,
  revision: "rev-12345678",
};

function renderWithQuery(ui: React.ReactElement) {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(<QueryClientProvider client={qc}>{ui}</QueryClientProvider>);
}

describe("SkillEditorDialog", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    await i18n.changeLanguage("en");
    mocks.getWorkspace.mockResolvedValue(sampleWorkspace);
    mocks.readFile.mockImplementation(async (_id: string, path: string) => {
      if (path === "SKILL.md") {
        return "---\nname: Alpha\ndescription: Original desc\nauthor: core\n---\n\n# Alpha\n\nBody\n";
      }
      if (path === "references/guide.md") {
        return "# Guide\n\nReference content\n";
      }
      return "";
    });
    mocks.saveWorkspace.mockResolvedValue({
      ...sampleWorkspace,
      name: "Alpha Updated",
      revision: "rev-next",
    });
    mocks.runAi.mockResolvedValue("Explained content");
    mocks.getAiSettings.mockResolvedValue({
      app: "claude",
      providerId: null,
      model: null,
    });
  });

  it("loads workspace, shows Local Override warning, preserves unowned frontmatter on save, and handles auxiliary file CRUD", async () => {
    const user = userEvent.setup();
    const onSaved = vi.fn();

    renderWithQuery(
      <SkillEditorDialog
        open
        skillId="local:alpha"
        app="claude"
        onSaved={onSaved}
        onClose={vi.fn()}
      />,
    );

    await screen.findByText(/Local Override active/i);
    expect(mocks.getWorkspace).toHaveBeenCalledWith("local:alpha");
    expect(mocks.readFile).toHaveBeenCalledWith("local:alpha", "SKILL.md");

    // Edit name via form field
    const nameInput = screen.getByLabelText("Name");
    await user.clear(nameInput);
    await user.type(nameInput, "Alpha Updated");

    // Create a new nested auxiliary file
    await user.click(screen.getByRole("button", { name: "Add file" }));
    const pathInput = screen.getByLabelText("New relative file path");
    await user.type(pathInput, "notes/tip.md");
    await user.click(screen.getByRole("button", { name: "Add" }));

    const mdEditor = screen.getByLabelText("Markdown editor");
    await user.type(mdEditor, "Helpful tip");

    // Switch back to references/guide.md and stage delete
    await user.click(
      screen.getByRole("button", { name: "Delete references/guide.md" }),
    );

    // Save changes with revision and staged writes/deletes
    await user.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() => expect(mocks.saveWorkspace).toHaveBeenCalledTimes(1));
    const req = mocks.saveWorkspace.mock.calls[0][0];
    expect(req.id).toBe("local:alpha");
    expect(req.revision).toBe("rev-12345678");
    expect(req.deletes).toEqual(["references/guide.md"]);
    const skillWrite = req.writes.find(
      (w: { path: string }) => w.path === "SKILL.md",
    );
    expect(skillWrite.content).toContain("name: Alpha Updated");
    expect(skillWrite.content).toContain("author: core");
    const newWrite = req.writes.find(
      (w: { path: string }) => w.path === "notes/tip.md",
    );
    expect(newWrite.content).toBe("Helpful tip");
    expect(onSaved).toHaveBeenCalledTimes(1);
  });

  it("preserves user edits when save fails and protects close with dirty confirmation", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    mocks.saveWorkspace.mockRejectedValueOnce(new Error("Revision mismatch"));

    renderWithQuery(
      <SkillEditorDialog
        open
        skillId="local:alpha"
        app="claude"
        onClose={onClose}
      />,
    );

    await screen.findByDisplayValue("Alpha");
    const nameInput = screen.getByLabelText("Name");
    await user.clear(nameInput);
    await user.type(nameInput, "Keep My Edit");

    await user.click(screen.getByRole("button", { name: "Save changes" }));

    await screen.findByText(/Save failed\. Your local edits are preserved/i);
    expect(screen.getByText("Revision mismatch")).toBeInTheDocument();
    expect(screen.getByLabelText("Name")).toHaveValue("Keep My Edit");

    // Attempt close while dirty -> asks confirmation
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await screen.findByText("Discard unsaved changes?");
    expect(onClose).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Discard" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("supports creating a new skill and opens side-by-side AI pane with real SKILL.md", async () => {
    const user = userEvent.setup();
    mocks.saveWorkspace.mockResolvedValueOnce({
      id: "local:my-helper",
      directory: "my-helper",
      name: "My Helper",
      description: "Does things",
      files: ["SKILL.md"],
      modified: true,
      plugin: false,
      localOverride: false,
      revision: "rev-1",
    });

    renderWithQuery(
      <SkillEditorDialog open skillId={null} app="claude" onClose={vi.fn()} />,
    );

    await user.type(screen.getByLabelText("Name"), "My Helper");
    expect(screen.getByLabelText("Directory")).toHaveValue("my-helper");
    await user.type(screen.getByLabelText("Description"), "Does things");

    // Open side-by-side AI pane and explicitly trigger Explain
    await user.click(
      screen.getByRole("button", { name: "AI Translate / Explain" }),
    );
    await user.click(screen.getByRole("button", { name: "AI Explain" }));

    await waitFor(() => expect(mocks.runAi).toHaveBeenCalledTimes(1));
    expect(mocks.runAi.mock.calls[0][0].markdown).toContain("name: My Helper");

    await user.click(screen.getByRole("button", { name: "Create Skill" }));
    await waitFor(() => expect(mocks.saveWorkspace).toHaveBeenCalledTimes(1));
    expect(mocks.saveWorkspace.mock.calls[0][0].id).toBeNull();
    expect(mocks.saveWorkspace.mock.calls[0][0].directory).toBe("my-helper");
  });
});
