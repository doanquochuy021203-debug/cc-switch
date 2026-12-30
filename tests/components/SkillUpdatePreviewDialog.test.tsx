import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { SkillUpdatePreviewDialog } from "@/components/skills/SkillUpdatePreviewDialog";

const mocks = vi.hoisted(() => ({
  previewUpdate: vi.fn(),
  confirmUpdate: vi.fn(),
  toastSuccess: vi.fn(),
}));

vi.mock("@/lib/api/skillEditor", () => ({
  skillEditorApi: {
    previewUpdate: mocks.previewUpdate,
    confirmUpdate: mocks.confirmUpdate,
  },
}));

vi.mock("sonner", () => ({
  toast: {
    success: mocks.toastSuccess,
    error: vi.fn(),
    warning: vi.fn(),
    info: vi.fn(),
  },
}));

function renderDialog(
  props: React.ComponentProps<typeof SkillUpdatePreviewDialog>,
) {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <SkillUpdatePreviewDialog {...props} />
    </QueryClientProvider>,
  );
}

describe("SkillUpdatePreviewDialog", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    await i18n.changeLanguage("en");
  });

  it("displays diff and affected files, then confirms with exact revisions", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    const onCompleted = vi.fn();

    mocks.previewUpdate.mockResolvedValueOnce({
      before: "# Alpha\nOld line\n",
      after: "# Alpha\nNew upstream line\n",
      files: ["SKILL.md", "references/api.md"],
      revision: "local-rev-aaa",
      sourceRevision: "src-rev-bbb",
    });
    mocks.confirmUpdate.mockResolvedValueOnce(undefined);

    renderDialog({
      open: true,
      queue: [
        {
          id: "owner/repo:alpha",
          name: "Alpha",
          localOverride: true,
          pluginNames: ["DemoPlugin"],
        },
      ],
      onClose,
      onCompleted,
    });

    await screen.findByText("Old line");
    expect(screen.getByText("New upstream line")).toBeInTheDocument();
    expect(screen.getByText("references/api.md")).toBeInTheDocument();
    expect(screen.getByText(/Local Override/i)).toBeInTheDocument();
    expect(screen.getByText(/DemoPlugin/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Confirm update" }));

    await waitFor(() =>
      expect(mocks.confirmUpdate).toHaveBeenCalledWith({
        id: "owner/repo:alpha",
        revision: "local-rev-aaa",
        sourceRevision: "src-rev-bbb",
      }),
    );
    expect(onCompleted).toHaveBeenCalledWith(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps dialog open and shows error when confirm fails", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();

    mocks.previewUpdate.mockResolvedValueOnce({
      before: "a",
      after: "b",
      files: ["SKILL.md"],
      revision: "r1",
      sourceRevision: "s1",
    });
    mocks.confirmUpdate.mockRejectedValueOnce(new Error("Upstream changed"));

    renderDialog({
      open: true,
      queue: [{ id: "id-1", name: "Skill 1", localOverride: true }],
      onClose,
    });

    await screen.findByText("b");
    await user.click(screen.getByRole("button", { name: "Confirm update" }));

    await screen.findByText("Upstream changed");
    expect(onClose).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "Reload preview" }),
    ).toBeInTheDocument();
  });
});
