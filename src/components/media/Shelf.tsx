import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { ChevronLeft, ChevronRight } from 'lucide-react';
import { IconButton } from '@/components/ui';

/** A titled row of cards that scrolls sideways. */
export function Shelf({ title, action, children, id }: { title: string; action?: ReactNode; children: ReactNode; id?: string }) {
  const track = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ start: true, end: true });

  const measure = useCallback(() => {
    const el = track.current;
    if (!el) return;
    setEdges({ start: el.scrollLeft <= 4, end: el.scrollLeft + el.clientWidth >= el.scrollWidth - 4 });
  }, []);

  useEffect(() => {
    measure();
    const el = track.current;
    if (!el) return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [measure, children]);

  const page = (dir: 1 | -1) => {
    const el = track.current;
    if (el) el.scrollBy({ left: dir * el.clientWidth * 0.85, behavior: 'smooth' });
  };

  return (
    <section className="shelf" aria-labelledby={id ? `${id}-title` : undefined}>
      <header className="shelf__head">
        <h2 id={id ? `${id}-title` : undefined}>{title}</h2>
        {action}
      </header>
      <div className="shelf__frame">
        {!edges.start && (
          <IconButton label="Scroll left" solid round className="shelf__arrow shelf__arrow--left" onClick={() => page(-1)} tip={false}>
            <ChevronLeft size={20} />
          </IconButton>
        )}
        <div className="shelf__track" ref={track} onScroll={measure}>
          {children}
        </div>
        {!edges.end && (
          <IconButton label="Scroll right" solid round className="shelf__arrow shelf__arrow--right" onClick={() => page(1)} tip={false}>
            <ChevronRight size={20} />
          </IconButton>
        )}
      </div>
    </section>
  );
}
