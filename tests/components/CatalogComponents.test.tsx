import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  CatalogAiPane,
  CatalogAiSettingsCard,
  CatalogDescription,
} from "@/components/catalog";
import { catalogApi } from "@/lib/api/catalog";
import { providersApi } from "@/lib/api/providers";

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    warning: vi.fn(),
    info: vi.fn(),
  },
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

vi.mock("@/lib/api/providers", () => ({
  providersApi: {
    getAll: vi.fn(),
    getCurrent: vi.fn(),
  },
}));

const getAiSettingsMock = vi.mocked(catalogApi.getAiSettings);
const setAiSettingsMock = vi.mocked(catalogApi.setAiSettings);
const runAiMock = vi.mocked(catalogApi.runAi);
const getAllProvidersMock = vi.mocked(providersApi.getAll);
const getCurrentProviderMock = vi.mocked(providersApi.getCurrent);

describe("CatalogDescription & CatalogNoteEditor", () => {
  it("shows Vietnamese translation, suppresses duplicate native title, retains original in data-original, and supports pin/unlock", async () => {
    const onSaveNote = vi.fn().mockResolvedValue({});
    const { rerender } = render(
      <CatalogDescription
        catalogKey="skill:demo"
        itemLabel="demo-skill"
        entry={{
          key: "skill:demo",
          original: "Generate release notes",
          translated: "Tạo ghi chú phát hành",
          customViNote: null,
        }}
        fallbackDescription="Generate release notes"
        isVi
        onSaveNote={onSaveNote}
      />,
    );

    const text = screen.getByText("Tạo ghi chú phát hành");
    expect(text).not.toHaveAttribute("title");
    expect(text).toHaveAttribute("data-original", "Generate release notes");

    await userEvent.click(
      screen.getByRole("button", {
        name: /custom Vietnamese note for demo-skill/i,
      }),
    );
    const textarea = await screen.findByRole("textbox");
    await userEvent.type(textarea, "Ghi chú riêng");
    await userEvent.click(screen.getByRole("button", { name: /save & lock/i }));

    await waitFor(() => {
      expect(onSaveNote).toHaveBeenCalledWith("skill:demo", "Ghi chú riêng");
    });

    // Re-render as pinned and unlock
    rerender(
      <CatalogDescription
        catalogKey="skill:demo"
        itemLabel="demo-skill"
        entry={{
          key: "skill:demo",
          original: "Generate release notes",
          translated: "Tạo ghi chú phát hành",
          customViNote: "Ghi chú riêng",
        }}
        fallbackDescription="Generate release notes"
        isVi
        onSaveNote={onSaveNote}
      />,
    );

    const pinnedText = screen.getByText("Ghi chú riêng");
    expect(pinnedText).not.toHaveAttribute("title");
    expect(pinnedText).toHaveAttribute(
      "data-original",
      "Generate release notes",
    );
    await userEvent.click(
      screen.getByRole("button", {
        name: /edit pinned Vietnamese note for demo-skill/i,
      }),
    );
    await userEvent.click(
      await screen.findByRole("button", { name: /unlock/i }),
    );
    await waitFor(() => {
      expect(onSaveNote).toHaveBeenCalledWith("skill:demo", null);
    });
  });

  it("shows retry button on translation error", async () => {
    const onRetry = vi.fn();
    render(
      <CatalogDescription
        catalogKey="repo:a/b/c"
        itemLabel="my-skill"
        fallbackDescription="Original text"
        isVi
        error="Network error"
        onSaveNote={vi.fn()}
        onRetry={onRetry}
      />,
    );

    await userEvent.click(
      screen.getByRole("button", { name: /retry translation for my-skill/i }),
    );
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("shows manual translate button only when untranslated and unpinned, and hides after translation or pin", async () => {
    const onTranslate = vi.fn();
    const { rerender } = render(
      <CatalogDescription
        catalogKey="skill:raw"
        itemLabel="raw-skill"
        fallbackDescription="Helps inspect logs"
        isVi
        onSaveNote={vi.fn()}
        onTranslate={onTranslate}
      />,
    );

    const btn = screen.getByRole("button", {
      name: /translate description for raw-skill/i,
    });
    await userEvent.click(btn);
    expect(onTranslate).toHaveBeenCalledTimes(1);

    rerender(
      <CatalogDescription
        catalogKey="skill:raw"
        itemLabel="raw-skill"
        entry={{
          key: "skill:raw",
          original: "Helps inspect logs",
          translated: "Hỗ trợ kiểm tra nhật ký",
          customViNote: null,
        }}
        fallbackDescription="Helps inspect logs"
        isVi
        onSaveNote={vi.fn()}
        onTranslate={onTranslate}
      />,
    );
    expect(
      screen.queryByRole("button", {
        name: /translate description for raw-skill/i,
      }),
    ).not.toBeInTheDocument();

    rerender(
      <CatalogDescription
        catalogKey="skill:raw"
        itemLabel="raw-skill"
        entry={{
          key: "skill:raw",
          original: "Helps inspect logs",
          translated: null,
          customViNote: "Ghi chú cá nhân",
        }}
        fallbackDescription="Helps inspect logs"
        isVi
        onSaveNote={vi.fn()}
        onTranslate={onTranslate}
      />,
    );
    expect(
      screen.queryByRole("button", {
        name: /translate description for raw-skill/i,
      }),
    ).not.toBeInTheDocument();
  });

  it("renders original English hover tooltip as a rounded rectangle instead of a pill", async () => {
    render(
      <CatalogDescription
        catalogKey="skill:tip"
        itemLabel="tip-skill"
        entry={{
          key: "skill:tip",
          original:
            "Design and optimize AI agent action spaces, tool definitions, and observation formatting for higher completion rates.",
          translated: "Thiết kế và tối ưu không gian hành động cho AI agent.",
          customViNote: null,
        }}
        fallbackDescription="Design and optimize AI agent action spaces, tool definitions, and observation formatting for higher completion rates."
        isVi
        onSaveNote={vi.fn()}
      />,
    );

    await userEvent.hover(
      screen.getByText("Thiết kế và tối ưu không gian hành động cho AI agent."),
    );

    const tooltip = await screen.findByRole("tooltip");
    const content = tooltip.closest('[class*="rounded-md"]');
    expect(content).toBeInTheDocument();
    expect(content?.className).not.toContain("rounded-full");
  });
});

describe("CatalogAiPane", () => {
  beforeEach(() => {
    getAiSettingsMock.mockReset().mockResolvedValue({
      app: null,
      providerId: null,
      model: null,
    });
    runAiMock.mockReset();
  });

  it("never triggers AI automatically and sends markdown only on explicit click", async () => {
    runAiMock.mockResolvedValueOnce("## Tóm tắt\n\nNội dung đã dịch.");

    render(
      <CatalogAiPane
        variant="panel"
        open
        title="commit-helper"
        markdown={"# Commit Helper\n\nWrites commits."}
        app="claude"
        settingsEnabled={false}
      />,
    );

    expect(runAiMock).not.toHaveBeenCalled();

    await userEvent.click(
      screen.getByRole("button", { name: /translate markdown/i }),
    );
    await waitFor(() => {
      expect(runAiMock).toHaveBeenCalledWith({
        markdown: "# Commit Helper\n\nWrites commits.",
        action: "translate",
        app: "claude",
      });
    });
    expect(await screen.findByText("Nội dung đã dịch.")).toBeInTheDocument();
  });

  it("renders error fallback and retries the failed action on click", async () => {
    runAiMock
      .mockRejectedValueOnce(new Error("Upstream timeout"))
      .mockResolvedValueOnce("Explained successfully.");

    render(
      <CatalogAiPane
        variant="panel"
        open
        title="pr-reviewer"
        markdown="# PR Reviewer"
        app="codex"
        settingsEnabled={false}
      />,
    );

    await userEvent.click(screen.getByRole("button", { name: /ai explain/i }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Upstream timeout",
    );

    await userEvent.click(screen.getByRole("button", { name: /retry/i }));
    await waitFor(() => {
      expect(runAiMock).toHaveBeenCalledTimes(2);
    });
    expect(
      await screen.findByText("Explained successfully."),
    ).toBeInTheDocument();
  });

  it("displays the configured settings app in header badge even when providerId is null", async () => {
    getAiSettingsMock.mockResolvedValueOnce({
      app: "codex",
      providerId: null,
      model: null,
    });

    render(
      <CatalogAiPane
        variant="panel"
        open
        title="accessibility"
        markdown="# Accessibility"
        app="claude"
        settingsEnabled
      />,
    );

    expect(
      await screen.findByText(/Active default \(Codex\)|Mặc định \(Codex\)/i),
    ).toBeInTheDocument();
  });

  it("displays CLI mode badge for Antigravity when mode is cli", async () => {
    getAiSettingsMock.mockResolvedValueOnce({
      app: "agy",
      providerId: null,
      model: "gemini-4-carbon-low",
      mode: "cli",
    });

    render(
      <CatalogAiPane
        variant="panel"
        open
        title="Spreadsheets"
        markdown="# Spreadsheets"
        app="claude"
        settingsEnabled
      />,
    );

    expect(
      await screen.findByText("Antigravity · CLI / gemini-4-carbon-low"),
    ).toBeInTheDocument();
  });
});

describe("CatalogAiSettingsCard", () => {
  beforeEach(() => {
    getAiSettingsMock.mockReset().mockResolvedValue({
      app: "claude",
      providerId: "prov-fast",
      model: "claude-3-5-haiku-latest",
    });
    setAiSettingsMock.mockReset().mockResolvedValue(undefined);
    getAllProvidersMock.mockReset().mockResolvedValue({
      "prov-fast": {
        id: "prov-fast",
        name: "Fast Provider",
        settingsConfig: {},
      },
      "prov-main": {
        id: "prov-main",
        name: "Main Provider",
        settingsConfig: {},
      },
    });
    getCurrentProviderMock.mockReset().mockResolvedValue("prov-main");
  });

  it("loads pinned settings, updates model override, saves, and resets to active default", async () => {
    const onSaved = vi.fn();
    render(<CatalogAiSettingsCard enabled onSaved={onSaved} />);

    const modelInput = await screen.findByRole("textbox", {
      name: /model override/i,
    });
    expect(modelInput).toHaveValue("claude-3-5-haiku-latest");
    await waitFor(() => {
      expect(getAllProvidersMock).toHaveBeenCalledWith("claude");
    });

    await userEvent.clear(modelInput);
    await userEvent.type(modelInput, "gemini-2.0-flash");
    await userEvent.click(screen.getByRole("button", { name: /^save$/i }));

    await waitFor(() => {
      expect(setAiSettingsMock).toHaveBeenCalledWith({
        app: "claude",
        providerId: "prov-fast",
        model: "gemini-2.0-flash",
        mode: null,
      });
    });
    expect(onSaved).toHaveBeenCalledWith({
      app: "claude",
      providerId: "prov-fast",
      model: "gemini-2.0-flash",
      mode: null,
    });

    await userEvent.click(
      screen.getByRole("button", { name: /use active default/i }),
    );
    await userEvent.click(screen.getByRole("button", { name: /^save$/i }));
    await waitFor(() => {
      expect(setAiSettingsMock).toHaveBeenLastCalledWith({
        app: null,
        providerId: null,
        model: null,
        mode: null,
      });
    });
  });

  it("allows selecting and saving CLI execution mode", async () => {
    const originalScrollIntoView = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = vi.fn();
    try {
      getAiSettingsMock.mockResolvedValueOnce({
        app: "agy",
        providerId: null,
        model: null,
        mode: null,
      });
      render(<CatalogAiSettingsCard enabled />);

      const modeTrigger = await screen.findByRole("combobox", {
        name: /execution mode|phương thức gọi ai/i,
      });
      await userEvent.click(modeTrigger);
      await userEvent.click(
        await screen.findByRole("option", { name: /cli \(agy/i }),
      );
      await userEvent.click(screen.getByRole("button", { name: /^save$/i }));

      await waitFor(() => {
        expect(setAiSettingsMock).toHaveBeenCalledWith({
          app: "agy",
          providerId: null,
          model: null,
          mode: "cli",
        });
      });
    } finally {
      Element.prototype.scrollIntoView = originalScrollIntoView;
    }
  });
});
