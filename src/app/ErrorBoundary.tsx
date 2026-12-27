import { Component, type ErrorInfo, type ReactNode } from 'react';
import { TriangleAlert } from 'lucide-react';

interface State {
  error: Error | null;
}

/** A screen that crashes while drawing shows a way out instead of a blank window. */
export class ErrorBoundary extends Component<{ children: ReactNode }, State> {
  override state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  override componentDidCatch(error: Error, info: ErrorInfo) {
    // the message only: nothing about the library leaves the window
    console.error('NOIR interface error:', error.message, info.componentStack);
  }

  override render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="splash" role="alert">
        <div className="empty">
          <div className="empty__icon">
            <TriangleAlert size={24} />
          </div>
          <h2>This screen stopped working</h2>
          <p>Your library is safe: nothing was changed. Reload to carry on.</p>
          <p className="quiet">{this.state.error.message}</p>
          <button type="button" className="btn btn--primary" onClick={() => window.location.reload()}>
            Reload
          </button>
        </div>
      </div>
    );
  }
}
