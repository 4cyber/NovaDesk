import type { FC } from 'react';
import { ChevronRight } from 'lucide-react';
import { CHANGELOG, compareVersions } from '../changelog';

const formatDay = (date: string) =>
  new Date(`${date}T12:00:00`).toLocaleDateString('it-IT', { day: 'numeric', month: 'long', year: 'numeric' });

/** Versions up to the installed one, newest first; the installed one is open. */
export const Changelog: FC<{ current: string | null }> = ({ current }) => {
  // A build from the sources says 1.0.0 (CI sets the real number): show everything then
  const known = current && CHANGELOG.some(e => e.version === current) && current !== '1.0.0';
  const entries = known ? CHANGELOG.filter(e => compareVersions(e.version, current) <= 0) : CHANGELOG;
  return (
    <div className="changelog">
      {entries.map((e, i) => (
        <details key={e.version} className="changelog-entry" open={i === 0}>
          <summary>
            <ChevronRight size={14} className="changelog-chevron" />
            <strong>{e.version}</strong>
            {known && e.version === current && <span className="changelog-badge">installata</span>}
            <span className="changelog-date">{formatDay(e.date)}</span>
          </summary>
          <ul>
            {e.items.map(item => <li key={item}>{item}</li>)}
          </ul>
        </details>
      ))}
    </div>
  );
};
