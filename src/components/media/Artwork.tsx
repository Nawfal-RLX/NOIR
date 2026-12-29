import { useEffect, useMemo, useRef, useState } from 'react';
import { Clapperboard, Tv } from 'lucide-react';
import { artUrl } from '@/services/art';
import { onArtworkRetry, reportBroken } from '@/services/artHealth';
import { afterError, afterRetry, candidateKeys, initialView, isStandIn, loadedPictures, retryDelayMs, retryDepth, withBust, worthRetrying } from './artworkModel';

export type Ratio = 'poster' | 'backdrop' | 'still' | 'square';

interface ArtworkProps {
  /** Artwork cache key from the engine. */
  src: string | null | undefined;
  /**
   * Pictures to show, in this order, when `src` is missing or cannot be loaded: an episode's still
   * is stood in for by the show's backdrop and then its poster. They are real art of the same
   * title, never made-up; the typeset card is the last resort.
   */
  fallbacks?: readonly (string | null | undefined)[];
  /** Shown typeset on the placeholder when there is no picture (never an invented one). */
  title: string;
  year?: number | null;
  ratio?: Ratio;
  className?: string;
  alt?: string;
  /** Skip the lazy loading (first screen). */
  eager?: boolean;
  /** Tiny sizes: no text on the placeholder. (Wide pictures never carry text: their title is always shown beside them.) */
  compact?: boolean;
  fit?: 'cover' | 'contain';
  /** The symbol of the placeholder of a wide picture: what kind of thing is missing its picture. */
  glyph?: 'tv' | 'film';
  /** Called once what is to be shown is settled: the picture has loaded, or none of the candidates can be had. (A cross-fade waits for this.) */
  onSettled?: () => void;
}

/** Loads a picture off screen: whether it can be had at all, without touching what is on screen. */
function canLoad(url: string): Promise<boolean> {
  return new Promise((resolve) => {
    const probe = new Image();
    probe.onload = () => {
      loadedPictures.remember(url);
      resolve(true);
    };
    probe.onerror = () => resolve(false);
    probe.src = url;
  });
}

let bustCounter = 0;

/** Whether the first candidate has loaded in this window before (see `initialView`). */
function isKnown(candidate: string): boolean {
  return loadedPictures.has(artUrl(candidate));
}

/**
 * A picture from the on-disk artwork cache.
 *
 * * Pictures that cannot be had are stepped past at once: the first of `src` and `fallbacks` that
 *   loads is shown, and while none does a typeset card stands in (clearly a placeholder).
 * * Nothing is given up on. A picture that failed is asked for again, quickly at first and then
 *   ever more rarely, whenever the window is shown again or the network is back; the moment a better
 *   picture than the one on screen loads it takes over. Those tries happen off screen, so nothing
 *   flickers.
 * * A picture the interface could not draw is reported to the engine, which logs why.
 */
export function Artwork({ src, fallbacks, title, year, ratio = 'poster', className, alt = '', eager, compact, fit = 'cover', glyph, onSettled }: ArtworkProps) {
  const fallbackSignature = fallbacks?.join('|') ?? '';
  // `fallbacks` is a new array on every render of the parent: it is compared by what it holds
  const candidates = useMemo(() => candidateKeys(src, fallbacks), [src, fallbackSignature]);
  const signature = candidates.join('|');

  const [view, setView] = useState(() => initialView(candidates, isKnown));
  // another set of pictures (the title changed, a refresh brought a new still): start again
  const [seen, setSeen] = useState(signature);
  if (seen !== signature) {
    setSeen(signature);
    setView(initialView(candidates, isKnown));
  }

  const shown = view.index < candidates.length ? candidates[view.index] : null;
  const url = artUrl(shown);
  const href = url ? withBust(url, view.bust) : null;
  // a picture that is created again after it has been shown is not faded in a second time: it was there before
  const created = useRef<{ href: string | null; known: boolean }>({ href: null, known: false });
  if (created.current.href !== href) created.current = { href, known: loadedPictures.has(href) };

  // whoever waits for the picture (a cross-fade) is told when it is there, or when it is certain not to come
  useEffect(() => {
    if (view.state !== 'loading') onSettled?.();
  }, [view.state, signature, onSettled]);

  // better pictures than the one on screen are asked for again, off screen
  const retrying = worthRetrying(view, candidates);
  const depth = retryDepth(view, candidates);
  useEffect(() => {
    if (!retrying) return;
    let cancelled = false;
    let timer: number | undefined;
    let attempt = 0;
    let busy = false;
    let lastTry = 0;

    const tryAgain = async () => {
      if (cancelled || busy) return;
      busy = true;
      lastTry = Date.now();
      try {
        for (let i = 0; i < depth && !cancelled; i += 1) {
          const address = artUrl(candidates[i]);
          if (!address) continue;
          bustCounter += 1;
          const bust = bustCounter;
          if (await canLoad(withBust(address, bust))) {
            if (!cancelled) setView(afterRetry(i, bust));
            return;
          }
        }
      } finally {
        busy = false;
      }
    };
    const schedule = () => {
      timer = window.setTimeout(() => {
        void tryAgain().then(() => {
          attempt += 1;
          if (!cancelled) schedule();
        });
      }, retryDelayMs(attempt));
    };
    schedule();
    // asked from outside (the window is back, the network is back, a refresh finished, "try again")
    const stop = onArtworkRetry(() => {
      if (busy || Date.now() - lastTry < 8_000) return;
      window.clearTimeout(timer);
      void tryAgain().then(() => {
        if (!cancelled) schedule();
      });
    });
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      stop();
    };
    // `candidates` changes exactly when `signature` does
  }, [retrying, depth, signature]);

  // an episode without a still of its own (nothing was listed, or it could not be had) is marked as
  // standing in, so that the show's backdrop does not pass for the episode's picture
  const standIn = isStandIn(view, candidates, src);
  const wide = ratio === 'still' || ratio === 'backdrop';
  // a wide picture says what it is a picture of (its number) when it has none of its own: the card of an episode
  const showText = ratio === 'still' ? true : !(compact || ratio === 'backdrop');

  return (
    <div
      className={`art art--${ratio}${className ? ` ${className}` : ''}`}
      data-state={view.state}
      data-shown={view.state === 'failed' ? 'none' : standIn ? 'stand-in' : 'own'}
    >
      {view.state !== 'ready' && (
        <div className={`art__card${wide ? ' art__card--wide' : ''}`} aria-hidden="true">
          {wide && ratio === 'still' && (glyph === 'film' ? <Clapperboard className="art__glyph" size={22} strokeWidth={1.6} /> : <Tv className="art__glyph" size={22} strokeWidth={1.6} />)}
          {showText && (
            <>
              <span className="art__card-title title-face">{title}</span>
              {year ? <span className="art__card-year">{year}</span> : null}
            </>
          )}
        </div>
      )}
      {href && view.state !== 'failed' && (
        <img
          key={href}
          src={href}
          alt={alt}
          loading={eager ? 'eager' : 'lazy'}
          decoding="async"
          draggable={false}
          style={{ objectFit: fit }}
          data-seen={created.current.known ? 'true' : undefined}
          onLoad={() => {
            loadedPictures.remember(href);
            setView((v) => (v.state === 'ready' ? v : { ...v, state: 'ready' }));
          }}
          onError={() => {
            loadedPictures.forget(href);
            if (shown) reportBroken(shown);
            setView((v) => afterError(v, candidates, view.index));
          }}
        />
      )}
    </div>
  );
}
