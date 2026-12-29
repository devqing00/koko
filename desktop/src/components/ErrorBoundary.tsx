import { Component, type ErrorInfo, type ReactNode } from 'react';

interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
  copied: boolean;
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null, copied: false };

  static getDerivedStateFromError(error: Error): Partial<State> {
    return { error };
  }

  componentDidCatch(_error: Error, _info: ErrorInfo) {
    // Error is rendered directly inside the recovery card so users can copy & report it.
  }

  private handleCopy = () => {
    const err = this.state.error;
    if (!err) return;
    const text = `${err.name}: ${err.message}\n${err.stack ?? ''}`.trim();
    void navigator.clipboard?.writeText(text).then(() => {
      this.setState({ copied: true });
      window.setTimeout(() => this.setState({ copied: false }), 1600);
    });
  };

  render() {
    if (!this.state.error) return this.props.children;
    const msg = this.state.error.message || 'Unexpected UI error';
    return (
      <main className="eb-shell" role="alert">
        <div className="eb-card">
          <div className="eb-eyebrow">KOKO · RECOVERY</div>
          <h1 className="eb-title">Something went sideways</h1>
          <p className="eb-msg">{msg}</p>
          <div className="eb-actions">
            <button
              type="button"
              className="ns-btn-vermilion eb-btn"
              onClick={() => window.location.reload()}
            >
              Reload
            </button>
            <button
              type="button"
              className="ns-btn-outline eb-btn"
              onClick={this.handleCopy}
            >
              {this.state.copied ? 'Copied ✓' : 'Copy error'}
            </button>
          </div>
        </div>
      </main>
    );
  }
}
