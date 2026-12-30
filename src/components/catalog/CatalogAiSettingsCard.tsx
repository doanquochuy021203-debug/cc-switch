import { useCallback, useEffect, useState } from "react";
import { Loader2, RotateCcw, Save } from "lucide-react";
import { toast } from "@/lib/toast";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  SettingsBlock,
  SettingsCard,
  SettingsRow,
} from "@/components/settings/SettingsLayout";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { APP_IDS } from "@/config/appSpecs";
import {
  catalogApi,
  isCatalogTauriRuntime,
  type CatalogAiMode,
  type CatalogAiSettings,
} from "@/lib/api/catalog";
import { providersApi } from "@/lib/api/providers";
import type { AppId } from "@/lib/api/types";
import type { Provider } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useCatalogText } from "./catalogText";

const ACTIVE_DEFAULT_VALUE = "__active_default__";
const AUTO_MODE_VALUE = "__auto__";

export interface CatalogAiSettingsCardProps {
  /** Override whether settings load automatically via IPC. Defaults to `isTauri()`. */
  enabled?: boolean;
  /** Compact mode when embedded inside the AI side pane rather than SettingsPage. */
  compact?: boolean;
  /** Optional callback fired after settings are saved successfully. */
  onSaved?: (settings: CatalogAiSettings) => void;
  className?: string;
}

const EMPTY_SETTINGS: CatalogAiSettings = {
  app: null,
  providerId: null,
  model: null,
  mode: null,
};

/**
 * Accessible provider and model pin settings for explicit AI catalog actions
 * (`catalog_ai_settings` / `catalog_set_ai_settings`). Never reads or exposes
 * API keys or credentials.
 */
export function CatalogAiSettingsCard({
  enabled,
  compact = false,
  onSaved,
  className,
}: CatalogAiSettingsCardProps) {
  const { ct } = useCatalogText();
  const ipcEnabled = enabled ?? isCatalogTauriRuntime();

  const [saved, setSaved] = useState<CatalogAiSettings>(EMPTY_SETTINGS);
  const [draft, setDraft] = useState<CatalogAiSettings>(EMPTY_SETTINGS);
  const [loading, setLoading] = useState(ipcEnabled);
  const [saving, setSaving] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);

  const [providers, setProviders] = useState<Provider[]>([]);
  const [currentProviderId, setCurrentProviderId] = useState<string | null>(
    null,
  );
  const [loadingProviders, setLoadingProviders] = useState(false);

  const loadSettings = useCallback(async () => {
    if (!ipcEnabled) {
      setLoading(false);
      return;
    }
    setLoading(true);
    setLoadError(null);
    try {
      const result = await catalogApi.getAiSettings();
      const normalized: CatalogAiSettings = {
        app: result?.app ?? null,
        providerId: result?.providerId ?? null,
        model: result?.model ?? null,
        mode:
          result?.mode === "cli" || result?.mode === "api" ? result.mode : null,
      };
      setSaved(normalized);
      setDraft(normalized);
    } catch (error) {
      setLoadError(extractErrorMessage(error) || String(error));
    } finally {
      setLoading(false);
    }
  }, [ipcEnabled]);

  useEffect(() => {
    void loadSettings();
  }, [loadSettings]);

  // Load non-secret provider names/ids when a specific app is chosen
  useEffect(() => {
    const appId = draft.app;
    if (!ipcEnabled || !appId || !APP_IDS.includes(appId as AppId)) {
      setProviders([]);
      setCurrentProviderId(null);
      setLoadingProviders(false);
      return;
    }

    let cancelled = false;
    setLoadingProviders(true);
    Promise.all([
      providersApi.getAll(appId as AppId),
      providersApi.getCurrent(appId as AppId).catch(() => ""),
    ])
      .then(([providerMap, currentId]) => {
        if (cancelled) return;
        const list = Object.values(providerMap ?? {}).sort(
          (a, b) => (a.sortIndex ?? 0) - (b.sortIndex ?? 0),
        );
        setProviders(list);
        setCurrentProviderId(currentId || null);
      })
      .catch(() => {
        if (cancelled) return;
        setProviders([]);
        setCurrentProviderId(null);
      })
      .finally(() => {
        if (!cancelled) setLoadingProviders(false);
      });

    return () => {
      cancelled = true;
    };
  }, [ipcEnabled, draft.app]);

  const dirty =
    (draft.app ?? null) !== (saved.app ?? null) ||
    (draft.providerId ?? null) !== (saved.providerId ?? null) ||
    (draft.model?.trim() || null) !== (saved.model?.trim() || null) ||
    (draft.mode ?? null) !== (saved.mode ?? null);

  const handleSave = async () => {
    if (saving) return;
    const payload: CatalogAiSettings = {
      app: draft.app?.trim() || null,
      providerId: draft.providerId?.trim() || null,
      model: draft.model?.trim() || null,
      mode: draft.mode === "cli" || draft.mode === "api" ? draft.mode : null,
    };
    setSaving(true);
    setSaveError(null);
    try {
      await catalogApi.setAiSettings(payload);
      setSaved(payload);
      setDraft(payload);
      onSaved?.(payload);
      toast.success(
        ct(
          "catalog.aiSettings.saved",
          "AI translation settings saved",
          "Đã lưu cài đặt AI dịch & giải thích",
        ),
        { closeButton: true },
      );
    } catch (error) {
      const message = extractErrorMessage(error) || String(error);
      setSaveError(message);
      toast.error(
        ct(
          "catalog.aiSettings.saveFailed",
          "Failed to save AI translation settings",
          "Lưu cài đặt AI thất bại",
        ),
        { description: message },
      );
    } finally {
      setSaving(false);
    }
  };

  const handleResetDefault = () => {
    setDraft(EMPTY_SETTINGS);
    setSaveError(null);
  };

  const currentProvider = providers.find((p) => p.id === currentProviderId);
  const pinnedMissing =
    Boolean(draft.providerId) &&
    !loadingProviders &&
    draft.app !== null &&
    !providers.some((p) => p.id === draft.providerId);

  const appLabel = (app: string) => APP_DISPLAY_NAME[app as AppId] ?? app;

  const activeDefaultLabel = ct(
    "catalog.aiSettings.activeDefault",
    "Active default",
    "Mặc định đang hoạt động",
  );

  const content = (
    <SettingsCard>
      {loading ? (
        <div className="flex items-center gap-2 px-4 py-3 text-body text-fg-2">
          <Loader2 className="h-4 w-4 animate-spin" />
          {ct(
            "catalog.aiSettings.loading",
            "Loading settings…",
            "Đang tải cài đặt…",
          )}
        </div>
      ) : loadError ? (
        <div className="flex flex-wrap items-center justify-between gap-2 px-4 py-3">
          <p role="alert" className="m-0 text-caption text-danger-text">
            {ct(
              "catalog.aiSettings.loadFailed",
              `Could not load AI settings: ${loadError}`,
              `Không tải được cài đặt AI: ${loadError}`,
              { error: loadError },
            )}
          </p>
          <Button
            type="button"
            variant="neutral"
            size="compact"
            onClick={() => void loadSettings()}
          >
            {ct("catalog.aiSettings.retry", "Retry", "Thử lại")}
          </Button>
        </div>
      ) : (
        <>
          <SettingsRow
            label={ct(
              "catalog.aiSettings.appLabel",
              "Provider app",
              "Ứng dụng nguồn Provider",
            )}
            help={{
              title: ct(
                "catalog.aiSettings.appLabel",
                "Provider app",
                "Ứng dụng nguồn Provider",
              ),
              body: ct(
                "catalog.aiSettings.appHelp",
                "Leave on Active default to use the current app's active provider when translating or explaining Markdown.",
                "Để ở Mặc định đang hoạt động để dùng Provider hiện tại của ứng dụng khi dịch hoặc giải thích Markdown.",
              ),
            }}
            control={
              <Select
                value={draft.app ?? ACTIVE_DEFAULT_VALUE}
                disabled={saving}
                onValueChange={(value) => {
                  const nextApp = value === ACTIVE_DEFAULT_VALUE ? null : value;
                  setDraft((prev) => ({
                    ...prev,
                    app: nextApp,
                    providerId: null,
                  }));
                  setSaveError(null);
                }}
              >
                <SelectTrigger
                  className="w-[200px]"
                  aria-label={ct(
                    "catalog.aiSettings.appAria",
                    "AI translation provider app",
                    "Ứng dụng nguồn Provider cho dịch AI",
                  )}
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={ACTIVE_DEFAULT_VALUE}>
                    {activeDefaultLabel}
                  </SelectItem>
                  {APP_IDS.map((app) => (
                    <SelectItem key={app} value={app}>
                      {appLabel(app)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            }
          />

          <SettingsRow
            label={ct(
              "catalog.aiSettings.modeLabel",
              "Execution mode",
              "Phương thức gọi AI",
            )}
            help={{
              title: ct(
                "catalog.aiSettings.modeLabel",
                "Execution mode",
                "Phương thức gọi AI",
              ),
              body: ct(
                "catalog.aiSettings.modeHelp",
                "Auto prefers CLI for Antigravity/OAuth logins and uses API keys when configured. CLI runs agy, claude, or codex directly without needing an API key.",
                "Tự động ưu tiên gọi CLI cho Antigravity / tài khoản OAuth và dùng API Key nếu có. Chọn CLI để gọi trực tiếp agy / claude / codex.",
              ),
            }}
            control={
              <Select
                value={draft.mode ?? AUTO_MODE_VALUE}
                disabled={saving}
                onValueChange={(value) => {
                  const nextMode: CatalogAiMode | null =
                    value === "cli" || value === "api" ? value : null;
                  setDraft((prev) => ({
                    ...prev,
                    mode: nextMode,
                  }));
                  setSaveError(null);
                }}
              >
                <SelectTrigger
                  className="w-[200px]"
                  aria-label={ct(
                    "catalog.aiSettings.modeAria",
                    "AI execution mode",
                    "Phương thức gọi AI",
                  )}
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={AUTO_MODE_VALUE}>
                    {ct(
                      "catalog.aiSettings.modeAuto",
                      "Auto (Prefer CLI)",
                      "Tự động (Ưu tiên CLI)",
                    )}
                  </SelectItem>
                  <SelectItem value="cli">
                    {ct(
                      "catalog.aiSettings.modeCli",
                      "CLI (agy / claude / codex)",
                      "CLI (agy / claude / codex)",
                    )}
                  </SelectItem>
                  <SelectItem value="api">
                    {ct(
                      "catalog.aiSettings.modeApi",
                      "Direct API (API Key)",
                      "API trực tiếp (API Key)",
                    )}
                  </SelectItem>
                </SelectContent>
              </Select>
            }
          />

          <SettingsRow
            label={ct(
              "catalog.aiSettings.providerLabel",
              "Pinned provider",
              "Provider được ghim",
            )}
            description={
              draft.mode === "cli"
                ? ct(
                    "catalog.aiSettings.cliProviderHint",
                    "CLI mode uses your signed-in CLI directly.",
                    "Chế độ CLI dùng trực tiếp phiên đăng nhập CLI.",
                  )
                : draft.app && currentProvider
                  ? ct(
                      "catalog.aiSettings.currentProviderHint",
                      `Current active: ${currentProvider.name}`,
                      `Đang hoạt động: ${currentProvider.name}`,
                      { name: currentProvider.name },
                    )
                  : undefined
            }
            control={
              <Select
                value={draft.providerId ?? ACTIVE_DEFAULT_VALUE}
                disabled={
                  saving ||
                  draft.mode === "cli" ||
                  !draft.app ||
                  loadingProviders
                }
                onValueChange={(value) => {
                  setDraft((prev) => ({
                    ...prev,
                    providerId: value === ACTIVE_DEFAULT_VALUE ? null : value,
                  }));
                  setSaveError(null);
                }}
              >
                <SelectTrigger
                  className="w-[200px]"
                  aria-label={ct(
                    "catalog.aiSettings.providerAria",
                    "Pinned AI provider",
                    "Provider AI được ghim",
                  )}
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={ACTIVE_DEFAULT_VALUE}>
                    {currentProvider
                      ? `${activeDefaultLabel} (${currentProvider.name})`
                      : activeDefaultLabel}
                  </SelectItem>
                  {providers.map((provider) => (
                    <SelectItem key={provider.id} value={provider.id}>
                      {provider.name}
                    </SelectItem>
                  ))}
                  {pinnedMissing && draft.providerId && (
                    <SelectItem value={draft.providerId}>
                      {draft.providerId}
                    </SelectItem>
                  )}
                </SelectContent>
              </Select>
            }
          />

          <SettingsRow
            label={ct(
              "catalog.aiSettings.modelLabel",
              "Model override",
              "Ghi đè Model",
            )}
            help={{
              title: ct(
                "catalog.aiSettings.modelLabel",
                "Model override",
                "Ghi đè Model",
              ),
              body: ct(
                "catalog.aiSettings.modelHelp",
                "Optional fast/lightweight model ID (e.g. gemini-4-carbon-low, gemini-2.0-flash, or claude-3-5-haiku-latest). Leave empty to use the provider/CLI default.",
                "Tuỳ chọn mã model nhẹ/nhanh (ví dụ gemini-4-carbon-low, gemini-2.0-flash hoặc claude-3-5-haiku-latest). Để trống để dùng model mặc định.",
              ),
            }}
            control={
              <Input
                className="h-8 w-[200px] font-mono text-caption"
                disabled={saving}
                value={draft.model ?? ""}
                placeholder={ct(
                  "catalog.aiSettings.modelPlaceholder",
                  "Provider default",
                  "Mặc định của Provider",
                )}
                aria-label={ct(
                  "catalog.aiSettings.modelAria",
                  "AI translation model override",
                  "Ghi đè model dịch AI",
                )}
                onChange={(event) => {
                  setDraft((prev) => ({
                    ...prev,
                    model: event.target.value,
                  }));
                  setSaveError(null);
                }}
              />
            }
          />

          {(saveError ||
            dirty ||
            draft.app ||
            draft.providerId ||
            draft.model ||
            draft.mode) && (
            <div className="flex flex-wrap items-center gap-2 px-4 py-2.5">
              {saveError ? (
                <span role="alert" className="text-caption text-danger-text">
                  {saveError}
                </span>
              ) : (
                <span className="text-caption text-fg-3">
                  {ct(
                    "catalog.aiSettings.manualOnlyNote",
                    "AI runs only when you click Translate or Explain.",
                    "AI chỉ chạy khi bạn chủ động bấm Dịch hoặc Giải thích.",
                  )}
                </span>
              )}
              <div className="flex-1" />
              <Button
                type="button"
                variant="quiet"
                size="compact"
                disabled={
                  saving ||
                  (!draft.app &&
                    !draft.providerId &&
                    !draft.model &&
                    !draft.mode)
                }
                onClick={handleResetDefault}
              >
                <RotateCcw className="h-3.5 w-3.5" strokeWidth={1.75} />
                {ct(
                  "catalog.aiSettings.resetDefault",
                  "Use active default",
                  "Dùng mặc định",
                )}
              </Button>
              <Button
                type="button"
                variant="solid"
                size="compact"
                disabled={saving || !dirty}
                onClick={() => void handleSave()}
              >
                {saving ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Save className="h-3.5 w-3.5" strokeWidth={1.75} />
                )}
                {ct("catalog.aiSettings.save", "Save", "Lưu")}
              </Button>
            </div>
          )}
        </>
      )}
    </SettingsCard>
  );

  if (compact) {
    return <div className={className}>{content}</div>;
  }

  return (
    <SettingsBlock
      id="catalog-ai-settings"
      className={className}
      title={ct(
        "catalog.aiSettings.title",
        "AI translation & explanation",
        "AI dịch & giải thích tài liệu",
      )}
      help={{
        title: ct(
          "catalog.aiSettings.title",
          "AI translation & explanation",
          "AI dịch & giải thích tài liệu",
        ),
        body: ct(
          "catalog.aiSettings.help",
          "Choose a dedicated provider and lightweight model for user-triggered Markdown translation and explanation across skills, agents, and plugins.",
          "Chọn cố định một Provider và model nhẹ chuyên dùng cho dịch & giải thích tài liệu Markdown của skill, sub-agent và plugin khi bạn bấm kích hoạt.",
        ),
      }}
    >
      {content}
    </SettingsBlock>
  );
}
