import { Component } from 'react';
import type { ErrorInfo, ReactNode } from 'react';

/**
 * An error while drawing a screen would leave an empty page (white, with the
 * light theme) and no way out but closing the app. This shows what happened,
 * so it can be reported, and offers the start screen again.
 */
export class ErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state: { error: Error | null } = { error: null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('[NovaDesk]', error, info.componentStack);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <div className="viewer-overlay crash">
        <div className="overlay-box">
          <h2>Qualcosa è andato storto</h2>
          <p>NovaDesk ha incontrato un errore e ha chiuso la schermata. Se si ripete, segnala il testo qui sotto.</p>
          <pre className="mono">{`${error.name}: ${error.message}`}</pre>
          <button className="btn btn-secondary btn-sm" onClick={() => this.setState({ error: null })}>
            Torna alla schermata iniziale
          </button>
        </div>
      </div>
    );
  }
}
