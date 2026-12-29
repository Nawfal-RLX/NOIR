import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Check, Eye, RotateCcw } from 'lucide-react';
import { Button, Chip, ColorPicker, Segmented, SettingRow, Switch } from '@/components/ui';
import { useSaveSettings, useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { normalizeHex } from '@/app/color';
import {
  ACCENT_LIST,
  DEFAULT_COLOURS,
  THEME_LIST,
  accentColour,
  applyPalette,
  buildPalette,
  deriveAccent,
  readability,
  sameColours,
  surfacesFor,
  type Colours,
} from '@/app/theme';
import { Section } from '../controls';

/** Backgrounds to start a custom one from: all dark, in the hues the ready-made themes use and some between. */
const BACKGROUND_PICKS = [
  { color: '#0b0b14', label: 'Blue-black' },
  { color: '#0a1020', label: 'Navy' },
  { color: '#0b0c0e', label: 'Charcoal' },
  { color: '#07110c', label: 'Pine' },
  { color: '#061118', label: 'Deep sea' },
  { color: '#0e0715', label: 'Aubergine' },
  { color: '#13070b', label: 'Burgundy' },
  { color: '#110a06', label: 'Umber' },
] as const;

/** A few accents for a custom colour to start from (they are brighter than the ready-made ones). */
const ACCENT_PICKS = [
  { color: '#7c3aed', label: 'Violet' },
  { color: '#3b82f6', label: 'Blue' },
  { color: '#14b8a6', label: 'Teal' },
  { color: '#22c55e', label: 'Green' },
  { color: '#eab308', label: 'Yellow' },
  { color: '#f97316', label: 'Orange' },
  { color: '#ef4444', label: 'Red' },
  { color: '#ec4899', label: 'Pink' },
] as const;

const ratio = (n: number) => `${n.toFixed(1)} : 1`;

export function AppearanceTab() {
  const { settings, update } = useSettings();
  const save = useSaveSettings();
  const toasts = useToasts();
  const a = settings.appearance;

  // What is saved, and what is being tried. Every control changes the draft; the whole application shows the draft at
  // once; only Apply keeps it.
  const saved = useMemo<Colours>(
    () => ({ theme: a.theme, accent: a.accent, customAccent: a.customAccent, customBackground: a.customBackground }),
    [a.theme, a.accent, a.customAccent, a.customBackground],
  );
  const [draft, setDraft] = useState<Colours>(saved);
  useEffect(() => setDraft(saved), [saved]);

  const palette = useMemo(() => buildPalette(draft), [draft]);
  const changed = !sameColours(draft, saved);

  const savedNow = useRef(saved);
  savedNow.current = saved;
  useLayoutEffect(() => {
    applyPalette(palette);
  }, [palette]);
  // leaving the page without applying puts the saved colours back
  useLayoutEffect(
    () => () => {
      applyPalette(buildPalette(savedNow.current));
    },
    [],
  );

  const themes = useMemo(() => THEME_LIST.map((t) => ({ ...t, surfaces: surfacesFor(t.value, draft.customBackground) })), [draft.customBackground]);
  const accents = useMemo(
    () =>
      ACCENT_LIST.map((x) => {
        const set = deriveAccent(accentColour(x.value, draft.customAccent), palette.surfaces.surface3, x.classic);
        return { ...x, fill: set.fill, on: set.on };
      }),
    [draft.customAccent, palette.surfaces.surface3],
  );

  const themeLabel = THEME_LIST.find((t) => t.value === draft.theme)?.label ?? draft.theme;
  const accentLabel = ACCENT_LIST.find((x) => x.value === draft.accent)?.label ?? draft.accent;
  const themeText = draft.theme === 'custom' ? 'your own background' : `the ${themeLabel} theme`;
  const accentText = draft.accent === 'custom' ? 'your own accent' : `the ${accentLabel} accent`;
  const read = useMemo(() => readability(palette), [palette]);

  const apply = () => {
    update({
      appearance: {
        theme: draft.theme,
        accent: draft.accent,
        customAccent: normalizeHex(draft.customAccent) ?? DEFAULT_COLOURS.customAccent,
        customBackground: normalizeHex(draft.customBackground) ?? DEFAULT_COLOURS.customBackground,
      },
    }).then(
      () => toasts.push({ key: 'appearance', tone: 'success', title: 'Colours applied', body: `${themeLabel} theme, ${accentLabel} accent.`, durationMs: 2500 }),
      () => undefined,
    );
  };

  const reset = () => {
    setDraft(DEFAULT_COLOURS);
    update({ appearance: { ...DEFAULT_COLOURS } }).then(
      () => toasts.push({ key: 'appearance', tone: 'success', title: 'Colours reset', body: 'Noir with the violet accent.', durationMs: 2500 }),
      () => undefined,
    );
  };

  const isDefault = sameColours(saved, DEFAULT_COLOURS) && sameColours(draft, DEFAULT_COLOURS);

  // a sample made of the real controls, so what they look like in the new colours can be seen in one place
  const [sampleOn, setSampleOn] = useState(true);
  const [sampleMode, setSampleMode] = useState<'a' | 'b'>('a');
  const [samplePressed, setSamplePressed] = useState(true);

  return (
    <>
      <Section
        title="Colours"
        description="Every theme is dark: NOIR is made to be watched in a dim room. Try anything - the whole application shows it at once, and nothing is kept until you press Apply."
        action={
          <Button size="small" variant="ghost" icon={<RotateCcw size={14} aria-hidden="true" />} onClick={reset} disabled={isDefault} data-testid="appearance-reset">
            Reset to default
          </Button>
        }
      >
        {changed && (
          <div className="appearance-bar" role="status" data-testid="appearance-bar">
            <span className="appearance-bar__text">
              <Eye size={16} aria-hidden="true" />
              <span>
                Previewing <strong>{themeText}</strong> with <strong>{accentText}</strong>. Not saved yet.
              </span>
            </span>
            <span className="appearance-bar__buttons">
              <Button size="small" variant="ghost" onClick={() => setDraft(saved)} data-testid="appearance-cancel">
                Cancel
              </Button>
              <Button size="small" variant="primary" onClick={apply} data-testid="appearance-apply">
                Apply
              </Button>
            </span>
          </div>
        )}

        <div className="setting-row setting-row--stack">
          <div className="setting-row__text">
            <span className="setting-row__title" id="theme-label">
              Theme
            </span>
            <span className="setting-row__hint">The background and the surfaces cards, panels and menus are drawn on.</span>
          </div>
          <div className="themes" role="radiogroup" aria-labelledby="theme-label">
            {themes.map((t) => (
              <button
                key={t.value}
                type="button"
                role="radio"
                aria-checked={draft.theme === t.value}
                className="theme-card"
                onClick={() => setDraft((d) => ({ ...d, theme: t.value }))}
              >
                <span className="theme-card__preview" style={{ background: t.surfaces.bg }} aria-hidden="true">
                  <span className="theme-card__bar" style={{ background: t.surfaces.surface }} />
                  <span className="theme-card__tile" style={{ background: t.surfaces.surface2 }} />
                  <span className="theme-card__tile" style={{ background: t.surfaces.surface2 }} />
                  <span className="theme-card__line" style={{ background: t.surfaces.text }} />
                  <span className="theme-card__pill" style={{ background: palette.accents.fill }} />
                  {t.value === 'custom' && <span className="theme-card__spectrum" />}
                </span>
                <span className="theme-card__name">
                  {t.label}
                  {draft.theme === t.value && <Check size={14} strokeWidth={3} aria-hidden="true" />}
                </span>
                <span className="quiet theme-card__hint">{t.hint}</span>
              </button>
            ))}
          </div>
          {draft.theme === 'custom' && (
            <div className="appearance-custom">
              <ColorPicker
                label="Background colour"
                value={draft.customBackground}
                onChange={(hex) => setDraft((d) => ({ ...d, customBackground: hex }))}
                swatches={BACKGROUND_PICKS}
                maxBrightness={0.35}
                testId="background-picker"
              />
              <p className="appearance-custom__note quiet" data-testid="background-note">
                {palette.backgroundAdjusted ? (
                  <>
                    That is lighter than a background for films can be, so it is shown as <strong>{palette.surfaces.bg}</strong>: the same colour, darker. The picture
                    should be the brightest thing on the screen.
                  </>
                ) : (
                  <>
                    Cards, panels and menus are made from this colour, a little lighter each. Text colours follow it so everything stays readable.
                  </>
                )}
              </p>
            </div>
          )}
        </div>

        <div className="setting-row setting-row--stack">
          <div className="setting-row__text">
            <span className="setting-row__title" id="accent-label">
              Accent colour
            </span>
            <span className="setting-row__hint">Buttons, the selected item, switches, progress bars, focus rings and the player&apos;s controls.</span>
          </div>
          <div className="accents" role="radiogroup" aria-labelledby="accent-label">
            {accents.map((c) => (
              <button
                key={c.value}
                type="button"
                role="radio"
                aria-checked={draft.accent === c.value}
                aria-label={c.label}
                title={c.label}
                className={`accent-swatch${c.value === 'custom' ? ' accent-swatch--custom' : ''}`}
                style={{ background: c.value === 'custom' && draft.accent !== 'custom' ? undefined : c.fill, color: c.on }}
                onClick={() => setDraft((d) => ({ ...d, accent: c.value }))}
              >
                {c.value === 'custom' && <span className="accent-swatch__core" style={{ background: c.fill }} aria-hidden="true" />}
                {draft.accent === c.value && <Check size={16} strokeWidth={3.2} aria-hidden="true" />}
              </button>
            ))}
          </div>
          {draft.accent === 'custom' && (
            <div className="appearance-custom">
              <ColorPicker
                label="Accent colour"
                value={draft.customAccent}
                onChange={(hex) => setDraft((d) => ({ ...d, customAccent: hex }))}
                swatches={ACCENT_PICKS}
                testId="accent-picker"
              />
              <p className="appearance-custom__note quiet" data-testid="accent-note">
                {palette.accentAdjusted ? (
                  <>
                    That is too dark to be seen on these surfaces, so it is drawn as <strong>{palette.accents.fill}</strong>: the same colour, lighter.
                  </>
                ) : (
                  <>Buttons get this colour; the writing on them is white or black, whichever reads better.</>
                )}
              </p>
            </div>
          )}
        </div>

        <div className="setting-row setting-row--stack">
          <div className="setting-row__text">
            <span className="setting-row__title" id="sample-label">
              Preview
            </span>
            <span className="setting-row__hint" data-testid="readability">
              Text {ratio(read.text)} · accent text {ratio(read.accentText)} · button labels {ratio(read.label)}. Anything above 4.5 : 1 is comfortable to read.
            </span>
          </div>
          <div className="appearance-sample" role="group" aria-labelledby="sample-label" data-testid="appearance-sample">
            <div className="appearance-sample__row">
              <Button variant="primary">Play</Button>
              <Button>Details</Button>
              <Button variant="ghost">Not now</Button>
              <Chip pressed={samplePressed} onClick={() => setSamplePressed((v) => !v)}>
                Unwatched
              </Chip>
              <Segmented
                label="Sample choice"
                value={sampleMode}
                options={[
                  { value: 'a', label: 'Seasons' },
                  { value: 'b', label: 'Episodes' },
                ]}
                onChange={setSampleMode}
              />
              <Switch label="Sample switch" checked={sampleOn} onChange={setSampleOn} />
            </div>
            <div className="appearance-sample__row">
              <div className="progress appearance-sample__progress" role="progressbar" aria-label="Sample progress" aria-valuenow={62} aria-valuemin={0} aria-valuemax={100}>
                <span style={{ width: '62%' }} />
              </div>
              <a className="appearance-sample__link" href="#/settings/appearance" onClick={(e) => e.preventDefault()}>
                A link, or the selected item
              </a>
            </div>
          </div>
        </div>
      </Section>

      <Section title="Motion">
        <SettingRow title="Animations" hint="System follows your operating system's reduce-motion setting. Reduced keeps movement to a minimum.">
          <Segmented
            label="Animations"
            value={a.animations}
            options={[
              { value: 'system', label: 'System' },
              { value: 'full', label: 'Full' },
              { value: 'reduced', label: 'Reduced' },
            ]}
            onChange={(v) => save({ appearance: { animations: v } })}
          />
        </SettingRow>
      </Section>
    </>
  );
}
