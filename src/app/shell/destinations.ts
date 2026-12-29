import { CalendarPlus, CirclePlay, Clapperboard, Film, Heart, House, LayoutGrid, Sparkles, Tv, type LucideIcon } from 'lucide-react';
import type { LibraryCounts } from '@/types/api';

export interface Destination {
  to: string;
  label: string;
  icon: LucideIcon;
  end?: boolean;
  /** How many titles are behind it, when that is worth saying. */
  count?: (c: LibraryCounts) => number;
}

/** Where the navigation rail leads, top to bottom. */
export const DESTINATIONS: readonly Destination[] = [
  { to: '/', label: 'Home', icon: House, end: true },
  { to: '/continue', label: 'Continue watching', icon: CirclePlay, count: (c) => c.continueWatching },
  { to: '/library', label: 'Library', icon: LayoutGrid, count: (c) => c.all },
  { to: '/movies', label: 'Movies', icon: Clapperboard, count: (c) => c.movies },
  { to: '/series', label: 'Series', icon: Tv, count: (c) => c.series },
  { to: '/anime', label: 'Anime', icon: Sparkles, count: (c) => c.anime + c.animeMovies },
  { to: '/anime-movies', label: 'Anime movies', icon: Film, count: (c) => c.animeMovies },
  { to: '/favorites', label: 'Favorites', icon: Heart, count: (c) => c.favorites },
  { to: '/recent', label: 'Recently added', icon: CalendarPlus, count: (c) => c.recentlyAdded },
];

/** The quick category shortcuts of the home page. */
export const SHORTCUTS: readonly Destination[] = DESTINATIONS.filter((d) => ['/movies', '/series', '/anime', '/anime-movies', '/favorites'].includes(d.to));
