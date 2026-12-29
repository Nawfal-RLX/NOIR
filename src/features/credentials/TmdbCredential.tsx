import { useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { KeyRound } from 'lucide-react';
import { Banner, Button, Input } from '@/components/ui';
import { useToasts } from '@/app/toasts';
import { keys, useCredentialStatus } from '@/hooks/queries';
import { api } from '@/services/api';
import type { CredentialTest } from '@/types/api';

/** The engine refuses anything shorter; the button stays off until the text could be a credential. */
export const MIN_CREDENTIAL_LENGTH = 16;

/**
 * Status, entry, test and removal of the TMDB credential. It only ever shows the hint the engine
 * returns (the last four characters): the credential itself never comes back to the interface.
 * A credential that comes from the environment can only be changed there.
 */
export function TmdbCredential({ idPrefix }: { idPrefix: string }) {
  const toasts = useToasts();
  const qc = useQueryClient();
  const { data: status } = useCredentialStatus();
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState<'test' | 'save' | 'remove' | null>(null);
  const [result, setResult] = useState<CredentialTest | null>(null);

  const entered = value.trim();
  const usable = entered.length >= MIN_CREDENTIAL_LENGTH;

  const refresh = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: keys.credential }),
      qc.invalidateQueries({ queryKey: keys.appInfo }),
      qc.invalidateQueries({ queryKey: keys.metadataStatus }),
    ]);
  };

  const run = async (kind: 'test' | 'save' | 'remove') => {
    setBusy(kind);
    try {
      if (kind === 'test') {
        setResult(await api.testCredential(entered || null));
      } else if (kind === 'save') {
        // A key TMDB refuses is not kept. When TMDB cannot be reached (offline, a proxy) the key is
        // kept all the same and the person is told that it could not be checked.
        const check = await api.testCredential(entered);
        if (check.reachable && !check.ok) {
          setResult(check);
          toasts.push({ tone: 'error', title: 'TMDB did not accept it', body: 'Nothing was saved. Check the key and try again.', durationMs: 7000 });
          return;
        }
        await api.setCredential(entered);
        setValue('');
        setResult(null);
        await refresh();
        toasts.push({
          tone: 'success',
          title: 'Credential saved',
          body: check.ok
            ? 'TMDB accepted it. It is stored on this computer only.'
            : 'TMDB could not be reached, so it was not checked. It is stored on this computer only.',
        });
      } else {
        await api.setCredential(null);
        setResult(null);
        await refresh();
        toasts.push({ title: 'Credential removed', body: 'Movies and series keep the details they already have.' });
      }
    } catch (e) {
      toasts.push({ tone: 'error', title: 'That did not work', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    } finally {
      setBusy(null);
    }
  };

  const inputId = `${idPrefix}-credential`;
  return (
    <div className="cred">
      {status?.configured ? (
        <Banner tone="ok" title="A TMDB credential is set">
          {status.source === 'environment'
            ? `It comes from the environment (${status.hint ?? 'hidden'}) and can only be changed there.`
            : `Stored on this computer (${status.hint ?? 'hidden'}).`}
        </Banner>
      ) : (
        <Banner tone="info" title="No TMDB credential yet">
          Create a free account at themoviedb.org, open Settings, then API, and copy the “API Read Access Token” or the “API Key” here.
        </Banner>
      )}
      {status?.source !== 'environment' && (
        <form
          className="cred__form"
          onSubmit={(e) => {
            e.preventDefault();
            if (usable) void run('save');
          }}
        >
          <label htmlFor={inputId} className="field__label">
            {status?.configured ? 'Replace the credential' : 'TMDB credential'}
          </label>
          <div className="cred__row">
            <Input
              id={inputId}
              type="password"
              autoComplete="off"
              spellCheck={false}
              value={value}
              onChange={(e) => {
                setValue(e.target.value);
                setResult(null);
              }}
              placeholder="Paste your API key or read access token"
              aria-describedby={`${inputId}-hint`}
            />
            <Button type="button" icon={<KeyRound size={16} />} busy={busy === 'test'} disabled={!usable} onClick={() => void run('test')}>
              Test
            </Button>
            <Button type="submit" variant="primary" busy={busy === 'save'} disabled={!usable}>
              Save
            </Button>
            {status?.configured && (
              <Button type="button" variant="ghost" busy={busy === 'remove'} onClick={() => void run('remove')}>
                Remove
              </Button>
            )}
          </div>
          {result && (
            <p role="status" className={result.ok ? 'cred__ok' : 'field__error'}>
              {result.ok ? 'TMDB accepted it. ' : result.reachable ? 'TMDB did not accept it. ' : 'TMDB could not be reached, so it could not be checked. '}
              {result.message}
            </p>
          )}
          <p id={`${inputId}-hint`} className="field__hint">
            The credential is kept on this computer. NOIR only ever shows its last four characters.
          </p>
        </form>
      )}
    </div>
  );
}
