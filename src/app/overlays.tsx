import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from 'react';
import { DiscoveryReviewDialog } from '@/features/discoveries/DiscoveryReviewDialog';
import { ShortcutsDialog } from './ShortcutsDialog';

interface OverlayApi {
  /** Opens the "Review details" dialog of a pending discovery. */
  reviewDiscovery: (id: number) => void;
  showShortcuts: () => void;
}

const OverlayContext = createContext<OverlayApi | null>(null);

export function OverlayProvider({ children }: { children: ReactNode }) {
  const [review, setReview] = useState<number | null>(null);
  const [shortcuts, setShortcuts] = useState(false);
  const reviewDiscovery = useCallback((id: number) => setReview(id), []);
  const showShortcuts = useCallback(() => setShortcuts(true), []);
  const api = useMemo(() => ({ reviewDiscovery, showShortcuts }), [reviewDiscovery, showShortcuts]);
  return (
    <OverlayContext.Provider value={api}>
      {children}
      {review != null && <DiscoveryReviewDialog id={review} onClose={() => setReview(null)} />}
      {shortcuts && <ShortcutsDialog onClose={() => setShortcuts(false)} />}
    </OverlayContext.Provider>
  );
}

export function useOverlays(): OverlayApi {
  const v = useContext(OverlayContext);
  if (!v) throw new Error('useOverlays needs <OverlayProvider>');
  return v;
}
