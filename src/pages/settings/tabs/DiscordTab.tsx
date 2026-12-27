import { useState } from 'react';
import { Badge, Button, Dialog, SettingRow } from '@/components/ui';
import { useSaveSettings, useSettings } from '@/app/settings';
import { discord as discordStore } from '@/services/live';
import { useStore } from '@/services/store';
import { Section, ToggleRow } from '../controls';
import { HOW_IT_WORKS, NEVER_SHARED, SHARED_ALWAYS, SHARED_WITH_TITLE, describeDiscord, previewCards, type PreviewCard } from '../discordModel';

/** A sketch of one card, so that the person can see what the words become. */
function Sketch({ card }: { card: PreviewCard }) {
  return (
    <figure className="dcard" data-picture={card.picture}>
      <figcaption>{card.label}</figcaption>
      <span className="dcard__header">{card.header}</span>
      <div className="dcard__body">
        <span className="dcard__art" aria-hidden="true">
          {card.picture === 'episode' ? (
            <>
              <span className="dcard__still" />
              <img className="dcard__badge" src="/noir-icon-64.png" alt="" width={22} height={22} />
            </>
          ) : (
            <img className="dcard__logo" src="/noir-icon-128.png" alt="" width={64} height={64} />
          )}
        </span>
        <span className="dcard__lines">
          <strong>NOIR</strong>
          {card.lines.map((t) => (
            <span key={t}>{t}</span>
          ))}
          {card.time && (
            <span className="dcard__time">
              {card.time.includes('/') ? (
                <>
                  <i aria-hidden="true" />
                  {card.time}
                </>
              ) : (
                card.time
              )}
            </span>
          )}
        </span>
      </div>
    </figure>
  );
}

function SharedLists({ showActivity }: { showActivity: boolean }) {
  return (
    <div className="dshare">
      <div>
        <h3>What your profile shows</h3>
        <ul>
          {SHARED_ALWAYS.map((t) => (
            <li key={t}>{t}</li>
          ))}
        </ul>
      </div>
      <div>
        <h3>
          Only with “Show what I am watching” <Badge tone={showActivity ? 'ok' : 'default'}>{showActivity ? 'On' : 'Off'}</Badge>
        </h3>
        <ul>
          {SHARED_WITH_TITLE.map((t) => (
            <li key={t}>{t}</li>
          ))}
        </ul>
      </div>
      <div className="dshare__never">
        <h3>What is never shared</h3>
        <ul>
          {NEVER_SHARED.map((t) => (
            <li key={t}>{t}</li>
          ))}
        </ul>
      </div>
    </div>
  );
}

/** Asked once, before anything is connected to: what is shared, what is not, and how to stop. */
function ConsentDialog({ onAllow, onCancel }: { onAllow: () => void; onCancel: () => void }) {
  return (
    <Dialog
      title="Show NOIR on your Discord profile?"
      onClose={onCancel}
      description="NOIR can tell the Discord app on this computer what you are doing, and Discord shows it on your profile."
      footer={
        <>
          <Button onClick={onCancel} data-autofocus>
            Not now
          </Button>
          <Button variant="primary" onClick={onAllow}>
            Allow and turn on
          </Button>
        </>
      }
    >
      <SharedLists showActivity />
      <div className="dshare">
        <div>
          <h3>How it works</h3>
          <ul>
            {HOW_IT_WORKS.map((t) => (
              <li key={t}>{t}</li>
            ))}
          </ul>
        </div>
      </div>
      <p className="muted">You can choose to hide the title and the episode, switch this off, or withdraw your consent at any time in Settings.</p>
    </Dialog>
  );
}

export function DiscordTab() {
  const { settings } = useSettings();
  const save = useSaveSettings();
  const d = settings.discord;
  const status = useStore(discordStore);
  const [asking, setAsking] = useState(false);
  const on = d.enabled && d.consentGiven;
  const line = describeDiscord(d, status);

  const turnOn = (v: boolean) => {
    if (!v) save({ discord: { enabled: false } });
    else if (d.consentGiven) save({ discord: { enabled: true } });
    else setAsking(true);
  };

  return (
    <>
      <Section
        title="Discord Rich Presence"
        description="Shows on your Discord profile that you are using NOIR, and, if you allow it, what you are watching. It is off until you turn it on here."
      >
        <ToggleRow
          title="Show NOIR on my Discord profile"
          hint="Needs the Discord app running on this computer. NOIR never signs in to Discord and sends nothing over the internet itself."
          checked={on}
          onChange={turnOn}
        />
        <ToggleRow
          title="Show what I am watching"
          hint="On: your profile names the title and the episode, with its picture and a time bar. Off: it only says “A private screening”."
          checked={d.showActivity}
          onChange={(v) => save({ discord: { showActivity: v } })}
        />
        <SettingRow title="Status" hint={<span data-discord-sentence>{line.sentence}</span>}>
          <span role="status" aria-live="polite">
            <Badge tone={line.tone} data-discord-state={status?.state ?? 'disabled'}>
              {line.word}
            </Badge>
          </span>
        </SettingRow>
        {on && (
          <p className="muted dnote">If nothing appears on your profile, check that Discord itself is allowed to share your activity (in Discord’s own privacy settings).</p>
        )}
      </Section>

      <Section title="What is shared" description="Exactly this, and nothing else.">
        <SharedLists showActivity={d.showActivity} />
        <div className="dcards" aria-label="How your profile reads">
          {previewCards(d.showActivity).map((card) => (
            <Sketch key={card.label} card={card} />
          ))}
        </div>
        <p className="muted dnote">These are sketches. Discord draws the real card, so its spacing and the words around it may differ a little.</p>
      </Section>

      {d.consentGiven && (
        <Section title="Your consent" description="You agreed to the above on this computer.">
          <SettingRow
            title="Withdraw my consent"
            hint="Removes NOIR from your profile, stops looking for Discord, and asks again next time you turn it on."
          >
            <Button onClick={() => save({ discord: { enabled: false, consentGiven: false } })}>Withdraw consent</Button>
          </SettingRow>
        </Section>
      )}

      {asking && (
        <ConsentDialog
          onCancel={() => setAsking(false)}
          onAllow={() => {
            setAsking(false);
            save({ discord: { consentGiven: true, enabled: true } });
          }}
        />
      )}
    </>
  );
}
