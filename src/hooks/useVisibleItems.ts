import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type RefObject,
} from "react";

export interface UseVisibleItemsOptions {
  /** Scroll container ref passed as IntersectionObserver `root`. */
  rootRef?: RefObject<HTMLElement | null>;
  /** Extra margin around the viewport for smoother prefetching. Defaults to `"80px 0px"`. */
  rootMargin?: string;
  /** Disable observation when needed. Defaults to `true`. */
  enabled?: boolean;
}

export interface UseVisibleItemsResult {
  visibleKeys: ReadonlySet<string>;
  /** Attach as `ref={observeElement(key)}` on each list row element. */
  observeElement: (key: string) => (node: HTMLElement | null) => void;
}

/**
 * Tracks which keyed row elements are currently intersecting the viewport using
 * `IntersectionObserver` so non-virtualized lists only translate visible rows.
 */
export function useVisibleItems({
  rootRef,
  rootMargin = "80px 0px",
  enabled = true,
}: UseVisibleItemsOptions = {}): UseVisibleItemsResult {
  const [visibleKeys, setVisibleKeys] = useState<Set<string>>(() => new Set());
  const observerRef = useRef<IntersectionObserver | null>(null);
  const attachedRootRef = useRef<Element | Document | null | undefined>(
    undefined,
  );
  const elementByKeyRef = useRef<Map<string, HTMLElement>>(new Map());
  const keyByElementRef = useRef<WeakMap<Element, string>>(new WeakMap());
  const callbackCacheRef = useRef<
    Map<string, (node: HTMLElement | null) => void>
  >(new Map());

  const ensureObserver = useCallback(() => {
    if (!enabled || typeof IntersectionObserver === "undefined") {
      observerRef.current?.disconnect();
      observerRef.current = null;
      attachedRootRef.current = undefined;
      return null;
    }

    const nextRoot = rootRef?.current ?? null;
    if (observerRef.current && attachedRootRef.current === nextRoot) {
      return observerRef.current;
    }

    observerRef.current?.disconnect();
    const observer = new IntersectionObserver(
      (observerEntries) => {
        setVisibleKeys((prev) => {
          let next: Set<string> | null = null;
          for (const entry of observerEntries) {
            const key = keyByElementRef.current.get(entry.target);
            if (!key) continue;
            if (entry.isIntersecting) {
              if (!prev.has(key)) {
                next ??= new Set(prev);
                next.add(key);
              }
            } else if (prev.has(key)) {
              next ??= new Set(prev);
              next.delete(key);
            }
          }
          return next ?? prev;
        });
      },
      {
        root: nextRoot,
        rootMargin,
      },
    );

    observerRef.current = observer;
    attachedRootRef.current = nextRoot;
    for (const el of elementByKeyRef.current.values()) {
      observer.observe(el);
    }
    return observer;
  }, [enabled, rootRef, rootMargin]);

  useEffect(() => {
    ensureObserver();
    return () => {
      observerRef.current?.disconnect();
      observerRef.current = null;
      attachedRootRef.current = undefined;
    };
  }, [ensureObserver]);

  const observeElement = useCallback(
    (key: string) => {
      let cb = callbackCacheRef.current.get(key);
      if (cb) return cb;

      cb = (node: HTMLElement | null) => {
        const prevEl = elementByKeyRef.current.get(key);
        if (prevEl === node) {
          // Rebind observer if scroll container root mounted after initial effect
          if (node) ensureObserver();
          return;
        }
        if (prevEl) {
          observerRef.current?.unobserve(prevEl);
          elementByKeyRef.current.delete(key);
        }
        if (node) {
          elementByKeyRef.current.set(key, node);
          keyByElementRef.current.set(node, key);
          const observer = ensureObserver();
          observer?.observe(node);
        } else {
          setVisibleKeys((prev) => {
            if (!prev.has(key)) return prev;
            const next = new Set(prev);
            next.delete(key);
            return next;
          });
        }
      };

      callbackCacheRef.current.set(key, cb);
      return cb;
    },
    [ensureObserver],
  );

  return { visibleKeys, observeElement };
}
