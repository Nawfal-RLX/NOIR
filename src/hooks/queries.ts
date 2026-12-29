/** Read access to the engine through react-query. Live updates arrive via `EngineBridge`. */
import { keepPreviousData, useInfiniteQuery, useQuery, type QueryClient } from '@tanstack/react-query';
import { api } from '@/services/api';
import { EngineError } from '@/services/transport';
import type { MediaQuery } from '@/types/api';

export const keys = {
  appInfo: ['appInfo'] as const,
  settings: ['settings'] as const,
  counts: ['counts'] as const,
  home: ['home'] as const,
  /** Below `home`, so whatever refreshes the home page refreshes this list too. */
  continueWatching: ['home', 'continue'] as const,
  library: (q: MediaQuery) => ['library', q] as const,
  details: (id: number) => ['details', id] as const,
  episodes: (id: number) => ['episodes', id] as const,
  unassigned: (id: number) => ['unassigned', id] as const,
  roots: ['roots'] as const,
  discoveries: ['discoveries'] as const,
  ignored: ['ignored'] as const,
  search: (text: string) => ['search', text] as const,
  discover: ['discover'] as const,
  cacheStats: ['cacheStats'] as const,
  credential: ['credential'] as const,
  playerStatus: ['playerStatus'] as const,
  syncHistory: ['syncHistory'] as const,
  metadataStatus: ['metadataStatus'] as const,
  missingMedia: ['missingMedia'] as const,
};

/** Everything the library shows. Refreshed whenever the library changes, by an engine event or by an action of the person's own. */
export const LIBRARY_QUERY_KEYS = [['home'], ['library'], ['counts'], ['search'], ['details'], ['episodes'], ['unassigned'], ['roots'], ['missingMedia']] as const;

export function refreshLibraryQueries(qc: QueryClient): void {
  for (const queryKey of LIBRARY_QUERY_KEYS) void qc.invalidateQueries({ queryKey });
}

/** Retry only what is worth retrying (a busy engine), never "not found". */
export function shouldRetry(count: number, error: unknown): boolean {
  return error instanceof EngineError && error.retryable && count < 2;
}

export const useAppInfo = () => useQuery({ queryKey: keys.appInfo, queryFn: api.appInfo, staleTime: 10_000 });
export const useCounts = () => useQuery({ queryKey: keys.counts, queryFn: api.counts, placeholderData: keepPreviousData });
export const useHome = () => useQuery({ queryKey: keys.home, queryFn: api.home, placeholderData: keepPreviousData });
/** Everything started and not finished. Always asked again when the page opens: what was watched a moment ago must show. */
export const useContinueWatching = () =>
  useQuery({ queryKey: keys.continueWatching, queryFn: () => api.continueWatching(), staleTime: 0, placeholderData: keepPreviousData });
export const useDetails = (id: number) =>
  useQuery({ queryKey: keys.details(id), queryFn: () => api.details(id), enabled: Number.isFinite(id), placeholderData: keepPreviousData });
export const useEpisodes = (id: number) =>
  useQuery({ queryKey: keys.episodes(id), queryFn: () => api.episodes(id), enabled: Number.isFinite(id) });
export const useUnassigned = (id: number) =>
  useQuery({ queryKey: keys.unassigned(id), queryFn: () => api.unassigned(id), enabled: Number.isFinite(id) });
export const useRoots = () => useQuery({ queryKey: keys.roots, queryFn: api.roots });
/** The Missing Media Manager's list. Always asked again when the page opens: a drive may have come back. */
export const useMissingMedia = () =>
  useQuery({ queryKey: keys.missingMedia, queryFn: api.missingMedia, staleTime: 0, refetchOnMount: 'always' });
export const useDiscoveries = () => useQuery({ queryKey: keys.discoveries, queryFn: () => api.discoveries('pending') });
export const useIgnored = () => useQuery({ queryKey: keys.ignored, queryFn: api.ignored });
export const useCacheStats = () => useQuery({ queryKey: keys.cacheStats, queryFn: api.cacheStats });
export const useCredentialStatus = () => useQuery({ queryKey: keys.credential, queryFn: api.credentialStatus });
export const usePlayerStatus = () => useQuery({ queryKey: keys.playerStatus, queryFn: api.playerStatus, staleTime: 60_000 });
export const useSyncHistory = () => useQuery({ queryKey: keys.syncHistory, queryFn: () => api.syncHistory(10) });
export const useMetadataStatus = () => useQuery({ queryKey: keys.metadataStatus, queryFn: api.metadataStatus });

/** Trending titles from the providers: the query is only allowed to run while online. */
export const useDiscover = (enabled: boolean) =>
  useQuery({ queryKey: keys.discover, queryFn: () => api.discover(false), enabled, staleTime: 10 * 60_000 });

export function useSearch(text: string, limit = 24) {
  const trimmed = text.trim();
  return useQuery({
    queryKey: [...keys.search(trimmed), limit],
    queryFn: () => api.search(trimmed, limit),
    enabled: trimmed.length > 0,
    placeholderData: keepPreviousData,
  });
}

const PAGE = 240;

/** Every item of a library query, loaded page by page as the grid scrolls. */
export function useLibrary(query: MediaQuery) {
  return useInfiniteQuery({
    queryKey: keys.library(query),
    queryFn: ({ pageParam }) => api.library({ ...query, limit: PAGE, offset: pageParam }),
    initialPageParam: 0,
    getNextPageParam: (last, all) => {
      const loaded = all.reduce((n, p) => n + p.items.length, 0);
      return loaded < last.total && last.items.length > 0 ? loaded : undefined;
    },
    placeholderData: keepPreviousData,
  });
}
