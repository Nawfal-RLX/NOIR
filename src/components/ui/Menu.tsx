import { useEffect, useRef, useState, type ReactNode } from 'react';

/** A small popover menu opened by a trigger button; closes on outside click, Escape or choice. */
export function Menu({
  trigger,
  children,
  align = 'end',
  placement = 'down',
  onOpenChange,
}: {
  trigger: (props: { open: boolean; toggle: () => void; ref: React.RefObject<HTMLButtonElement | null> }) => ReactNode;
  children: (close: () => void) => ReactNode;
  align?: 'start' | 'end';
  /** Which side of the trigger the menu opens on. */
  placement?: 'down' | 'up';
  /** Told whenever the menu opens or closes (the player keeps its controls up while one is open). */
  onOpenChange?: (open: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLSpanElement>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const notify = useRef(onOpenChange);
  notify.current = onOpenChange;
  useEffect(() => {
    notify.current?.(open);
    // a menu that unmounts while open (the page changes under it) must not leave its owner waiting
    return () => {
      if (open) notify.current?.(false);
    };
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (wrap.current && !wrap.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setOpen(false);
        btn.current?.focus();
      }
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);
  return (
    <span ref={wrap} style={{ position: 'relative', display: 'inline-flex' }}>
      {trigger({ open, toggle: () => setOpen((o) => !o), ref: btn })}
      {open && (
        <div className="menu" role="menu" style={{ [placement === 'up' ? 'bottom' : 'top']: 'calc(100% + 8px)', [align === 'end' ? 'right' : 'left']: 0 }}>
          {children(() => setOpen(false))}
        </div>
      )}
    </span>
  );
}

export function MenuItem({
  onClick,
  children,
  checked,
  danger,
  disabled,
}: {
  onClick: () => void;
  children: ReactNode;
  checked?: boolean;
  danger?: boolean;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      className="menu__item"
      role={checked === undefined ? 'menuitem' : 'menuitemradio'}
      aria-checked={checked}
      disabled={disabled}
      style={danger ? { color: 'var(--danger)' } : undefined}
      onClick={onClick}
    >
      {children}
    </button>
  );
}
