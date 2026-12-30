import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import type { CatalogEntry, CatalogItem } from "@/lib/api/catalog";

/** Returns true when the active i18n language is Vietnamese (e.g. "vi", "vi-VN"). */
export function isVietnameseLocale(language?: string | null): boolean {
  if (!language) return false;
  return language.toLowerCase().replace(/_/g, "-").startsWith("vi");
}

/**
 * Lightweight i18next wrapper providing Vietnamese and English defaults without
 * modifying any existing locale files.
 */
export function useCatalogText() {
  const { t, i18n } = useTranslation();
  const language = i18n?.language ?? "en";
  const isVi = isVietnameseLocale(language);

  const ct = useCallback(
    (
      key: string,
      enDefault: string,
      viDefault: string,
      options?: Record<string, unknown>,
    ): string =>
      t(key, {
        defaultValue: isVi ? viDefault : enDefault,
        ...options,
      }),
    [isVi, t],
  );

  return { t, language, isVi, ct };
}

/**
 * Resolve the primary description shown for a catalog row:
 * 1. Pinned `customViNote` (always protected from auto-translate overwrites)
 * 2. Machine `translated` text when locale is Vietnamese
 * 3. Cached `original` text (e.g. fetched SKILL.md header for skills.sh)
 * 4. Caller's `fallbackDescription`
 */
export function getCatalogDisplayDescription(
  entry: CatalogEntry | undefined,
  fallbackDescription: string | undefined,
  isVi: boolean,
): string {
  const pinned = entry?.customViNote?.trim();
  if (pinned) return pinned;
  if (isVi) {
    const translated = entry?.translated?.trim();
    if (translated) return translated;
  }
  const original = entry?.original?.trim();
  if (original) return original;
  return fallbackDescription?.trim() ?? "";
}

/**
 * Return the original English text for hover tooltips whenever available.
 */
export function getCatalogOriginalDescription(
  entry: CatalogEntry | undefined,
  fallbackDescription?: string,
): string | undefined {
  const original = entry?.original?.trim() || fallbackDescription?.trim();
  return original || undefined;
}

/**
 * Gather all searchable description fields: fallback source, cached original,
 * machine translation, and pinned custom Vietnamese note.
 */
export function getCatalogSearchFields(
  entry: CatalogEntry | undefined,
  fallbackDescription?: string,
): string[] {
  const fields: string[] = [];
  for (const value of [
    fallbackDescription,
    entry?.original,
    entry?.translated,
    entry?.customViNote,
  ]) {
    if (typeof value === "string" && value.trim().length > 0) {
      fields.push(value);
    }
  }
  return fields;
}

/** Case-insensitive bilingual search matcher across base fields + catalog fields. */
export function matchesCatalogQuery(
  query: string,
  baseFields: ReadonlyArray<string | null | undefined>,
  entry: CatalogEntry | undefined,
  fallbackDescription?: string,
): boolean {
  const normalized = query.trim().toLocaleLowerCase();
  if (!normalized) return true;
  const candidates: Array<string | null | undefined> = [
    ...baseFields,
    ...getCatalogSearchFields(entry, fallbackDescription),
  ];
  return candidates.some((value) =>
    value?.toLocaleLowerCase().includes(normalized),
  );
}

/** Returns true when a known non-empty source description changed vs cached original. */
export function isCatalogSourceChanged(
  entry: CatalogEntry | undefined,
  currentDescription: string,
): boolean {
  if (!entry) return false;
  const next = currentDescription.trim();
  if (!next) return false;
  const prev = entry.original?.trim() ?? "";
  return prev !== next;
}

/** Stable deduplication signature for a translate/fetch request. */
export function getCatalogTranslateSignature(
  item: CatalogItem,
  isVi: boolean,
): string {
  const desc = item.description.trim();
  const gh = item.github
    ? `${item.github.owner}/${item.github.repo}@${item.github.branch ?? ""}:${item.github.path}`
    : "";
  return `${item.key}\u0000${desc}\u0000${gh}\u0000${isVi ? "vi" : "en"}`;
}

/**
 * Decide whether a visible item should be sent to `catalog_translate`.
 * - Never sends empty items that have no GitHub header source.
 * - Re-requests when source description changed vs cached `original`.
 * - For `skills.sh` / GitHub items missing local description, fetches header even
 *   when not yet translated.
 * - Respects pinned `customViNote` when source text is unchanged.
 */
export function shouldFetchCatalogItem(
  entry: CatalogEntry | undefined,
  item: CatalogItem,
  isVi: boolean,
): boolean {
  const desc = item.description.trim();
  const hasGithub = Boolean(item.github?.owner && item.github?.repo);
  if (!desc && !hasGithub) return false;

  const sourceChanged = isCatalogSourceChanged(entry, desc);
  if (sourceChanged) return true;

  const hasPinned = Boolean(entry?.customViNote?.trim());
  const hasOriginal = Boolean(entry?.original?.trim());
  const hasTranslated = Boolean(entry?.translated?.trim());

  if (hasPinned && (!hasGithub || hasOriginal)) {
    return false;
  }

  if (isVi) {
    if (!hasTranslated) return true;
    if (hasGithub && !hasOriginal) return true;
    return false;
  }

  // Non-Vietnamese locales only need a request when description is missing and
  // we can fetch the SKILL.md header from GitHub.
  return hasGithub && !desc && !hasOriginal;
}
