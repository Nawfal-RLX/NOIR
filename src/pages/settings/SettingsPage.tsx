import { Navigate, NavLink, useParams } from 'react-router-dom';
import { Bell, Database, FolderOpen, FolderX, HardDrive, Palette, Play, Radio, RefreshCw, SlidersHorizontal, type LucideIcon } from 'lucide-react';
import { AdvancedTab } from './tabs/AdvancedTab';
import { AppearanceTab } from './tabs/AppearanceTab';
import { DiscordTab } from './tabs/DiscordTab';
import { LibraryTab } from './tabs/LibraryTab';
import { MetadataTab } from './tabs/MetadataTab';
import { MissingMediaTab } from './tabs/MissingMediaTab';
import { NotificationsTab } from './tabs/NotificationsTab';
import { PlaybackTab } from './tabs/PlaybackTab';
import { StorageTab } from './tabs/StorageTab';
import { UpdatesTab } from './tabs/UpdatesTab';
import { SETTINGS_TABS, isSettingsTab, type SettingsTabId } from './settingsModel';

const ICON: Record<SettingsTabId, LucideIcon> = {
  library: FolderOpen,
  missing: FolderX,
  updates: RefreshCw,
  metadata: Database,
  playback: Play,
  notifications: Bell,
  discord: Radio,
  appearance: Palette,
  storage: HardDrive,
  advanced: SlidersHorizontal,
};

const BODY: Record<SettingsTabId, () => React.JSX.Element> = {
  library: LibraryTab,
  missing: MissingMediaTab,
  updates: UpdatesTab,
  metadata: MetadataTab,
  playback: PlaybackTab,
  notifications: NotificationsTab,
  discord: DiscordTab,
  appearance: AppearanceTab,
  storage: StorageTab,
  advanced: AdvancedTab,
};

export function SettingsPage() {
  const { tab } = useParams();
  if (!isSettingsTab(tab)) return <Navigate to="/settings/library" replace />;
  const active: SettingsTabId = tab;
  const Body = BODY[active];

  return (
    <div className="page page__pad settings">
      <header className="settings__head">
        <h1 className="page-title">Settings</h1>
      </header>
      <div className="settings__layout">
        <nav className="snav" aria-label="Settings sections">
          <ul>
            {SETTINGS_TABS.map((t) => {
              const Icon = ICON[t.id];
              return (
                <li key={t.id}>
                  <NavLink to={`/settings/${t.id}`} className="snav__link" aria-current={active === t.id ? 'page' : undefined}>
                    <Icon size={17} aria-hidden="true" />
                    {t.label}
                  </NavLink>
                </li>
              );
            })}
          </ul>
        </nav>
        <div className="settings__body" key={active}>
          <Body />
        </div>
      </div>
    </div>
  );
}
