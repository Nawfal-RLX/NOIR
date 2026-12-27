import { memo, useEffect, useMemo, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { useQueryClient } from '@tanstack/react-query';
import { ArrowLeft, CircleCheck, ShieldCheck, Trash2 } from 'lucide-react';
import { Artwork } from '@/components/media/Artwork';
import { Badge, Banner, Button, Checkbox, Dialog, EmptyState, Skeleton } from '@/components/ui';
import { useToasts } from '@/app/toasts';
import { refreshLibraryQueries, useMissingMedia } from '@/hooks/queries';
import { api } from '@/services/api';
import { plural } from '@/services/format';
import type { MissingMediaItem } from '@/types/api';
import {
  KIND_LABEL,
  NOTHING,
  checkState,
  chosen,
  consequences,
  describeFacts,
  describeOutcome,
  groupByCategory,
  previewTitles,
  pruned,
  selectAll,
  setMany,
  setSelected,
  type Selection,
} from './missingModel';

const NO_ITEMS: MissingMediaItem[] = [];

/** One missing title: a checkbox, its poster, and what it is. The whole row is the checkbox's label. */
const Row = memo(function Row({ item, selected, onToggle }: { item: MissingMediaItem; selected: boolean; onToggle: (id: number, on: boolean) => void }) {
  const facts = describeFacts(item);
  return (
    <li className="mrow" data-selected={selected || undefined} data-testid="missing-row" data-id={item.id}>
      <label className="mrow__label">
        <span className="check">
          <input type="checkbox" checked={selected} onChange={(e) => onToggle(item.id, e.target.checked)} aria-label={`Select ${item.title}`} />
        </span>
        <span className="mrow__poster">
          <Artwork src={item.poster} title={item.title} year={item.year} ratio="poster" compact />
        </span>
        <span className="mrow__text">
          <span className="mrow__title">
            {item.title}
            {item.year ? <span className="muted"> ({item.year})</span> : null}
          </span>
          <span className="mrow__badges">
            <Badge>{KIND_LABEL[item.category]}</Badge>
            <Badge tone="warn">Files missing</Badge>
            {!item.libraryFolderAvailable && <Badge tone="danger">Library folder unavailable</Badge>}
            {item.favorite && <Badge tone="accent">Favorite</Badge>}
          </span>
          <span className="mrow__path" title={item.folderPath}>
            {item.folderPath}
          </span>
          {facts && <span className="mrow__facts">{facts}</span>}
        </span>
      </label>
    </li>
  );
});

function ConfirmDialog({
  selected,
  busy,
  onCancel,
  onConfirm,
}: {
  selected: MissingMediaItem[];
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const facts = consequences(selected);
  const names = previewTitles(selected);
  const count = plural(facts.titles, 'item');
  return (
    <Dialog
      title={`Delete ${count} permanently?`}
      onClose={onCancel}
      dismissible={!busy}
      footer={
        <>
          <Button onClick={onCancel} disabled={busy} data-autofocus>
            Cancel
          </Button>
          <Button variant="danger" className="mm-confirm__go" icon={<Trash2 size={16} aria-hidden="true" />} busy={busy} onClick={onConfirm}>
            Delete {count} permanently
          </Button>
        </>
      }
    >
      <div className="mm-confirm" data-testid="missing-confirm">
        <p>
          You are about to permanently remove <strong>{count}</strong> from NOIR. <strong>This cannot be undone.</strong>
        </p>
        <ul className="mm-confirm__titles" aria-label="Items that will be deleted">
          {names.shown.map((n) => (
            <li key={n}>{n}</li>
          ))}
          {names.more > 0 && <li className="muted">and {plural(names.more, 'more item')}</li>}
        </ul>
        <div>
          <p className="mm-confirm__lead">For each of them NOIR deletes:</p>
          <ul className="mm-confirm__list">
            <li>its library entry, seasons and episodes, with the episode titles</li>
            <li>the TMDB and AniList details saved for it</li>
            <li>its cached posters, backdrops, banners and episode pictures (only the ones no other title uses)</li>
            <li>your watch history and playback progress, and its favorite mark</li>
            <li>its file records</li>
          </ul>
        </div>
        <p className="mm-confirm__safe">
          <ShieldCheck size={18} aria-hidden="true" />
          <span>Your video files and folders are never deleted, and no other title loses anything.</span>
        </p>
        {facts.titlesWithHistory > 0 && (
          <Banner tone="warn">
            {plural(facts.titlesWithHistory, 'of these titles has', 'of these titles have')} watch history ({plural(facts.watched, 'watched episode')}) that will be lost
            {facts.favorites > 0 ? `, and ${plural(facts.favorites, 'favorite mark')}` : ''}.
          </Banner>
        )}
        {facts.unreachable > 0 && (
          <Banner tone="warn" title="Some of these may only be on a drive that is not connected">
            {plural(facts.unreachable, 'title')} belong to a library folder NOIR cannot read right now ({facts.unreachableFolders.join(', ')}). If that drive is just unplugged, reconnect it instead: the titles come
            back by themselves on the next scan.
          </Banner>
        )}
      </div>
    </Dialog>
  );
}

export function MissingMediaPage() {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const toasts = useToasts();
  const list = useMissingMedia();
  const items = list.data ?? NO_ITEMS;
  const groups = useMemo(() => groupByCategory(items), [items]);

  const [selection, setSelection] = useState<Selection>(NOTHING);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);

  // after a refresh (a drive came back, something was removed) the selection only names what is still listed
  useEffect(() => {
    setSelection((s) => pruned(s, items));
  }, [items]);

  const picked = useMemo(() => chosen(selection, items), [selection, items]);
  const unreachable = useMemo(() => consequences(items), [items]);
  const onToggle = useMemo(() => (id: number, on: boolean) => setSelection((s) => setSelected(s, id, on)), []);
  const back = () => navigate('/settings/missing');

  const remove = async () => {
    const ids = picked.map((i) => i.id);
    if (ids.length === 0) return;
    setBusy(true);
    try {
      const report = await api.purgeMissingMedia(ids);
      const outcome = describeOutcome(report);
      toasts.push({ key: 'missing-purge', tone: outcome.tone, title: outcome.title, body: outcome.body, durationMs: 9000 });
      setSelection((s) => setMany(s, report.removedIds, false));
    } catch (e) {
      toasts.push({
        key: 'missing-purge',
        tone: 'error',
        title: 'Could not remove the selected items',
        body: e instanceof Error ? e.message : undefined,
        durationMs: 9000,
      });
    } finally {
      setBusy(false);
      setConfirming(false);
      // the screens that show the library (and this list) are redrawn from what is really there now
      refreshLibraryQueries(qc);
    }
  };

  const everything = checkState(selection, items) === 'all';
  const nothing = selection.size === 0;

  return (
    <div className="page page__pad mm" data-testid="missing-page">
      <header className="mm__head">
        <Button variant="ghost" icon={<ArrowLeft size={16} aria-hidden="true" />} onClick={back}>
          Settings
        </Button>
        <div>
          <h1 className="page-title">Manage Missing Media</h1>
          <p className="muted">
            Titles whose folders were deleted or can't be reached stay in your library, marked <strong>Files missing</strong>. Pick the ones you no longer want and remove them from NOIR for good. Your video files are never
            touched.
          </p>
        </div>
      </header>

      {list.isPending ? (
        <div className="mm__loading" aria-busy="true" aria-label="Loading missing titles">
          <Skeleton height={86} />
          <Skeleton height={86} />
          <Skeleton height={86} />
        </div>
      ) : list.isError ? (
        <Banner
          tone="danger"
          title="Could not read the missing titles"
          action={
            <Button size="small" onClick={() => void list.refetch()}>
              Try again
            </Button>
          }
        >
          {list.error instanceof Error ? list.error.message : 'The library engine did not answer.'}
        </Banner>
      ) : items.length === 0 ? (
        <EmptyState icon={<CircleCheck size={28} />} title="Nothing is missing" action={<Button onClick={back}>Back to Settings</Button>}>
          Every title in your library has its files. Titles whose folders disappear will be listed here.
        </EmptyState>
      ) : (
        <>
          {unreachable.unreachable > 0 && (
            <Banner tone="warn" title="Some titles may only be on a drive that is not connected">
              {plural(unreachable.unreachable, 'title')} belong to a library folder NOIR cannot read right now ({unreachable.unreachableFolders.join(', ')}). If that drive is just unplugged, reconnect it instead of deleting:
              the titles come back by themselves on the next scan.
            </Banner>
          )}

          <div className="mm__bar" role="toolbar" aria-label="Selection">
            <div className="mm__bar-left">
              <Button size="small" onClick={() => setSelection(selectAll(items))} disabled={everything || busy}>
                Select All
              </Button>
              <Button size="small" onClick={() => setSelection(NOTHING)} disabled={nothing || busy}>
                Deselect All
              </Button>
              <span className="mm__count" aria-live="polite" data-testid="missing-count">
                {nothing ? `${plural(items.length, 'title')} missing` : `${selection.size.toLocaleString()} of ${items.length.toLocaleString()} selected`}
              </span>
            </div>
            <Button
              variant="danger"
              size="large"
              className="mm__delete"
              icon={<Trash2 size={18} aria-hidden="true" />}
              disabled={nothing || busy}
              onClick={() => setConfirming(true)}
              data-testid="missing-delete"
            >
              Delete Selected{nothing ? '' : ` (${selection.size.toLocaleString()})`}
            </Button>
          </div>

          <div className="mm__groups">
            {groups.map((g) => {
              const state = checkState(selection, g.items);
              return (
                <section key={g.category} className="mm__group" aria-label={g.label} data-testid="missing-group">
                  <header className="mm__group-head">
                    <h2>
                      {g.label} <span className="muted">· {g.items.length.toLocaleString()}</span>
                    </h2>
                    <Checkbox
                      checked={state === 'all'}
                      indeterminate={state === 'some'}
                      onChange={(on) =>
                        setSelection((s) =>
                          setMany(
                            s,
                            g.items.map((i) => i.id),
                            on,
                          ),
                        )
                      }
                    >
                      <span className="mm__group-all">
                        Select all<span className="sr-only"> {g.label}</span>
                      </span>
                    </Checkbox>
                  </header>
                  <ul className="mrows">
                    {g.items.map((item) => (
                      <Row key={item.id} item={item} selected={selection.has(item.id)} onToggle={onToggle} />
                    ))}
                  </ul>
                </section>
              );
            })}
          </div>
        </>
      )}

      {confirming && <ConfirmDialog selected={picked} busy={busy} onCancel={() => !busy && setConfirming(false)} onConfirm={() => void remove()} />}
    </div>
  );
}
