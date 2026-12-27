import { useNavigate } from 'react-router-dom';
import { FolderX, ShieldCheck } from 'lucide-react';
import { Banner, Button, SettingRow } from '@/components/ui';
import { useCounts } from '@/hooks/queries';
import { plural } from '@/services/format';
import { Section } from '../controls';

/** The entry to the Missing Media Manager: how many titles are marked, what removing them means, and the way in. */
export function MissingMediaTab() {
  const navigate = useNavigate();
  const counts = useCounts();
  const missing = counts.data?.missing;

  return (
    <Section
      title="Missing Media Manager"
      description="A title whose folder was deleted, or sits on a drive that is not connected, stays in your library marked Files missing, so nothing you watched is lost by accident. Here you can remove the ones you no longer want."
    >
      {missing === undefined ? null : missing > 0 ? (
        <Banner tone="warn" title={`${plural(missing, 'title')} marked Files missing`}>
          Review them, pick the ones to remove, and delete them from NOIR for good.
        </Banner>
      ) : (
        <Banner tone="ok" title="No titles are marked Files missing">
          Every title in your library has its files. Titles whose folders disappear will be listed here.
        </Banner>
      )}
      <SettingRow title="Review missing titles" hint="Opens the list of titles marked Files missing, with their posters, so you can select and delete them.">
        <Button variant="primary" icon={<FolderX size={16} aria-hidden="true" />} onClick={() => navigate('/settings/missing/manage')} data-testid="manage-missing">
          Manage Missing Media
        </Button>
      </SettingRow>
      <div className="mm-about">
        <h3>What deleting does</h3>
        <ul>
          <li>Removes the title, its seasons and episodes, the TMDB and AniList details saved for it, its cached posters, backdrops and episode pictures, your watch history and progress, its favorite mark and its file records.</li>
          <li>Cannot be undone. You are asked to confirm, and told how many titles are affected, before anything is deleted.</li>
          <li>Keeps every picture and detail that another title still uses.</li>
        </ul>
        <p className="mm-about__safe">
          <ShieldCheck size={18} aria-hidden="true" />
          <span>Your video files and folders are never deleted by NOIR, and no other title loses anything.</span>
        </p>
      </div>
    </Section>
  );
}
