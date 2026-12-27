import type { HTMLAttributes, ReactNode } from 'react';
import { CircleAlert, CircleCheck, Info, TriangleAlert } from 'lucide-react';

export function Spinner({ large, label }: { large?: boolean; label?: string }) {
  return <span className={`spinner${large ? ' spinner--large' : ''}`} role={label ? 'status' : undefined} aria-label={label} />;
}

export function ProgressBar({
  value,
  max = 100,
  thick,
  indeterminate,
  label,
}: {
  value?: number;
  max?: number;
  thick?: boolean;
  indeterminate?: boolean;
  label?: string;
}) {
  const pct = indeterminate || value == null || max <= 0 ? 0 : Math.max(0, Math.min(100, (value / max) * 100));
  return (
    <div
      className={`progress${thick ? ' progress--thick' : ''}${indeterminate ? ' progress--indeterminate' : ''}`}
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={indeterminate ? undefined : Math.round(pct)}
    >
      <span style={{ width: `${pct}%` }} />
    </div>
  );
}

type Tone = 'default' | 'accent' | 'new' | 'ok' | 'warn' | 'danger';

export function Badge({ tone = 'default', children, ...rest }: { tone?: Tone; children: ReactNode } & HTMLAttributes<HTMLSpanElement>) {
  return (
    <span className={`badge${tone !== 'default' ? ` badge--${tone}` : ''}`} {...rest}>
      {children}
    </span>
  );
}

export function Skeleton({ width, height, style }: { width?: number | string; height?: number | string; style?: React.CSSProperties }) {
  return <div className="skeleton" style={{ width, height, ...style }} aria-hidden="true" />;
}

const BANNER_ICON = { info: Info, ok: CircleCheck, warn: TriangleAlert, danger: CircleAlert } as const;

export function Banner({
  tone = 'info',
  title,
  children,
  action,
}: {
  tone?: 'info' | 'ok' | 'warn' | 'danger';
  title?: string;
  children?: ReactNode;
  action?: ReactNode;
}) {
  const Icon = BANNER_ICON[tone];
  return (
    <div className={`banner${tone !== 'info' ? ` banner--${tone}` : ''}`} role={tone === 'danger' || tone === 'warn' ? 'alert' : 'status'}>
      <Icon size={18} aria-hidden="true" />
      <div className="banner__text">
        {title && <strong>{title}</strong>}
        {children && <span className="muted">{children}</span>}
      </div>
      {action}
    </div>
  );
}

export function EmptyState({
  icon,
  title,
  children,
  action,
  blinds,
}: {
  icon?: ReactNode;
  title: string;
  children?: ReactNode;
  action?: ReactNode;
  /** The slatted-light motif behind the message. */
  blinds?: boolean;
}) {
  return (
    <div className="empty">
      {blinds && <div className="blinds" aria-hidden="true" />}
      {icon && <div className="empty__icon">{icon}</div>}
      <h2>{title}</h2>
      {children && <p>{children}</p>}
      {action}
    </div>
  );
}
