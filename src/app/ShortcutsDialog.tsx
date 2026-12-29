import { Dialog } from '@/components/ui';
import { shortcutParts } from '@/services/shortcuts';
import { useSettings } from './settings';

const GROUPS: { title: string; rows: [string[], string][] }[] = [
  {
    title: 'Anywhere',
    rows: [
      [['/'], 'Search'],
      [['?'], 'Show these shortcuts'],
      [['Esc'], 'Close a dialog or leave the search box'],
    ],
  },
  {
    title: 'While playing',
    rows: [
      [['Space'], 'Play or pause'],
      [['←', '→'], 'Seek back or forward'],
      [['Shift', '←/→'], 'Seek by a longer step'],
      [['↑', '↓'], 'Volume'],
      [['M'], 'Mute'],
      [['F'], 'Full screen'],
      [['C'], 'Next subtitle track'],
      [['N', 'P'], 'Next or previous episode'],
      [['[', ']'], 'Slower or faster'],
      [['.'], 'Step one frame, then pause'],
      [['0', '…', '9'], 'Jump to 0 % … 90 % of the film'],
      [['Esc'], 'Leave full screen, then go back'],
    ],
  },
];

export function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  const { settings } = useSettings();
  // the screenshot key is the person's own choice (Settings → Playback), so its row is made from the setting
  const groups = GROUPS.map((g) =>
    g.title === 'While playing'
      ? { ...g, rows: [...g.rows.slice(0, -1), [shortcutParts(settings.screenshot.shortcut), 'Take a screenshot of the film'] as [string[], string], ...g.rows.slice(-1)] }
      : g,
  );
  return (
    <Dialog title="Keyboard shortcuts" onClose={onClose}>
      {groups.map((g) => (
        <section key={g.title} style={{ display: 'grid', gap: 8 }}>
          <h3 style={{ fontSize: 15 }}>{g.title}</h3>
          <dl className="kv">
            {g.rows.map(([keys, what]) => (
              <div key={what} style={{ display: 'contents' }}>
                <dt style={{ display: 'flex', gap: 4 }}>
                  {keys.map((k) => (
                    <kbd key={k}>{k}</kbd>
                  ))}
                </dt>
                <dd>{what}</dd>
              </div>
            ))}
          </dl>
        </section>
      ))}
    </Dialog>
  );
}
