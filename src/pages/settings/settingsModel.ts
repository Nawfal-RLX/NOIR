/** Small pure helpers for the Settings screen: parsing typed numbers and wording the choices. */
import { plural } from '@/services/format';

/** A typed whole number, clamped into the range the engine accepts; unreadable text keeps `fallback`. */
export function parseWhole(raw: string, min: number, max: number, fallback: number): number {
  const n = Number.parseInt(raw.trim(), 10);
  if (!Number.isFinite(n)) return fallback;
  return Math.min(max, Math.max(min, n));
}

/** 4000 -> 4, 2500 -> 2.5 */
export const msToSeconds = (ms: number): number => Math.round(ms / 100) / 10;
export const secondsToMs = (seconds: number): number => Math.round(seconds * 1000);

export function describeMinutes(minutes: number): string {
  if (minutes <= 0) return 'Never';
  if (minutes < 60) return plural(minutes, 'minute');
  if (minutes === 1440) return 'Once a day';
  const hours = minutes / 60;
  return Number.isInteger(hours) ? plural(hours, 'hour') : plural(minutes, 'minute');
}

export function describeHours(hours: number): string {
  if (hours < 48) return plural(hours, 'hour');
  const days = hours / 24;
  if (!Number.isInteger(days)) return plural(hours, 'hour');
  if (days % 7 === 0 && days < 60) return plural(days / 7, 'week');
  return plural(days, 'day');
}

export function describeMegabytes(mb: number): string {
  if (mb >= 1024) {
    const gb = mb / 1024;
    return `${Number.isInteger(gb) ? gb : gb.toFixed(1)} GB`;
  }
  return `${mb} MB`;
}

const FAILURE_REASONS: Record<string, string> = {
  network: 'the image server did not answer',
  http_error: 'the server has no such image (yet)',
  not_an_image: 'the server sent something that is not a picture',
  cache_write: 'it could not be saved on this computer',
  cache_read: 'the saved file was damaged',
  invalid_url: 'the provider gave an address that cannot be used',
};

/** "2 because the server has no such image (yet)": one phrase per reason, as the engine counted them. */
export function describeArtworkFailures(failures: readonly { kind: string; count: number }[]): string[] {
  return failures
    .filter((f) => f.count > 0)
    .map((f) => `${f.count} because ${FAILURE_REASONS[f.kind] ?? 'of a problem that was not recognised'}`);
}

/** The listed choices, plus the current value when it is not one of them (so it is never lost). */
export function withCurrent<T extends number | string>(options: readonly T[], current: T): T[] {
  return options.includes(current) ? [...options] : [...options, current].sort((a, b) => (typeof a === 'number' && typeof b === 'number' ? a - b : 0));
}

export const RECONCILE_MINUTES = [0, 15, 30, 60, 180, 360, 720, 1440] as const;
export const CACHE_TTL_HOURS = [24, 72, 168, 336, 720, 2160] as const;
export const ARTWORK_CACHE_MB = [256, 512, 1024, 2048, 5120, 10240] as const;

export const SCREENSHOT_FORMATS: readonly { value: 'png' | 'jpg'; label: string }[] = [
  { value: 'png', label: 'PNG (exact, lossless)' },
  { value: 'jpg', label: 'JPEG (smaller files)' },
];

export const HARDWARE_DECODING: readonly { value: string; label: string }[] = [
  { value: 'auto-safe', label: 'Automatic, safe choices only' },
  { value: 'auto', label: 'Automatic' },
  { value: 'auto-copy', label: 'Automatic, copy back to memory' },
  { value: 'no', label: 'Off, use the processor' },
  { value: 'vaapi', label: 'VA-API' },
  { value: 'vaapi-copy', label: 'VA-API, copy back' },
  { value: 'nvdec', label: 'NVDEC' },
  { value: 'nvdec-copy', label: 'NVDEC, copy back' },
  { value: 'vdpau', label: 'VDPAU' },
  { value: 'videotoolbox', label: 'VideoToolbox' },
  { value: 'd3d11va', label: 'D3D11VA' },
  { value: 'dxva2', label: 'DXVA2' },
  { value: 'vulkan', label: 'Vulkan' },
];

export const METADATA_LANGUAGES: readonly { value: string; label: string }[] = [
  { value: 'en-US', label: 'English (US)' },
  { value: 'en-GB', label: 'English (UK)' },
  { value: 'ar-SA', label: 'Arabic' },
  { value: 'de-DE', label: 'German' },
  { value: 'es-ES', label: 'Spanish (Spain)' },
  { value: 'es-MX', label: 'Spanish (Mexico)' },
  { value: 'fr-FR', label: 'French' },
  { value: 'it-IT', label: 'Italian' },
  { value: 'ja-JP', label: 'Japanese' },
  { value: 'ko-KR', label: 'Korean' },
  { value: 'nl-NL', label: 'Dutch' },
  { value: 'pt-BR', label: 'Portuguese (Brazil)' },
  { value: 'pt-PT', label: 'Portuguese (Portugal)' },
  { value: 'ru-RU', label: 'Russian' },
  { value: 'tr-TR', label: 'Turkish' },
  { value: 'zh-CN', label: 'Chinese (Simplified)' },
];

export const SETTINGS_TABS = [
  { id: 'library', label: 'Library' },
  { id: 'missing', label: 'Missing Media Manager' },
  { id: 'updates', label: 'Updates' },
  { id: 'metadata', label: 'Metadata' },
  { id: 'playback', label: 'Playback' },
  { id: 'notifications', label: 'Notifications' },
  { id: 'discord', label: 'Discord' },
  { id: 'appearance', label: 'Appearance' },
  { id: 'storage', label: 'Storage' },
  { id: 'advanced', label: 'Advanced' },
] as const;

export type SettingsTabId = (typeof SETTINGS_TABS)[number]['id'];

export const isSettingsTab = (id: string | undefined): id is SettingsTabId => SETTINGS_TABS.some((t) => t.id === id);
