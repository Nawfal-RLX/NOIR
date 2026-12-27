import { Button, SettingRow } from '@/components/ui';
import { useSaveSettings, useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { msToSeconds, secondsToMs } from '../settingsModel';
import { Section, RangeRow, ToggleRow } from '../controls';

export function NotificationsTab() {
  const { settings } = useSettings();
  const save = useSaveSettings();
  const toasts = useToasts();
  const n = settings.notifications;

  return (
    <Section
      title="Notices"
      description="A small notice appears in the corner when NOIR finds something new. It is never a pop-up window, and it never appears over a film that is playing full screen."
    >
      <ToggleRow title="Show notices" hint="Off: new items wait quietly on the Found in your folders page." checked={n.enabled} onChange={(v) => save({ notifications: { enabled: v } })} />
      <RangeRow
        title="How long a notice stays"
        value={msToSeconds(n.durationMs)}
        min={1.5}
        max={15}
        step={0.5}
        format={(v) => `${v} seconds`}
        onCommit={(v) => save({ notifications: { durationMs: secondsToMs(v) } })}
      />
      <ToggleRow title="Show artwork in notices" hint="The poster of the new title, when NOIR has one." checked={n.showArtwork} onChange={(v) => save({ notifications: { showArtwork: v } })} />
      <SettingRow title="See how it looks" hint="Shows a sample notice with your current length. It is only a sample.">
        <Button
          onClick={() =>
            toasts.push({
              key: 'notice-sample',
              title: 'Sample notice',
              body: `This is how NOIR tells you about something new. It closes by itself after ${msToSeconds(n.durationMs)} seconds.`,
              durationMs: n.durationMs,
            })
          }
        >
          Show a sample
        </Button>
      </SettingRow>
    </Section>
  );
}
