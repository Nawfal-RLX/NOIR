/**
 * Which picture stands for an item, and when a picture that is missing is asked for again.
 * Pure, so that the rules can be tested without a screen.
 */

/** The pictures that may stand for an item, best first, each once. Empty entries are dropped. */
export function candidateKeys(src: string | null | undefined, fallbacks: readonly (string | null | undefined)[] = []): string[] {
  const out: string[] = [];
  for (const key of [src, ...fallbacks]) {
    if (key && !out.includes(key)) out.push(key);
  }
  return out;
}

/** What is on screen: the candidate being shown (`candidates.length` = none is left) and how it is going. */
export interface View {
  index: number;
  state: 'loading' | 'ready' | 'failed';
  /** Added to the address of the candidate shown after a retry, so that no earlier failure is reused. */
  bust: number;
}

/**
 * What is on screen first. A picture that has been shown in this window already starts out as shown: it comes
 * from the browser's cache in a moment, and announcing it with a placeholder card first (the title in type, for a
 * frame or two) is what made a grid flash whenever its pictures were created again.
 */
export function initialView(candidates: readonly string[], isKnown: (candidate: string) => boolean = () => false): View {
  if (candidates.length === 0) return { index: 0, state: 'failed', bust: 0 };
  return { index: 0, state: isKnown(candidates[0]!) ? 'ready' : 'loading', bust: 0 };
}

/**
 * The addresses of pictures that loaded in this window, newest last. A bounded memory (the oldest is forgotten
 * first), so that a long session over a big library does not grow it for ever.
 */
export function createLoadedMemory(limit = 4000) {
  const loaded = new Set<string>();
  return {
    remember(address: string): void {
      loaded.delete(address);
      loaded.add(address);
      if (loaded.size > limit) {
        const oldest = loaded.values().next().value;
        if (oldest !== undefined) loaded.delete(oldest);
      }
    },
    /** A picture that failed to load is no longer one that can be relied on. */
    forget(address: string): void {
      loaded.delete(address);
    },
    has(address: string | null | undefined): boolean {
      return address != null && loaded.has(address);
    },
    get size(): number {
      return loaded.size;
    },
  };
}

export const loadedPictures = createLoadedMemory();

/** The shown picture could not be loaded: the next candidate is tried at once; when none is left the card stays. */
export function afterError(view: View, candidates: readonly string[], failedIndex: number): View {
  if (view.index !== failedIndex) return view; // an answer about a picture that is not the one shown any more
  const next = failedIndex + 1;
  return next < candidates.length ? { index: next, state: 'loading', bust: 0 } : { index: candidates.length, state: 'failed', bust: 0 };
}

/**
 * Whether what is on screen stands in for the item's own picture: any picture that is not `src`
 * itself, whether `src` could not be had or the item has none at all. (A typeset card, shown when
 * nothing at all can be loaded, says what it is by itself.)
 */
export function isStandIn(view: View, candidates: readonly string[], src: string | null | undefined): boolean {
  if (view.state === 'failed' || view.index >= candidates.length) return false;
  return candidates[view.index] !== src;
}

/** A picture better than the one shown (or any, when none is shown) arrived. */
export function afterRetry(index: number, bust: number): View {
  return { index, state: 'ready', bust };
}

/** Whether something better than what is shown could still turn up (so that retrying is worth the trouble). */
export function worthRetrying(view: View, candidates: readonly string[]): boolean {
  return candidates.length > 0 && (view.state === 'failed' || view.index > 0);
}

/** How many of the candidates ranked above the shown one (all of them when none is shown) are asked for again. */
export function retryDepth(view: View, candidates: readonly string[]): number {
  return view.state === 'failed' ? candidates.length : view.index;
}

const RETRY_MS = [15_000, 45_000, 120_000, 300_000] as const;
const RETRY_STEADY_MS = 600_000;

/**
 * How long to wait before the `attempt`th (0-based) new try: quick at first, because most failures
 * are a download that is still running, then slower and slower, never faster than every ten minutes
 * and never given up. The engine keeps its own, longer, schedule against the providers; asking it
 * is cheap.
 */
export function retryDelayMs(attempt: number): number {
  return RETRY_MS[attempt] ?? RETRY_STEADY_MS;
}

/** The address to show: the picture's own, or with a counter that makes a retry a new request. */
export function withBust(url: string, bust: number): string {
  return bust > 0 ? `${url}${url.includes('?') ? '&' : '?'}r=${bust}` : url;
}
