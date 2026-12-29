import { useEffect, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import { Heart, Info, Play } from 'lucide-react';
import { IconButton } from '@/components/ui';
import { api } from '@/services/api';
import type { HeroItem, ResumeTarget } from '@/types/api';
import { categoryLabel, episodeLabel, formatClock, isEpisodic, titleLength } from '@/services/format';
import { SwapArtwork } from './SwapArtwork';

/** What the primary button says, from where the viewer left off. */
export function resumeLabel(t: ResumeTarget, episodic: boolean): string {
  const ep = episodeLabel(t.episode.season, t.episode.number);
  switch (t.kind) {
    case 'resume':
      return episodic ? `Resume ${ep}` : 'Resume';
    case 'next':
      return `Play ${ep}`;
    case 'start':
      return episodic ? `Start with ${ep}` : 'Play';
    case 'restart':
      return episodic ? 'Watch again' : 'Watch again';
  }
}

const ROTATE_MS = 9000;

/**
 * The first thing on Home: the title most worth opening, in a letterboxed frame lit by
 * a slatted beam. The beam sweeps in once when the page opens; it is the only motion
 * on the page that nobody asked for.
 */
export function Hero({ items }: { items: HeroItem[] }) {
  const [index, setIndex] = useState(0);
  const [hold, setHold] = useState(false);
  const box = useRef<HTMLElement>(null);

  useEffect(() => setIndex((i) => (i >= items.length ? 0 : i)), [items.length]);
  useEffect(() => {
    if (items.length < 2 || hold) return;
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    if (document.documentElement.dataset.motion === 'reduced') return;
    const t = window.setInterval(() => {
      if (!document.hidden) setIndex((i) => (i + 1) % items.length);
    }, ROTATE_MS);
    return () => window.clearInterval(t);
  }, [items.length, hold]);

  const item = items[index];
  if (!item) return null;
  const m = item.media;
  const episodic = isEpisodic(m.category);

  return (
    <section
      ref={box}
      className="hero grain"
      aria-roledescription="carousel"
      aria-label="Featured"
      onMouseEnter={() => setHold(true)}
      onMouseLeave={() => setHold(false)}
      onFocus={() => setHold(true)}
      onBlur={() => setHold(false)}
    >
      {/* the next picture fades in over the one on screen: the frame never goes dark between two titles */}
      <SwapArtwork
        boxClassName="hero__art swap--fill"
        src={m.backdrop ?? m.poster}
        fallbacks={[m.poster]}
        title={m.title}
        ratio="backdrop"
        eager
        alt=""
        className="hero__image"
      />
      <div className="hero__shade" aria-hidden="true" />
      <div className="blinds hero__blinds" aria-hidden="true" />
      <div className="hero__beam" aria-hidden="true" />

      <div className="hero__content" aria-live="polite" key={`c${m.id}`}>
        <h1 className="hero__title title-face" data-length={titleLength(m.title)} title={m.title}>
          {m.title}
        </h1>
        <div className="meta-row">
          {m.year && <span>{m.year}</span>}
          <span>{categoryLabel(m.category)}</span>
          {m.rating != null && m.rating > 0 && <span className="num">{m.rating.toFixed(1)} rating</span>}
          {item.genres.slice(0, 3).map((g) => (
            <span key={g}>{g}</span>
          ))}
        </div>
        {item.description && (
          <p className="hero__text clamp-3" title={item.description}>
            {item.description}
          </p>
        )}
        <div className="hero__actions">
          {item.resume && (
            <Link to={`/watch/${item.resume.episode.episodeId}`} className="btn btn--primary btn--large">
              <Play size={18} fill="currentColor" aria-hidden="true" />
              {resumeLabel(item.resume, episodic)}
              {item.resume.kind === 'resume' && item.resume.durationSeconds != null && (
                <span className="hero__left num">{formatClock(Math.max(0, item.resume.durationSeconds - item.resume.positionSeconds))} left</span>
              )}
            </Link>
          )}
          <Link to={`/media/${m.id}`} className="btn btn--large">
            <Info size={18} aria-hidden="true" /> Details
          </Link>
          <IconButton
            label={m.favorite ? 'Remove from favorites' : 'Add to favorites'}
            solid
            large
            aria-pressed={m.favorite}
            onClick={() => void api.setFavorite(m.id, !m.favorite)}
          >
            <Heart size={20} fill={m.favorite ? 'currentColor' : 'none'} />
          </IconButton>
        </div>
      </div>

      {items.length > 1 && (
        <div className="hero__pager" role="group" aria-label="Choose a featured title">
          {items.map((it, i) => (
            <button
              key={it.media.id}
              type="button"
              className="hero__dot"
              aria-label={`Show ${it.media.title}`}
              aria-current={i === index}
              onClick={() => setIndex(i)}
            />
          ))}
        </div>
      )}
    </section>
  );
}

