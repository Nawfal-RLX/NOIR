import { useEffect, useRef, useState } from 'react';
import { keepPreviousData, useQuery } from '@tanstack/react-query';
import { ArrowUp, ChevronRight, Folder, FolderOpen, HardDrive, House, Lock } from 'lucide-react';
import { Banner, Button, Checkbox, Dialog, Input } from '@/components/ui';
import { api } from '@/services/api';
import { isDesktop, transport } from '@/services/transport';
import { FolderPreview } from './FolderPreview';

/** `/home/me/Videos` -> [/, home, me, Videos], each with the path that leads to it. */
export function breadcrumbs(path: string): { label: string; path: string }[] {
  const windows = /^[A-Za-z]:[\\/]/.test(path) || path.includes('\\');
  const sep = windows ? '\\' : '/';
  const parts = path.split(/[\\/]/).filter(Boolean);
  const out: { label: string; path: string }[] = [];
  let acc = windows ? '' : '';
  if (!windows) out.push({ label: '/', path: '/' });
  for (const part of parts) {
    acc = windows ? (acc ? `${acc}${sep}${part}` : `${part}${sep}`) : `${acc}/${part}`;
    out.push({ label: part, path: acc });
  }
  return out;
}

export interface FolderChooserProps {
  /** The folder that is chosen right now (highlighted in the list). */
  value: string | null;
  onChange: (path: string | null) => void;
}

/**
 * Browse the computer's folders and pick one. It works the same in the desktop
 * application and in a browser, because the engine does the listing; the desktop app
 * additionally offers the operating system's own dialog.
 */
export function FolderChooser({ value, onChange }: FolderChooserProps) {
  const [at, setAt] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  const [typed, setTyped] = useState('');
  const list = useRef<HTMLDivElement>(null);

  const q = useQuery({
    queryKey: ['fs', at, hidden],
    queryFn: () => api.listDir(at, hidden),
    retry: false,
    placeholderData: keepPreviousData,
  });
  const listing = q.data;
  useEffect(() => {
    if (listing) setTyped(listing.path);
  }, [listing]);

  const go = (path: string | null) => {
    setAt(path);
  };

  const focusRow = (i: number) => {
    const rows = list.current?.querySelectorAll<HTMLElement>('[role="option"]');
    rows?.[Math.max(0, Math.min((rows?.length ?? 1) - 1, i))]?.focus();
  };
  const onKey = (e: React.KeyboardEvent) => {
    const rows = [...(list.current?.querySelectorAll<HTMLElement>('[role="option"]') ?? [])];
    const i = rows.indexOf(document.activeElement as HTMLElement);
    if (e.key === 'ArrowDown') (e.preventDefault(), focusRow(i + 1));
    else if (e.key === 'ArrowUp') (e.preventDefault(), focusRow(i - 1));
    else if (e.key === 'Home') (e.preventDefault(), focusRow(0));
    else if (e.key === 'End') (e.preventDefault(), focusRow(rows.length - 1));
    else if (e.key === 'Backspace' && listing?.parent) (e.preventDefault(), go(listing.parent));
  };

  const error = q.error instanceof Error ? q.error.message : null;

  return (
    <div className="chooser">
      <div className="chooser__bar">
        <button type="button" className="icon-btn icon-btn--solid" aria-label="Up one folder" data-tip="Up one folder" disabled={!listing?.parent} onClick={() => listing?.parent && go(listing.parent)}>
          <ArrowUp size={17} />
        </button>
        <form
          className="chooser__path"
          onSubmit={(e) => {
            e.preventDefault();
            if (typed.trim()) go(typed.trim());
          }}
        >
          <Input value={typed} onChange={(e) => setTyped(e.target.value)} aria-label="Folder path" spellCheck={false} className="input--mono" />
          <Button type="submit" size="small">
            Go
          </Button>
        </form>
        {isDesktop() && (
          <Button
            size="small"
            onClick={async () => {
              const picked = await transport.pickFolder();
              if (picked) {
                go(picked);
                onChange(picked);
              }
            }}
          >
            Browse with your system
          </Button>
        )}
      </div>

      {listing && listing.shortcuts.length > 0 && (
        <div className="chooser__shortcuts" role="group" aria-label="Places">
          {listing.shortcuts.map((s) => (
            <button key={s.path} type="button" className="chip" aria-pressed={listing.path === s.path} onClick={() => go(s.path)}>
              {/^(home|~)/i.test(s.label) ? <House size={13} aria-hidden="true" /> : <HardDrive size={13} aria-hidden="true" />}
              {s.label}
            </button>
          ))}
        </div>
      )}

      {listing && (
        <nav className="chooser__crumbs" aria-label="Where you are">
          {breadcrumbs(listing.path).map((c, i, all) => (
            <span key={c.path} className="chooser__crumb">
              <button type="button" title={c.label} onClick={() => go(c.path)} aria-current={i === all.length - 1 ? 'location' : undefined}>
                {c.label}
              </button>
              {i < all.length - 1 && <ChevronRight size={13} aria-hidden="true" />}
            </span>
          ))}
        </nav>
      )}

      {error && (
        <Banner tone="warn" title="That folder cannot be opened">
          {error} Check the spelling, or pick another place.
        </Banner>
      )}

      <div className="chooser__list" ref={list} role="listbox" aria-label="Folders" aria-busy={q.isFetching} onKeyDown={onKey}>
        {listing && listing.entries.length === 0 && !error && <p className="chooser__empty quiet">No folders in here.</p>}
        {listing?.entries.map((e, i) => {
          const on = value === e.path;
          return (
            <div
              key={e.path}
              role="option"
              aria-selected={on}
              tabIndex={on || (!value && i === 0) ? 0 : -1}
              className="chooser__row"
              data-on={on}
              data-unreadable={!e.readable}
              onClick={() => e.readable && onChange(e.path)}
              onDoubleClick={() => e.readable && go(e.path)}
              onKeyDown={(ev) => {
                if (ev.key === 'Enter' && e.readable) (ev.preventDefault(), go(e.path));
                else if (ev.key === ' ' && e.readable) (ev.preventDefault(), onChange(e.path));
              }}
            >
              {on ? <FolderOpen size={17} aria-hidden="true" /> : <Folder size={17} aria-hidden="true" />}
              <span className="truncate" title={e.name}>
                {e.name}
              </span>
              {!e.readable ? (
                <span className="chooser__lock quiet">
                  <Lock size={13} aria-hidden="true" /> No access
                </span>
              ) : (
                <button type="button" className="icon-btn chooser__open" tabIndex={-1} aria-label={`Open ${e.name}`} onClick={(ev) => (ev.stopPropagation(), go(e.path))}>
                  <ChevronRight size={16} />
                </button>
              )}
            </div>
          );
        })}
      </div>
      {listing?.truncated && <p className="quiet chooser__note">Only the first folders are listed. Type the path above to go straight to the one you want.</p>}

      <div className="chooser__foot">
        <Checkbox checked={hidden} onChange={setHidden}>
          Show hidden folders
        </Checkbox>
        {listing && (
          <Button size="small" onClick={() => onChange(listing.path)} disabled={value === listing.path}>
            Choose this folder
          </Button>
        )}
      </div>
    </div>
  );
}

/** The chooser in a dialog, with a preview of what NOIR would find in the chosen folder. */
export function FolderChooserDialog({
  title = 'Add a media folder',
  confirmLabel = 'Add folder',
  onChoose,
  onClose,
}: {
  title?: string;
  confirmLabel?: string;
  onChoose: (path: string) => void | Promise<void>;
  onClose: () => void;
}) {
  const [value, setValue] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog
      title={title}
      size="wide"
      onClose={onClose}
      footer={
        <>
          <span className="spacer" title={value ?? undefined}>
            {value ?? 'No folder chosen yet'}
          </span>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            disabled={!value}
            busy={busy}
            onClick={async () => {
              if (!value) return;
              setBusy(true);
              try {
                await onChoose(value);
              } finally {
                setBusy(false);
              }
            }}
          >
            {confirmLabel}
          </Button>
        </>
      }
    >
      <div className="chooser-dialog">
        <FolderChooser value={value} onChange={setValue} />
        <FolderPreview path={value} />
      </div>
    </Dialog>
  );
}
