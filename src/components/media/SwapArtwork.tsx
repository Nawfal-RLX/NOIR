import { useEffect, useState, type ComponentProps } from 'react';
import { Artwork } from './Artwork';

type ArtProps = Omit<ComponentProps<typeof Artwork>, 'onSettled'>;

interface SwapProps extends ArtProps {
  /** Class of the box that holds both pictures (the one on screen and, for a moment, the one it replaces). */
  boxClassName?: string;
}

/** The new picture is shown at once if it has not reported after this long: a slow picture never holds the old one back for good. */
const WAIT_MS = 900;
/** The old picture is dropped once the new one has faded in (the fade itself is in the stylesheet). */
const DROP_MS = 300;

interface Layer {
  signature: string;
  art: ArtProps;
}

/** What makes a picture "another": the pictures asked for, in order. */
const signatureOf = (p: ArtProps) => [p.src ?? '', ...(p.fallbacks ?? [])].join('|');

/**
 * An `Artwork` that cross-fades when it is given another picture: the new one loads beside the old one,
 * and fades in over it as soon as it is there. So a season's poster replaces the series' without a flash
 * of the placeholder card between the two. Nothing but opacity moves (no blur, no scaling), which is as
 * cheap as animation gets. The first picture of a page is shown the way `Artwork` always shows it.
 *
 * Each picture keeps its own `Artwork` (keyed by what it shows) for as long as it is on screen, so the
 * old one is never loaded a second time while it fades out.
 */
export function SwapArtwork({ boxClassName, ...art }: SwapProps) {
  const signature = signatureOf(art);
  const [current, setCurrent] = useState<Layer>({ signature, art });
  // the picture being replaced, kept under the new one for the length of the fade
  const [leaving, setLeaving] = useState<Layer | null>(null);
  // the picture whose load was last reported: the one on top fades in once it is the current one
  const [settled, setSettled] = useState(signature);

  if (current.signature !== signature) {
    setLeaving(current);
    setCurrent({ signature, art });
  }
  const under = leaving && leaving.signature !== signature ? leaving : null;
  const entered = settled === signature;

  // the old picture goes once the new one has faded in
  useEffect(() => {
    if (!under || !entered) return;
    const t = window.setTimeout(() => setLeaving(null), DROP_MS);
    return () => window.clearTimeout(t);
  }, [under, entered]);
  // a picture that never reports (it is slow, or the window is hidden) does not hold the old one for ever
  useEffect(() => {
    if (!under) return;
    const t = window.setTimeout(() => setSettled(signature), WAIT_MS);
    return () => window.clearTimeout(t);
  }, [under, signature]);

  return (
    <div className={`swap${boxClassName ? ` ${boxClassName}` : ''}`}>
      {under && (
        <div key={under.signature} className="swap__layer swap__layer--under" aria-hidden="true">
          <Artwork {...under.art} />
        </div>
      )}
      <div key={signature} className="swap__layer swap__layer--over" data-entering={!entered}>
        <Artwork {...art} onSettled={() => setSettled(signature)} />
      </div>
    </div>
  );
}
