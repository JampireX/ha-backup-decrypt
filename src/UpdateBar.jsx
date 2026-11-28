import { useState } from 'react';
import * as api from './api.js';
import Icon from './Icons.jsx';
import { errorText, t } from './strings.js';

function percentOf(status) {
  if (!status?.total) return null;
  return Math.min(100, Math.floor((status.downloaded / status.total) * 100));
}

/** Banner under the title: download progress and "restart" once the new version is in place. */
export default function UpdateBar({ status, busy }) {
  const [error, setError] = useState(null);
  if (!status) return null;
  if (status.phase === 'downloading') {
    return (
      <div className="update-bar">
        <Icon name="spinner" size={14} />
        <span>{t.updateDownloading(status.version, percentOf(status))}</span>
      </div>
    );
  }
  if (status.phase !== 'ready') return null;
  const restart = () => {
    setError(null);
    api.updateRestart().catch(setError);
  };
  return (
    <div className="update-bar ready">
      <Icon name="download" size={14} />
      <span className="update-text">{error ? errorText(error) : t.updateReady(status.version)}</span>
      <button type="button" className="button small primary" onClick={restart} disabled={busy}>
        <Icon name="refresh" size={14} />
        {t.restart}
      </button>
    </div>
  );
}

/** Status line text and a manual check. */
export function UpdateFooter({ status }) {
  const [checking, setChecking] = useState(false);
  if (!status) return null;
  if (status.phase === 'disabled') return <span className="muted">{t.devBuild}</span>;
  const check = () => {
    setChecking(true);
    api
      .updateCheck()
      .catch(() => {})
      .finally(() => setChecking(false));
  };
  const busy = checking || status.phase === 'checking' || status.phase === 'downloading';
  let text = null;
  if (status.phase === 'checking') text = t.updateChecking;
  else if (status.phase === 'upToDate') text = t.upToDate;
  else if (status.phase === 'error') text = t.updateError;
  return (
    <span className="update-footer">
      {text && (
        <span className={status.phase === 'error' ? 'err' : 'muted'} title={status.error || ''}>
          {text}
        </span>
      )}
      {status.phase !== 'ready' && status.phase !== 'downloading' && (
        <button type="button" className="link-button" onClick={check} disabled={busy}>
          {status.phase === 'error' ? t.retry : t.checkUpdates}
        </button>
      )}
    </span>
  );
}
