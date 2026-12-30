import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { useTranslation } from "react-i18next";
import {
  catalogApi,
  isCatalogTauriRuntime,
  normalizeCatalogNote,
  type CatalogEntry,
  type CatalogItem,
} from "@/lib/api/catalog";
import {
  getCatalogDisplayDescription,
  getCatalogOriginalDescription,
  getCatalogSearchFields,
  getCatalogTranslateSignature,
  isVietnameseLocale,
  matchesCatalogQuery,
  shouldFetchCatalogItem,
} from "@/components/catalog/catalogText";
import { extractErrorMessage } from "@/utils/errorUtils";

const DEFAULT_LOOKUP_BATCH_SIZE = 100;
const DEFAULT_TRANSLATE_BATCH_SIZE = 20;

// Shared in-memory catalog store so all views stay consistent and deduplicate
// lookups/translations across mounts without requiring React Query context.
let entriesStore: Record<string, CatalogEntry> = {};
const lookedUpKeys = new Set<string>();
const inflightLookupKeys = new Set<string>();
const attemptedTranslateSignatures = new Set<string>();
const inflightTranslateSignatures = new Map<string, Promise<CatalogEntry[]>>();
const errorStore: Record<string, string> = {};
let errorSnapshot: Record<string, string> = {};
const storeListeners = new Set<() => void>();
let cacheGeneration = 0;

function emitStore() {
  for (const listener of storeListeners) listener();
}

function subscribeStore(listener: () => void) {
  storeListeners.add(listener);
  return () => {
    storeListeners.delete(listener);
  };
}

function getEntriesSnapshot() {
  return entriesStore;
}

function getErrorsSnapshot() {
  return errorSnapshot;
}

function setKeyError(key: string, message: string | null) {
  if (message === null) {
    if (!(key in errorStore)) return;
    delete errorStore[key];
  } else {
    if (errorStore[key] === message) return;
    errorStore[key] = message;
  }
  errorSnapshot = { ...errorStore };
}

function mergeEntries(incoming: readonly CatalogEntry[] | null | undefined) {
  if (!incoming || incoming.length === 0) return false;
  let changed = false;
  const next = { ...entriesStore };
  for (const raw of incoming) {
    if (!raw || typeof raw.key !== "string" || !raw.key) continue;
    const prev = next[raw.key];
    const merged: CatalogEntry = {
      key: raw.key,
      original:
        typeof raw.original === "string"
          ? raw.original
          : (prev?.original ?? ""),
      translated:
        raw.translated === undefined
          ? (prev?.translated ?? null)
          : raw.translated,
      customViNote:
        raw.customViNote === undefined
          ? (prev?.customViNote ?? null)
          : normalizeCatalogNote(raw.customViNote),
    };
    if (
      !prev ||
      prev.original !== merged.original ||
      prev.translated !== merged.translated ||
      prev.customViNote !== merged.customViNote
    ) {
      next[raw.key] = merged;
      changed = true;
    }
    if (raw.key in errorStore) {
      setKeyError(raw.key, null);
      changed = true;
    }
  }
  if (changed) {
    entriesStore = next;
  }
  return changed;
}

function chunkArray<T>(items: readonly T[], size: number): T[][] {
  const safeSize = Math.max(1, size);
  const chunks: T[][] = [];
  for (let i = 0; i < items.length; i += safeSize) {
    chunks.push(items.slice(i, i + safeSize));
  }
  return chunks;
}

/** Clear shared in-memory catalog cache and inflight markers (for unit tests). */
export function resetCatalogCache() {
  cacheGeneration += 1;
  entriesStore = {};
  lookedUpKeys.clear();
  inflightLookupKeys.clear();
  attemptedTranslateSignatures.clear();
  inflightTranslateSignatures.clear();
  for (const key of Object.keys(errorStore)) delete errorStore[key];
  errorSnapshot = {};
  emitStore();
}

export interface UseCatalogTranslationsOptions {
  /** All keys eligible for cache-only batched lookup (supports offscreen bilingual search). */
  lookupKeys: readonly string[];
  /** Currently visible items (from virtualizer or IntersectionObserver) eligible for auto translate when `autoTranslate` is true. */
  visibleItems?: readonly CatalogItem[];
  /** Enable automatic IPC calls for cache-only lookups. Defaults to Tauri runtime check (`isTauri()`). */
  enabled?: boolean;
  /** Automatically translate visible uncached items on scroll. Defaults to `false` (manual click only). */
  autoTranslate?: boolean;
  /** Override locale check (defaults to `i18n.language` starting with `"vi"`). */
  isVi?: boolean;
  /** Maximum keys per `catalog_lookup` call. Defaults to 100. */
  lookupBatchSize?: number;
  /** Maximum items per `catalog_translate` call. Defaults to 20. */
  translateBatchSize?: number;
}

export interface UseCatalogTranslationsResult {
  entries: Record<string, CatalogEntry>;
  isVi: boolean;
  loadingLookup: boolean;
  loadingTranslate: boolean;
  translatingKeys: ReadonlySet<string>;
  errors: Readonly<Record<string, string>>;
  /** Save or clear (`null` / empty string removes lock) a custom Vietnamese note. */
  saveNote: (key: string, note: string | null) => Promise<CatalogEntry>;
  /** Explicitly translate a single item (clears prior attempt/error marker). */
  translateItem: (item: CatalogItem) => Promise<CatalogEntry | null>;
  /** Explicitly translate a batch of items sequentially in chunks. */
  translateItems: (items: readonly CatalogItem[]) => Promise<CatalogEntry[]>;
  /** Explicitly retry translating a single item (delegates to `translateItem`). */
  retryItem: (item: CatalogItem) => Promise<CatalogEntry | null>;
  getDisplayDescription: (key: string, fallback?: string) => string;
  getOriginalDescription: (
    key: string,
    fallback?: string,
  ) => string | undefined;
  getSearchFields: (key: string, fallback?: string) => string[];
  matchesQuery: (
    query: string,
    baseFields: ReadonlyArray<string | null | undefined>,
    key: string,
    fallback?: string,
  ) => boolean;
}

/**
 * Shared catalog translation hook:
 * - Performs cache-only batched `catalog_lookup` across all keys for bilingual search.
 * - Defaults to manual user-triggered translation (`translateItem` / `translateItems`).
 * - Optionally auto-translates visible items when `autoTranslate` is `true`.
 * - Re-translates when an item's source description changes.
 * - Never loops on errors or empty results; preserves pinned `customViNote`.
 */
export function useCatalogTranslations({
  lookupKeys,
  visibleItems = [],
  enabled,
  autoTranslate = false,
  isVi: isViOverride,
  lookupBatchSize = DEFAULT_LOOKUP_BATCH_SIZE,
  translateBatchSize = DEFAULT_TRANSLATE_BATCH_SIZE,
}: UseCatalogTranslationsOptions): UseCatalogTranslationsResult {
  const { i18n } = useTranslation();
  const isVi = isViOverride ?? isVietnameseLocale(i18n?.language);
  const ipcEnabled = enabled ?? isCatalogTauriRuntime();

  const entries = useSyncExternalStore(
    subscribeStore,
    getEntriesSnapshot,
    getEntriesSnapshot,
  );
  const errors = useSyncExternalStore(
    subscribeStore,
    getErrorsSnapshot,
    getErrorsSnapshot,
  );

  const [pendingLookupCount, setPendingLookupCount] = useState(0);
  const [translatingKeys, setTranslatingKeys] = useState<Set<string>>(
    () => new Set(),
  );
  const [lookupTick, setLookupTick] = useState(0);

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Stable deduplicated key set for lookup
  const uniqueLookupKeys = useMemo(() => {
    const seen = new Set<string>();
    const result: string[] = [];
    for (const key of lookupKeys) {
      if (!key || seen.has(key)) continue;
      seen.add(key);
      result.push(key);
    }
    return result;
  }, [lookupKeys]);

  const lookupKeySet = useMemo(
    () => new Set(uniqueLookupKeys),
    [uniqueLookupKeys],
  );
  const lookupSignature = uniqueLookupKeys.join("\u0000");

  // 1) Batched cache-only lookup across all keys (including offscreen rows)
  useEffect(() => {
    if (!ipcEnabled || uniqueLookupKeys.length === 0) return;
    const missing = uniqueLookupKeys.filter(
      (key) => !lookedUpKeys.has(key) && !inflightLookupKeys.has(key),
    );
    if (missing.length === 0) return;

    const generation = cacheGeneration;
    const chunks = chunkArray(missing, lookupBatchSize);
    for (const key of missing) inflightLookupKeys.add(key);
    setPendingLookupCount((count) => count + chunks.length);

    for (const chunk of chunks) {
      void catalogApi
        .lookup(chunk)
        .then((response) => {
          if (generation !== cacheGeneration) return;
          for (const key of chunk) {
            inflightLookupKeys.delete(key);
            lookedUpKeys.add(key);
          }
          const changed = mergeEntries(Array.isArray(response) ? response : []);
          if (changed) emitStore();
        })
        .catch(() => {
          if (generation !== cacheGeneration) return;
          // Mark attempted even on failure to avoid tight retry loops;
          // visible items can still trigger translate/retry explicitly.
          for (const key of chunk) {
            inflightLookupKeys.delete(key);
            lookedUpKeys.add(key);
          }
        })
        .finally(() => {
          if (generation !== cacheGeneration || !mountedRef.current) return;
          setPendingLookupCount((count) => Math.max(0, count - 1));
          setLookupTick((tick) => tick + 1);
        });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ipcEnabled, lookupSignature, lookupBatchSize]);

  // Stable signature for currently visible items
  const visibleSignature = useMemo(
    () =>
      visibleItems
        .map((item) => getCatalogTranslateSignature(item, isVi))
        .join("\u0001"),
    [visibleItems, isVi],
  );

  // Keep latest visibleItems ref to read cleanly inside effect
  const visibleItemsRef = useRef(visibleItems);
  visibleItemsRef.current = visibleItems;

  const runTranslateBatch = useCallback(
    async (
      items: readonly CatalogItem[],
      isRetry: boolean,
    ): Promise<CatalogEntry[]> => {
      if (items.length === 0) return [];
      const generation = cacheGeneration;
      const sigEntries = items.map((item) => ({
        item,
        sig: getCatalogTranslateSignature(item, isVi),
      }));

      const batchKey = sigEntries.map((x) => x.sig).join("\u0001");
      if (!isRetry) {
        const existingPromise = inflightTranslateSignatures.get(batchKey);
        if (existingPromise) return await existingPromise;
      }

      const itemKeys = items.map((item) => item.key);
      if (mountedRef.current) {
        setTranslatingKeys((prev) => {
          const next = new Set(prev);
          for (const key of itemKeys) next.add(key);
          return next;
        });
      }

      const requestPromise = (async () => {
        try {
          const response = await catalogApi.translate([...items], isVi);
          if (generation !== cacheGeneration) return [];
          const list = Array.isArray(response) ? response : [];
          let changed = mergeEntries(list);
          for (const key of itemKeys) {
            lookedUpKeys.add(key);
            if (key in errorStore) {
              setKeyError(key, null);
              changed = true;
            }
          }
          if (changed) emitStore();
          return list;
        } catch (error) {
          if (generation !== cacheGeneration) return [];
          const message = extractErrorMessage(error) || String(error);
          for (const key of itemKeys) {
            setKeyError(key, message);
          }
          emitStore();
          return [];
        } finally {
          inflightTranslateSignatures.delete(batchKey);
          if (generation === cacheGeneration && mountedRef.current) {
            setTranslatingKeys((prev) => {
              const next = new Set(prev);
              for (const key of itemKeys) next.delete(key);
              return next;
            });
          }
        }
      })();

      inflightTranslateSignatures.set(batchKey, requestPromise);
      return await requestPromise;
    },
    [isVi],
  );

  // 2) Visible-only translate & GitHub SKILL.md header fetch (opt-in via autoTranslate)
  useEffect(() => {
    if (!ipcEnabled || !autoTranslate) return;
    const currentVisible = visibleItemsRef.current;
    if (currentVisible.length === 0) return;

    const toFetch: CatalogItem[] = [];
    const seenSigs = new Set<string>();

    for (const item of currentVisible) {
      if (!item.key) continue;
      // Wait for initial cache lookup to finish for keys registered in lookupKeys
      // so already-cached entries aren't redundantly sent to catalog_translate.
      if (lookupKeySet.has(item.key) && !lookedUpKeys.has(item.key)) {
        continue;
      }
      const entry = entriesStore[item.key];
      if (!shouldFetchCatalogItem(entry, item, isVi)) continue;

      const sig = getCatalogTranslateSignature(item, isVi);
      if (seenSigs.has(sig) || attemptedTranslateSignatures.has(sig)) {
        continue;
      }
      seenSigs.add(sig);
      attemptedTranslateSignatures.add(sig);
      toFetch.push(item);
    }

    if (toFetch.length === 0) return;
    for (const chunk of chunkArray(toFetch, translateBatchSize)) {
      void runTranslateBatch(chunk, false);
    }
  }, [
    ipcEnabled,
    autoTranslate,
    visibleSignature,
    lookupTick,
    lookupKeySet,
    isVi,
    translateBatchSize,
    runTranslateBatch,
  ]);

  const saveNote = useCallback(
    async (key: string, note: string | null): Promise<CatalogEntry> => {
      const normalized = normalizeCatalogNote(note);
      const updated = await catalogApi.setNote(key, normalized);
      const prev = entriesStore[key];
      const nextEntry: CatalogEntry = {
        key: updated?.key ?? key,
        original: updated?.original ?? prev?.original ?? "",
        translated:
          updated?.translated === undefined
            ? (prev?.translated ?? null)
            : updated.translated,
        customViNote:
          updated?.customViNote === undefined
            ? normalized
            : normalizeCatalogNote(updated.customViNote),
      };
      entriesStore = { ...entriesStore, [key]: nextEntry };
      lookedUpKeys.add(key);
      setKeyError(key, null);
      emitStore();
      return nextEntry;
    },
    [],
  );

  const translateItem = useCallback(
    async (item: CatalogItem): Promise<CatalogEntry | null> => {
      const sig = getCatalogTranslateSignature(item, isVi);
      attemptedTranslateSignatures.delete(sig);
      attemptedTranslateSignatures.add(sig);
      const results = await runTranslateBatch([item], true);
      return results.find((entry) => entry.key === item.key) ?? null;
    },
    [isVi, runTranslateBatch],
  );

  const translateItems = useCallback(
    async (items: readonly CatalogItem[]): Promise<CatalogEntry[]> => {
      const seenKeys = new Set<string>();
      const toFetch: CatalogItem[] = [];
      for (const item of items) {
        if (!item.key || seenKeys.has(item.key)) continue;
        if (!shouldFetchCatalogItem(entriesStore[item.key], item, isVi)) {
          continue;
        }
        seenKeys.add(item.key);
        const sig = getCatalogTranslateSignature(item, isVi);
        attemptedTranslateSignatures.delete(sig);
        attemptedTranslateSignatures.add(sig);
        toFetch.push(item);
      }
      if (toFetch.length === 0) return [];
      const results: CatalogEntry[] = [];
      for (const chunk of chunkArray(toFetch, translateBatchSize)) {
        const chunkResults = await runTranslateBatch(chunk, true);
        results.push(...chunkResults);
      }
      return results;
    },
    [isVi, translateBatchSize, runTranslateBatch],
  );

  const retryItem = useCallback(
    async (item: CatalogItem): Promise<CatalogEntry | null> =>
      translateItem(item),
    [translateItem],
  );

  const getDisplayDescription = useCallback(
    (key: string, fallback?: string) =>
      getCatalogDisplayDescription(entries[key], fallback, isVi),
    [entries, isVi],
  );

  const getOriginalDescription = useCallback(
    (key: string, fallback?: string) =>
      getCatalogOriginalDescription(entries[key], fallback),
    [entries],
  );

  const getSearchFields = useCallback(
    (key: string, fallback?: string) =>
      getCatalogSearchFields(entries[key], fallback),
    [entries],
  );

  const matchesQuery = useCallback(
    (
      query: string,
      baseFields: ReadonlyArray<string | null | undefined>,
      key: string,
      fallback?: string,
    ) => matchesCatalogQuery(query, baseFields, entries[key], fallback),
    [entries],
  );

  return {
    entries,
    isVi,
    loadingLookup: pendingLookupCount > 0,
    loadingTranslate: translatingKeys.size > 0,
    translatingKeys,
    errors,
    saveNote,
    translateItem,
    translateItems,
    retryItem,
    getDisplayDescription,
    getOriginalDescription,
    getSearchFields,
    matchesQuery,
  };
}
