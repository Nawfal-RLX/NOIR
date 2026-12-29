import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { useScrollParent } from '@/app/shell/Shell';

interface VirtualGridProps<T> {
  items: T[];
  /** Total number of items on the server (more pages may follow). */
  total: number;
  getKey: (item: T) => string | number;
  render: (item: T) => ReactNode;
  /** Called when the end of the loaded items comes into view. */
  onEndReached?: () => void;
  /** Smallest card width in px; the grid fills the width with as many as fit. */
  minCard?: number;
  gap?: number;
  /** Height of the caption under the picture, in px. */
  captionHeight?: number;
  /** Width / height of the picture. */
  aspect?: number;
  label: string;
}

/**
 * A grid that only draws the rows in view. It scrolls with the page (the shell's main
 * area), so the toolbar above it scrolls away like any other content.
 */
export function VirtualGrid<T>({
  items,
  total,
  getKey,
  render,
  onEndReached,
  minCard = 160,
  gap = 22,
  captionHeight = 58,
  aspect = 2 / 3,
  label,
}: VirtualGridProps<T>) {
  const scrollRef = useScrollParent();
  const host = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [margin, setMargin] = useState(0);

  useLayoutEffect(() => {
    const el = host.current;
    if (!el) return;
    const measure = () => {
      setWidth(el.clientWidth);
      const parent = scrollRef.current;
      if (parent) setMargin(el.getBoundingClientRect().top - parent.getBoundingClientRect().top + parent.scrollTop);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    if (scrollRef.current) ro.observe(scrollRef.current);
    return () => ro.disconnect();
  }, [scrollRef]);

  const columns = Math.max(1, Math.floor((width + gap) / (minCard + gap)));
  const cardWidth = columns > 0 && width > 0 ? (width - gap * (columns - 1)) / columns : minCard;
  const rowHeight = Math.round(cardWidth / aspect + captionHeight + gap);
  const rowCount = Math.ceil(Math.max(total, items.length) / columns);

  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => rowHeight,
    overscan: 3,
    scrollMargin: margin,
  });

  useEffect(() => {
    virtualizer.measure();
  }, [rowHeight, columns, virtualizer]);

  const virtualRows = virtualizer.getVirtualItems();
  const lastRow = virtualRows[virtualRows.length - 1]?.index ?? -1;
  const loadedRows = Math.ceil(items.length / columns);
  useEffect(() => {
    if (onEndReached && items.length < total && lastRow >= loadedRows - 2) onEndReached();
  }, [lastRow, loadedRows, items.length, total, onEndReached]);

  const rows = useMemo(
    () =>
      virtualRows.map((row) => {
        const slice = items.slice(row.index * columns, row.index * columns + columns);
        return { row, slice };
      }),
    [virtualRows, items, columns],
  );

  return (
    <div ref={host} className="vgrid" role="list" aria-label={label} style={{ height: virtualizer.getTotalSize() }}>
      {rows.map(({ row, slice }) => (
        <div
          key={row.key}
          className="vgrid__row"
          style={{
            height: row.size - gap,
            transform: `translateY(${row.start - virtualizer.options.scrollMargin}px)`,
            gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
            gap,
          }}
        >
          {slice.map((item) => (
            <div key={getKey(item)} role="listitem">
              {render(item)}
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}
