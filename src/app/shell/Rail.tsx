import { NavLink } from 'react-router-dom';
import { Inbox, Settings } from 'lucide-react';
import { useCounts } from '@/hooks/queries';
import { DESTINATIONS } from './destinations';

export function Rail() {
  const { data: counts } = useCounts();
  const pending = counts?.pendingDiscoveries ?? 0;
  return (
    <nav className="rail" aria-label="Main">
      <NavLink to="/" className="rail__logo" aria-label="NOIR home">
        <img src="/noir-icon-64.png" srcSet="/noir-icon-64.png 1x, /noir-icon-128.png 2x" alt="" width={34} height={34} />
      </NavLink>
      <ul className="rail__list">
        {DESTINATIONS.map(({ to, label, icon: Icon, end, count }) => {
          const n = counts && count ? count(counts) : null;
          return (
            <li key={to}>
              {/* the count is said in the tooltip; the accessible name stays the plain name of the place */}
              <NavLink to={to} end={end} className="rail__link" data-tip={n != null ? `${label} · ${n.toLocaleString()}` : label} data-tip-side="right" aria-label={label}>
                <Icon size={21} strokeWidth={1.9} aria-hidden="true" />
              </NavLink>
            </li>
          );
        })}
      </ul>
      <ul className="rail__list rail__list--end">
        <li>
          <NavLink
            to="/discoveries"
            className="rail__link"
            data-tip="Found in your folders"
            data-tip-side="right"
            aria-label={pending > 0 ? `Found in your folders, ${pending} waiting` : 'Found in your folders'}
          >
            <Inbox size={21} strokeWidth={1.9} aria-hidden="true" />
            {pending > 0 && <span className="rail__badge">{pending > 99 ? '99+' : pending}</span>}
          </NavLink>
        </li>
        <li>
          <NavLink to="/settings" className="rail__link" data-tip="Settings" data-tip-side="right" aria-label="Settings">
            <Settings size={21} strokeWidth={1.9} aria-hidden="true" />
          </NavLink>
        </li>
      </ul>
    </nav>
  );
}
