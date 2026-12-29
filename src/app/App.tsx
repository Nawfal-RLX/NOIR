import { lazy, Suspense, useEffect, useState, type ReactNode } from 'react';
import { HashRouter, Navigate, Route, Routes } from 'react-router-dom';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { PlugZap } from 'lucide-react';
import { Button, ConfirmProvider, EmptyState, Spinner } from '@/components/ui';
import { shouldRetry, useAppInfo } from '@/hooks/queries';
import { AllLibraryPage, AnimeMoviesPage, AnimePage, FavoritesPage, MoviesPage, RecentPage, SeriesPage } from '@/pages/library/pages';
import { ContinuePage } from '@/pages/library/ContinuePage';
import { HomePage } from '@/pages/home/HomePage';
import { SearchPage } from '@/pages/search/SearchPage';
import { NotFoundPage } from '@/pages/NotFoundPage';
import { EngineBridge } from './EngineBridge';
import { ErrorBoundary } from './ErrorBoundary';
import { OverlayProvider } from './overlays';
import { SettingsProvider, useSettingsQuery } from './settings';
import { Shell } from './shell/Shell';
import { ToastProvider } from './toasts';

// the heavier screens are code-split: fetched when they are first opened, or earlier when the window is idle
const loadOnboarding = () => import('@/pages/onboarding/OnboardingPage').then((m) => ({ default: m.OnboardingPage }));
const loadDetails = () => import('@/pages/details/DetailsPage').then((m) => ({ default: m.DetailsPage }));
const loadSettings = () => import('@/pages/settings/SettingsPage').then((m) => ({ default: m.SettingsPage }));
const loadMissingMedia = () => import('@/pages/settings/MissingMediaPage').then((m) => ({ default: m.MissingMediaPage }));
const loadDiscoveries = () => import('@/pages/discoveries/DiscoveriesPage').then((m) => ({ default: m.DiscoveriesPage }));
const loadPlayer = () => import('@/pages/player/PlayerPage').then((m) => ({ default: m.PlayerPage }));
const OnboardingPage = lazy(loadOnboarding);
const DetailsPage = lazy(loadDetails);
const SettingsPage = lazy(loadSettings);
const MissingMediaPage = lazy(loadMissingMedia);
const DiscoveriesPage = lazy(loadDiscoveries);
const PlayerPage = lazy(loadPlayer);

/**
 * Fetches the code of the screens the viewer is likely to open next, a moment after the first screen is up, so
 * that opening one finds its code already here (a screen that has to be waited for is a screen that may flash).
 * They load one after the other, off the critical path; a failure is ignored (the screen loads when opened).
 */
function useWarmScreens(): void {
  useEffect(() => {
    const loads = [loadDetails, loadSettings, loadDiscoveries, loadPlayer];
    let cancelled = false;
    let timer: number | undefined;
    const next = (i: number) => {
      if (cancelled || i >= loads.length) return;
      timer = window.setTimeout(() => {
        void loads[i]!().catch(() => undefined).finally(() => next(i + 1));
      }, i === 0 ? 1200 : 400);
    };
    next(0);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, []);
}

function Splash({ label = 'Opening your library' }: { label?: string }) {
  return (
    <div className="splash" role="status" aria-label={label}>
      <div className="blinds" aria-hidden="true" />
      <div className="splash__mark">
        <img src="/noir-icon-128.png" srcSet="/noir-icon-128.png 1x, /noir-icon-256.png 2x" alt="" width={64} height={64} />
        <span className="splash__word title-face">NOIR</span>
        <Spinner />
      </div>
    </div>
  );
}

/** Loads the settings first, so the theme is right from the first frame. */
function BootGate({ children }: { children: ReactNode }) {
  const settings = useSettingsQuery();
  if (settings.isPending) return <Splash />;
  if (settings.isError || !settings.data) {
    return (
      <div className="splash">
        <EmptyState
          blinds
          icon={<PlugZap size={24} />}
          title="NOIR could not start its engine"
          action={
            <Button variant="primary" onClick={() => void settings.refetch()}>
              Try again
            </Button>
          }
        >
          {settings.error instanceof Error ? settings.error.message : 'The library engine did not answer.'}
        </EmptyState>
      </div>
    );
  }
  return <SettingsProvider settings={settings.data}>{children}</SettingsProvider>;
}

/** First run goes through onboarding; afterwards the app opens on Home. */
function RequireOnboarded({ children }: { children: ReactNode }) {
  const info = useAppInfo();
  if (info.isPending) return <Splash />;
  if (info.data && !info.data.onboarded) return <Navigate to="/onboarding" replace />;
  return <>{children}</>;
}

function AppRoutes() {
  useWarmScreens();
  return (
    <Suspense
      fallback={
        <div className="splash" role="status" aria-label="Loading">
          <Spinner large />
        </div>
      }
    >
      <Routes>
        <Route path="/onboarding" element={<OnboardingPage />} />
        <Route
          path="/watch/:episodeId"
          element={
            <RequireOnboarded>
              <PlayerPage />
            </RequireOnboarded>
          }
        />
        <Route
          element={
            <RequireOnboarded>
              <Shell />
            </RequireOnboarded>
          }
        >
          <Route index element={<HomePage />} />
          <Route path="continue" element={<ContinuePage />} />
          <Route path="library" element={<AllLibraryPage />} />
          <Route path="movies" element={<MoviesPage />} />
          <Route path="series" element={<SeriesPage />} />
          <Route path="anime" element={<AnimePage />} />
          <Route path="anime-movies" element={<AnimeMoviesPage />} />
          <Route path="recent" element={<RecentPage />} />
          <Route path="favorites" element={<FavoritesPage />} />
          <Route path="search" element={<SearchPage />} />
          <Route path="media/:id" element={<DetailsPage />} />
          <Route path="discoveries" element={<DiscoveriesPage />} />
          <Route path="settings/missing/manage" element={<MissingMediaPage />} />
          <Route path="settings/:tab?" element={<SettingsPage />} />
          <Route path="*" element={<NotFoundPage />} />
        </Route>
      </Routes>
    </Suspense>
  );
}

export function App() {
  const [client] = useState(
    () =>
      new QueryClient({
        defaultOptions: {
          queries: { retry: shouldRetry, refetchOnWindowFocus: false, staleTime: 30_000, gcTime: 5 * 60_000 },
        },
      }),
  );
  return (
    <ErrorBoundary>
      <QueryClientProvider client={client}>
        <ToastProvider>
          <ConfirmProvider>
            <BootGate>
              {/* a navigation that has to wait for a screen's code keeps the screen that is shown until the new one is ready */}
              <HashRouter future={{ v7_startTransition: true, v7_relativeSplatPath: true }}>
                <OverlayProvider>
                  <EngineBridge />
                  <AppRoutes />
                </OverlayProvider>
              </HashRouter>
            </BootGate>
          </ConfirmProvider>
        </ToastProvider>
      </QueryClientProvider>
    </ErrorBoundary>
  );
}
