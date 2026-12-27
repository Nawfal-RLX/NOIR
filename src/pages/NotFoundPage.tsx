import { Link } from 'react-router-dom';
import { Compass } from 'lucide-react';
import { EmptyState } from '@/components/ui';

export function NotFoundPage() {
  return (
    <div className="page page--center">
      <EmptyState
        blinds
        icon={<Compass size={24} />}
        title="This page does not exist"
        action={
          <Link to="/" className="btn btn--primary">
            Back to Home
          </Link>
        }
      >
        The link may be old, or the title was removed from your library.
      </EmptyState>
    </div>
  );
}
