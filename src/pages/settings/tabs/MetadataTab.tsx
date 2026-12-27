import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { RefreshCw, Wifi } from 'lucide-react';
import { Badge, Banner, Button, Segmented, SettingRow } from '@/components/ui';
import { TmdbCredential } from '@/features/credentials';
import { useSaveSettings, useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { useCredentialStatus, useMetadataStatus } from '@/hooks/queries';
import { api } from '@/services/api';
import { formatAgo, plural } from '@/services/format';
import { connectivity } from '@/services/live';
import { useStore } from '@/services/store';
import type { ProbeResult, ProviderStatus } from '@/types/api';
import { Section, SelectRow, ToggleRow } from '../controls';
import { CACHE_TTL_HOURS, METADATA_LANGUAGES, describeHours, withCurrent } from '../settingsModel';

const PROVIDER_NAME: Record<ProviderStatus['provider'], string> = { tmdb: 'TMDB', anilist: 'AniList' };

function ProviderRow({ p }: { p: ProviderStatus }) {
  const tone = p.reachability === 'online' ? 'ok' : p.reachability === 'offline' ? 'warn' : 'default';
  const word = p.reachability === 'online' ? 'Reachable' : p.reachability === 'offline' ? 'Not reachable' : 'Not contacted yet';
  return (
    <li className="provider">
      <strong>{PROVIDER_NAME[p.provider]}</strong>
      <Badge tone={tone}>{word}</Badge>
      <span className="muted provider__detail">
        {p.reachability === 'online' && p.lastSuccessAt
          ? `Last answered ${formatAgo(p.lastSuccessAt)}.`
          : p.reachability === 'offline' && p.lastError
            ? p.lastError
            : p.provider === 'tmdb' && !p.configured
              ? 'No credential yet.'
              : ''}
      </span>
    </li>
  );
}

export function MetadataTab() {
  const { settings } = useSettings();
  const save = useSaveSettings();
  const toasts = useToasts();
  const live = useStore(connectivity);
  const { data: fetched } = useQuery({ queryKey: ['connectivity'], queryFn: api.connectivity });
  const { data: credential } = useCredentialStatus();
  const { data: status } = useMetadataStatus();
  const [anilist, setAnilist] = useState<ProbeResult | null>(null);
  const [busy, setBusy] = useState<'anilist' | 'retry' | null>(null);

  const conn = live ?? fetched ?? null;
  const m = settings.metadata;

  const testAnilist = async () => {
    setBusy('anilist');
    try {
      setAnilist(await api.testAnilist());
    } catch (e) {
      setAnilist({ ok: false, message: e instanceof Error ? e.message : 'AniList could not be reached.' });
    } finally {
      setBusy(null);
    }
  };

  const retry = async () => {
    setBusy('retry');
    try {
      connectivity.set(await api.retryConnectivity());
    } catch (e) {
      toasts.push({ tone: 'error', title: 'Could not check the connection', body: e instanceof Error ? e.message : undefined, durationMs: 6000 });
    } finally {
      setBusy(null);
    }
  };

  const languages = METADATA_LANGUAGES.some((l) => l.value === m.language) ? METADATA_LANGUAGES : [...METADATA_LANGUAGES, { value: m.language, label: m.language }];
  const ttl = withCurrent(CACHE_TTL_HOURS, m.cacheTtlHours).map((h) => ({ value: h, label: describeHours(h) }));

  return (
    <>
      <Section title="Movies and series: TMDB" description="Details and artwork for movies and series come from The Movie Database. It asks for a free key of your own.">
        <TmdbCredential idPrefix="settings" />
      </Section>

      <Section title="Anime: AniList" description="Details and artwork for anime and anime movies come from AniList. It needs no key.">
        <div className="sset__inline">
          <Button icon={<Wifi size={16} />} busy={busy === 'anilist'} onClick={() => void testAnilist()}>
            Test the connection
          </Button>
          {anilist && (
            <p role="status" className={anilist.ok ? 'cred__ok' : 'field__error'}>
              {anilist.ok ? 'AniList answered. ' : 'AniList did not answer. '}
              {anilist.message}
            </p>
          )}
        </div>
      </Section>

      <Section
        title="Connection"
        description="NOIR works fully without a connection. Whatever it could not fetch is queued and fetched when a provider can be reached."
        action={
          <Button icon={<RefreshCw size={15} />} busy={busy === 'retry'} onClick={() => void retry()}>
            Check again
          </Button>
        }
      >
        {conn === null ? (
          <p className="muted">Checking…</p>
        ) : (
          <ul className="providers" aria-label="Providers">
            {conn.providers.map((p) => (
              <ProviderRow key={p.provider} p={p} />
            ))}
          </ul>
        )}
        {status && (status.pending > 0 || status.queuedRefreshes > 0) && (
          <Banner tone="info" title="Waiting to be fetched">
            {[status.pending > 0 && `${plural(status.pending, 'title')} waiting for details`, status.queuedRefreshes > 0 && `${plural(status.queuedRefreshes, 'refresh', 'refreshes')} queued`]
              .filter(Boolean)
              .join(', ')}
            .
          </Banner>
        )}
        {status && status.needsReview > 0 && (
          <Banner tone="warn" title={`${plural(status.needsReview, 'title')} need a look`}>
            They could not be matched with certainty, or are waiting for a credential. Open one in your library and choose the right match.
          </Banner>
        )}
      </Section>

      <Section title="How details are fetched">
        <SelectRow
          title="Language"
          hint="The language of titles and descriptions asked of TMDB. Anime titles follow the setting below."
          value={m.language}
          options={languages}
          onChange={(v) => save({ metadata: { language: v } })}
        />
        <ToggleRow title="Include adult titles in searches" hint="Applies to TMDB searches when you pick a match by hand." checked={m.includeAdult} onChange={(v) => save({ metadata: { includeAdult: v } })} />
        <SettingRow title="Where anime details come from" hint="AniList knows anime best. TMDB is the alternative for titles AniList cannot find.">
          <Segmented
            label="Where anime details come from"
            value={m.animeProvider}
            options={[
              { value: 'anilist', label: 'AniList' },
              { value: 'tmdb', label: 'TMDB' },
            ]}
            onChange={(v) => save({ metadata: { animeProvider: v } })}
          />
        </SettingRow>
        <SettingRow title="Anime title language" hint="Which of a title's names NOIR shows.">
          <Segmented
            label="Anime title language"
            value={m.titleLanguage}
            options={[
              { value: 'english', label: 'English' },
              { value: 'romaji', label: 'Romaji' },
              { value: 'native', label: 'Native' },
            ]}
            onChange={(v) => save({ metadata: { titleLanguage: v } })}
          />
        </SettingRow>
        <ToggleRow
          title="Borrow anime episode details from TMDB"
          hint={
            <>
              AniList lists only some episodes, often none. With this on, NOIR may take episode titles and stills from TMDB for anime it can match there. Anything borrowed is marked “TMDB” in the episode list.
              Off: an episode AniList does not list is shown as “Episode 06”, with the show’s own artwork standing in for its picture; nothing is made up.
              {credential && !credential.configured && <strong> This needs a TMDB credential.</strong>}
            </>
          }
          checked={m.animeEpisodeFallback}
          onChange={(v) => save({ metadata: { animeEpisodeFallback: v } })}
        />
        <SelectRow
          title="Keep fetched details for"
          hint="How long NOIR reuses a provider's answer before asking again. Details already in your library stay until you refresh them."
          value={m.cacheTtlHours}
          options={ttl}
          onChange={(v) => save({ metadata: { cacheTtlHours: v } })}
        />
      </Section>
    </>
  );
}
