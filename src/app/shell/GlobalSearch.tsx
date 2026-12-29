import { useEffect, useId, useMemo, useRef, useState, type Ref } from 'react';
import { useNavigate } from 'react-router-dom';
import { SearchInput } from '@/components/ui';
import { Artwork } from '@/components/media/Artwork';
import { useSearch } from '@/hooks/queries';
import { categoryLabel, episodeLabel } from '@/services/format';
import type { SearchHit } from '@/types/api';

/** What a hit is, under its title: the episode that matched, or the kind of title and its year. */
function hitSub(h: SearchHit): string {
  return h.episode
    ? `${episodeLabel(h.episode.season, h.episode.number)}${h.episode.title ? `: ${h.episode.title}` : ''}`
    : [categoryLabel(h.media.category), h.media.year].filter(Boolean).join(', ');
}

/** All of it, for whoever the lines are too short for. */
const hitText = (h: SearchHit) => `${h.media.title} — ${hitSub(h)}`;

/** The search box of the top bar: results appear as you type, Enter opens the full list. */
export function GlobalSearch({ inputRef }: { inputRef: Ref<HTMLInputElement> }) {
  const navigate = useNavigate();
  const listId = useId();
  const wrap = useRef<HTMLDivElement>(null);
  const [text, setText] = useState('');
  const [debounced, setDebounced] = useState('');
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(-1);

  useEffect(() => {
    const t = window.setTimeout(() => setDebounced(text), 180);
    return () => window.clearTimeout(t);
  }, [text]);

  const { data } = useSearch(debounced, 7);
  const hits = useMemo(() => (debounced.trim() ? (data ?? []) : []), [data, debounced]);

  useEffect(() => setActive(-1), [hits]);
  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (wrap.current && !wrap.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, []);

  const go = (path: string) => {
    setOpen(false);
    setText('');
    setDebounced('');
    (document.activeElement as HTMLElement | null)?.blur();
    navigate(path);
  };
  const submit = () => {
    const q = text.trim();
    if (!q) return;
    const hit = active >= 0 ? hits[active] : undefined;
    go(hit ? `/media/${hit.media.id}` : `/search?q=${encodeURIComponent(q)}`);
  };

  const expanded = open && hits.length > 0;
  return (
    <div
      className="gsearch"
      ref={wrap}
      onFocus={() => setOpen(true)}
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          setOpen(false);
          (e.target as HTMLElement).blur();
        } else if (e.key === 'ArrowDown' && hits.length) {
          e.preventDefault();
          setOpen(true);
          setActive((a) => (a + 1) % hits.length);
        } else if (e.key === 'ArrowUp' && hits.length) {
          e.preventDefault();
          setActive((a) => (a <= 0 ? hits.length - 1 : a - 1));
        }
      }}
      role="combobox"
      aria-expanded={expanded}
      aria-haspopup="listbox"
      aria-controls={listId}
    >
      <SearchInput
        value={text}
        onChange={(v) => {
          setText(v);
          setOpen(true);
        }}
        placeholder="Search your library"
        label="Search your library"
        inputRef={inputRef}
        onSubmit={submit}
      />
      {expanded && (
        <ul className="gsearch__list" id={listId} role="listbox" aria-label="Search results">
          {hits.map((h, i) => (
            <li key={`${h.media.id}-${h.episode?.episodeId ?? 0}`} role="option" aria-selected={i === active}>
              <button
                type="button"
                className="gsearch__item"
                data-active={i === active}
                title={hitText(h)}
                data-full={hitText(h)}
                onClick={() => go(`/media/${h.media.id}`)}
              >
                <Artwork src={h.media.poster} title={h.media.title} ratio="poster" className="gsearch__art" compact />
                <span className="gsearch__text">
                  <strong className="truncate">{h.media.title}</strong>
                  <span className="muted truncate">{hitSub(h)}</span>
                </span>
              </button>
            </li>
          ))}
          <li role="presentation">
            <button type="button" className="gsearch__all" onClick={() => go(`/search?q=${encodeURIComponent(text.trim())}`)}>
              See all results for “{text.trim()}”
            </button>
          </li>
        </ul>
      )}
    </div>
  );
}
