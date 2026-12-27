import { createContext, Suspense, useContext, useEffect, useRef, type RefObject } from 'react';
import { Outlet, useLocation } from 'react-router-dom';
import { Spinner } from '@/components/ui';
import { Rail } from './Rail';
import { TopBar } from './TopBar';

const ScrollContext = createContext<RefObject<HTMLElement | null> | null>(null);

/** The element that scrolls the page (virtual grids measure against it). */
export function useScrollParent(): RefObject<HTMLElement | null> {
  const ref = useContext(ScrollContext);
  if (!ref) throw new Error('useScrollParent needs <Shell>');
  return ref;
}

export function Shell() {
  const main = useRef<HTMLElement>(null);
  const { pathname } = useLocation();
  useEffect(() => {
    main.current?.scrollTo({ top: 0 });
  }, [pathname]);
  return (
    <div className="shell">
      <button type="button" className="skip-link" onClick={() => main.current?.focus()}>
        Skip to content
      </button>
      <Rail />
      <div className="shell__main">
        <TopBar />
        <main ref={main} className="shell__content" tabIndex={-1} aria-label="Content">
          <ScrollContext.Provider value={main}>
            {/* a screen whose code is still on its way waits here, inside the content: the rail and the top bar stay put */}
            <Suspense
              fallback={
                <div className="content-wait" role="status" aria-label="Loading">
                  <Spinner large />
                </div>
              }
            >
              <Outlet />
            </Suspense>
          </ScrollContext.Provider>
        </main>
      </div>
    </div>
  );
}
