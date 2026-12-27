import { Banner } from '@/components/ui';
import { useSaveSettings, useSettings } from '@/app/settings';
import { usePlayerStatus } from '@/hooks/queries';
import { SettingRow } from '@/components/ui';
import { DEFAULT_SCREENSHOT_SHORTCUT } from '@/services/shortcuts';
import { Section, NumberRow, RangeRow, SelectRow, TextRow, ToggleRow } from '../controls';
import { ShortcutRecorder } from '../ShortcutRecorder';
import { HARDWARE_DECODING, SCREENSHOT_FORMATS } from '../settingsModel';

const SURFACE_LABEL = {
  native: 'Video is drawn inside the NOIR window.',
  stream: 'Video is drawn by NOIR’s player and shown on the player page.',
  headless: 'No video output on this machine: playback runs without a picture.',
  none: 'No video output is available.',
} as const;

function EngineStatus() {
  const { data, isLoading, isError } = usePlayerStatus();
  if (isLoading) return <p className="muted">Checking the player…</p>;
  if (isError || !data) {
    return (
      <Banner tone="warn" title="The player could not be checked">
        NOIR plays everything with libmpv. Its status could not be read just now.
      </Banner>
    );
  }
  if (!data.available) {
    return (
      <Banner tone="danger" title="libmpv was not found">
        {data.reason ?? 'NOIR could not load libmpv, so nothing can be played yet.'}
        {data.installHint && <span className="sset__hint-block">{data.installHint}</span>}
      </Banner>
    );
  }
  return (
    <>
      <Banner tone="ok" title={`libmpv ${data.version ?? ''} is ready`.replace('  ', ' ')}>
        NOIR plays every file with libmpv. There is no other player involved.
      </Banner>
      <dl className="kv sset__kv">
        {data.libraryPath && (
          <>
            <dt>Library</dt>
            <dd>
              <code>{data.libraryPath}</code>
            </dd>
          </>
        )}
        <dt>Video output</dt>
        <dd>{SURFACE_LABEL[data.surface]}</dd>
        {data.surfaceNote && (
          <>
            <dt>Note</dt>
            <dd>{data.surfaceNote}</dd>
          </>
        )}
      </dl>
    </>
  );
}

export function PlaybackTab() {
  const { settings } = useSettings();
  const save = useSaveSettings();
  const p = settings.player;

  return (
    <>
      <Section title="Player" description="Playback is done by libmpv, inside the engine.">
        <EngineStatus />
      </Section>

      <Section title="Watching">
        <RangeRow
          title="Mark as watched at"
          hint="An episode or film counts as watched once you pass this much of it."
          value={p.watchedThresholdPercent}
          min={50}
          max={100}
          format={(v) => `${v}%`}
          onCommit={(v) => save({ player: { watchedThresholdPercent: v } })}
        />
        <ToggleRow title="Resume where you stopped" hint="Opening something you left half-way continues from that point." checked={p.resumePlayback} onChange={(v) => save({ player: { resumePlayback: v } })} />
        <NumberRow
          title="Ignore the first seconds"
          hint="If you stopped sooner than this, it starts from the beginning instead."
          value={p.resumeMinSeconds}
          min={0}
          max={600}
          unit="seconds"
          onCommit={(v) => save({ player: { resumeMinSeconds: v } })}
        />
        <ToggleRow title="Play the next episode" hint="When an episode ends, the next one starts after a short countdown you can cancel." checked={p.autoplayNext} onChange={(v) => save({ player: { autoplayNext: v } })} />
        <NumberRow
          title="Countdown before the next episode"
          value={p.autoplayCountdownSeconds}
          min={0}
          max={60}
          unit="seconds"
          onCommit={(v) => save({ player: { autoplayCountdownSeconds: v } })}
        />
      </Section>

      <Section title="Picture and sound">
        <SelectRow
          title="Hardware decoding"
          hint="Lets the graphics chip decode video. The safe automatic choice is right for almost everyone. Turn it off if you see glitches."
          value={p.hardwareDecoding}
          options={HARDWARE_DECODING}
          onChange={(v) => save({ player: { hardwareDecoding: v } })}
        />
        <RangeRow
          title="Starting volume"
          hint="Above 100% amplifies quiet films."
          value={p.volume}
          min={0}
          max={130}
          format={(v) => `${v}%`}
          onCommit={(v) => save({ player: { volume: v } })}
        />
        <ToggleRow title="Start muted" checked={p.muted} onChange={(v) => save({ player: { muted: v } })} />
        <NumberRow title="Short skip" hint="The left and right arrow keys." value={p.seekStepSeconds} min={1} max={120} unit="seconds" onCommit={(v) => save({ player: { seekStepSeconds: v } })} />
        <NumberRow title="Long skip" hint="Shift with the arrow keys." value={p.seekStepLongSeconds} min={5} max={600} unit="seconds" onCommit={(v) => save({ player: { seekStepLongSeconds: v } })} />
      </Section>

      <Section
        title="Screenshots"
        description="Press the shortcut while a film plays: the controls disappear, the film pauses on that exact frame, you choose where to save it, and playback carries on. The picture is the film's own frame at its full size, without subtitles or any NOIR controls."
      >
        <SettingRow
          title="Screenshot shortcut"
          hint="It needs Ctrl or Alt, so it can never clash with the player's own keys (Space, the arrows, M, F, C and the rest). It works on any keyboard layout: the key is the place on the keyboard, not the letter."
        >
          <ShortcutRecorder
            value={settings.screenshot.shortcut}
            fallback={DEFAULT_SCREENSHOT_SHORTCUT}
            label="Screenshot shortcut"
            onChange={(shortcut) => save({ screenshot: { shortcut } })}
          />
        </SettingRow>
        <SelectRow
          title="Picture format"
          hint="PNG keeps the frame exactly as the film has it. JPEG makes much smaller files."
          value={settings.screenshot.format}
          options={SCREENSHOT_FORMATS}
          onChange={(format) => save({ screenshot: { format } })}
        />
      </Section>

      <Section title="Audio and subtitles">
        <TextRow
          title="Preferred audio languages"
          hint="Language codes in order, separated by commas, for example jpn,eng. Empty: the file's own default."
          value={p.preferredAudioLanguages}
          placeholder="jpn,eng"
          onCommit={(v) => save({ player: { preferredAudioLanguages: v } })}
        />
        <TextRow
          title="Preferred subtitle languages"
          hint="The same, for subtitles."
          value={p.preferredSubtitleLanguages}
          placeholder="eng"
          onCommit={(v) => save({ player: { preferredSubtitleLanguages: v } })}
        />
        <ToggleRow title="Show subtitles by default" checked={p.subtitlesDefaultOn} onChange={(v) => save({ player: { subtitlesDefaultOn: v } })} />
        <ToggleRow
          title="Load subtitle files next to the video"
          hint="A .srt or .ass file with the same name as the video is offered as a subtitle track."
          checked={p.subtitleAutoLoad}
          onChange={(v) => save({ player: { subtitleAutoLoad: v } })}
        />
      </Section>
    </>
  );
}
