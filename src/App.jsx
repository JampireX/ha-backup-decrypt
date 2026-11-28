import { useCallback, useEffect, useRef, useState } from 'react';
import * as api from './api.js';
import Icon from './Icons.jsx';
import BackupInfo from './BackupInfo.jsx';
import UpdateBar, { UpdateFooter } from './UpdateBar.jsx';
import { useFitWindow } from './fitWindow.js';
import { errorText, formatBytes, t } from './strings.js';

const KEY_CHECK_DELAY_MS = 400;
const UNPACK_STORAGE = 'unpack';

/** Paths copied with Explorer's "Copy as path" come in quotes. */
function cleanPath(text) {
  return text.trim().replace(/^"(.*)"$/s, '$1').trim();
}

/** Folder part of a Windows or POSIX path. */
function parentFolder(path) {
  if (!path) return null;
  const cut = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
  return cut > 0 ? path.slice(0, cut) : null;
}

function isKeyFile(path) {
  return /\.txt$/i.test(path);
}

function useStoredFlag(name, fallback) {
  const [value, setValue] = useState(() => {
    const stored = localStorage.getItem(name);
    return stored == null ? fallback : stored === '1';
  });
  const update = useCallback(
    (next) => {
      setValue(next);
      localStorage.setItem(name, next ? '1' : '0');
    },
    [name],
  );
  return [value, update];
}

function ErrorBox({ error }) {
  if (!error) return null;
  return (
    <div className="message message-error" role="alert">
      <Icon name="alert" />
      <div>
        <div>{errorText(error)}</div>
        {error.detail && <div className="message-detail selectable">{error.detail}</div>}
      </div>
    </div>
  );
}

/** Key check result, shown on the right of the key card's header. */
function KeyStatus({ state }) {
  if (state.status === 'error') {
    return (
      <span className="key-status err" title={errorText(state.error)}>
        <Icon name="alert" size={14} />
        {errorText(state.error)}
      </span>
    );
  }
  const map = {
    checking: ['spinner', 'muted', t.keyChecking],
    valid: ['check', 'ok', state.normalized ? t.keyValidNormalized : t.keyValid],
    invalid: ['x', 'err', t.keyInvalid],
  };
  const entry = map[state.status];
  if (!entry) return null;
  const [icon, tone, text] = entry;
  return (
    <span className={`key-status ${tone}`}>
      <Icon name={icon} size={14} />
      {text}
    </span>
  );
}

/** Takes the place of the Decrypt button while the job runs. */
function Progress({ progress, info, cancelling, onCancel }) {
  const total = progress?.total || info?.size || 0;
  const read = progress?.read || 0;
  const percent = total > 0 ? Math.min(100, Math.floor((read / total) * 100)) : 0;
  const member = info?.members.find((m) => m.name === progress?.member);
  const memberLabel = member?.title ? `${member.title} · ${member.name}` : progress?.member;
  return (
    <div className="progress" aria-live="polite">
      <div className="progress-head">
        <span className="progress-member">{memberLabel || t.preparing}</span>
        <span className="progress-count">
          {t.files(progress?.files || 0)} · {formatBytes(progress?.written || 0)}
        </span>
        <span className="progress-percent">{percent}%</span>
      </div>
      <div className="progress-track">
        <div className="progress-fill" style={{ transform: `scaleX(${percent / 100})` }} />
      </div>
      <div className="progress-foot">
        <span className="progress-file selectable" title={progress?.file || ''}>
          {progress?.file || ' '}
        </span>
        <button type="button" className="button small" onClick={onCancel} disabled={cancelling}>
          {cancelling ? t.cancelling : t.cancel}
        </button>
      </div>
    </div>
  );
}

/** Takes the place of the Decrypt button when the job is done. */
function Result({ outcome, onOpen, onAgain }) {
  const { stats } = outcome;
  const notes = [];
  if (stats.renamed) notes.push(t.statsRenamed(stats.renamed));
  if (stats.symlinks) notes.push(t.statsSymlinks(stats.symlinks));
  if (stats.skipped) notes.push(t.statsSkipped(stats.skipped));
  if (outcome.keyNormalized) notes.push(t.keyNormalizedNote);
  for (const warning of outcome.warnings) {
    if (warning.code === 'not_archive') notes.push(t.warnNotArchive(warning.member));
  }
  return (
    <div className="result">
      <div className="result-head">
        <span className="result-badge">
          <Icon name="check" size={14} />
        </span>
        <span className="result-title">{t.doneTitle}</span>
        <span className="result-sub">
          {t.files(stats.files)} · {formatBytes(stats.bytes)}
        </span>
      </div>
      {notes.length > 0 && (
        <ul className="result-notes">
          {notes.map((note) => (
            <li key={note}>{note}</li>
          ))}
        </ul>
      )}
      <div className="actions">
        <button type="button" className="button primary" onClick={onOpen}>
          <Icon name="folder" />
          {t.openFolder}
        </button>
        <button type="button" className="button" onClick={onAgain}>
          {t.again}
        </button>
      </div>
    </div>
  );
}

export default function App() {
  const [pathInput, setPathInput] = useState('');
  const [path, setPath] = useState('');
  // Bumped on every open, so choosing the same file again reads it again (after a network hiccup).
  const [reload, setReload] = useState(0);
  const [info, setInfo] = useState(null);
  const [inspecting, setInspecting] = useState(false);
  const [inspectError, setInspectError] = useState(null);
  const [key, setKey] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [keyState, setKeyState] = useState({ status: 'idle' });
  const [keyError, setKeyError] = useState(null);
  const [unpack, setUnpack] = useStoredFlag(UNPACK_STORAGE, true);
  // Folder in which the result folder is created; null = the backup's own folder.
  const [outputParent, setOutputParent] = useState(null);
  const [customOutput, setCustomOutput] = useState(null);
  const [running, setRunning] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [progress, setProgress] = useState(null);
  const [outcome, setOutcome] = useState(null);
  const [jobError, setJobError] = useState(null);
  const [dragging, setDragging] = useState(false);
  const [version, setVersion] = useState('');
  const [update, setUpdate] = useState(null);
  const pathRef = useRef('');
  const keyInputRef = useRef(null);
  const contentRef = useRef(null);
  const innerRef = useRef(null);

  // The window takes the height of its content and is shown once it has it.
  useFitWindow(
    () => {
      const content = contentRef.current;
      const inner = innerRef.current;
      if (!content || !inner) return window.innerHeight;
      const style = getComputedStyle(content);
      const chrome = window.innerHeight - content.clientHeight;
      return chrome + inner.offsetHeight + parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    },
    () => [innerRef.current, contentRef.current],
    () => api.showWindow().catch(() => {}),
  );

  const openBackup = useCallback((raw) => {
    const next = cleanPath(raw);
    setPathInput(next);
    setPath(next);
    setReload((count) => count + 1);
    setOutputParent(null);
    setOutcome(null);
    setJobError(null);
    setProgress(null);
  }, []);

  const loadKeyFile = useCallback(async (file) => {
    setKeyError(null);
    try {
      setKey(await api.readKeyFile(file));
    } catch (error) {
      setKeyError(error);
    }
  }, []);

  useEffect(() => {
    pathRef.current = path;
  }, [path]);

  useEffect(() => {
    api.appVersion().then(setVersion).catch(() => {});
    api.updateStatus().then(setUpdate).catch(() => {});
    const subscriptions = [
      api.onUpdate(setUpdate),
      api.onProgress(setProgress),
      api.onFinished(({ outcome: done, error }) => {
        setRunning(false);
        setCancelling(false);
        setOutcome(done || null);
        setJobError(error || null);
        // The proposed output folder changes once the previous one exists.
        if (pathRef.current) api.inspectBackup(pathRef.current).then(setInfo).catch(() => {});
      }),
    ];
    return () => subscriptions.forEach((promise) => promise.then((unlisten) => unlisten()));
  }, []);

  useEffect(() => {
    const subscription = api.onDragDrop((payload) => {
      if (payload.type === 'enter' || payload.type === 'over') setDragging(true);
      else if (payload.type === 'leave') setDragging(false);
      else if (payload.type === 'drop') {
        setDragging(false);
        const dropped = payload.paths?.[0];
        if (!dropped || running) return;
        if (isKeyFile(dropped)) loadKeyFile(dropped);
        else openBackup(dropped);
      }
    });
    return () => {
      subscription.then((unlisten) => unlisten());
    };
  }, [running, openBackup, loadKeyFile]);

  useEffect(() => {
    if (!path) {
      setInfo(null);
      setInspectError(null);
      setInspecting(false);
      return undefined;
    }
    let stale = false;
    setInspecting(true);
    setInfo(null);
    setInspectError(null);
    api
      .inspectBackup(path)
      .then((result) => !stale && setInfo(result))
      .catch((error) => !stale && setInspectError(error))
      .finally(() => !stale && setInspecting(false));
    return () => {
      stale = true;
    };
  }, [path, reload]);

  const infoPath = info?.path;

  // Preview of the result folder in the chosen folder (numbered if the name is taken there).
  useEffect(() => {
    if (!infoPath || !outputParent) {
      setCustomOutput(null);
      return undefined;
    }
    let stale = false;
    api
      .outputDir(infoPath, outputParent)
      .then((dir) => !stale && setCustomOutput(dir))
      .catch(() => !stale && setCustomOutput(null));
    return () => {
      stale = true;
    };
  }, [infoPath, outputParent, info]);
  const outputPreview = (outputParent && customOutput) || info?.outputDir;
  const encrypted = info ? info.encryption !== 'none' : null;

  useEffect(() => {
    if (!infoPath) {
      setKeyState({ status: 'idle' });
      return undefined;
    }
    if (!encrypted) {
      setKeyState({ status: 'notNeeded' });
      return undefined;
    }
    if (!key.trim()) {
      setKeyState({ status: 'idle' });
      return undefined;
    }
    let stale = false;
    setKeyState({ status: 'checking' });
    const timer = setTimeout(() => {
      api
        .checkKey(infoPath, key)
        .then((result) => !stale && setKeyState({ status: result.status, normalized: result.normalized }))
        .catch((error) => !stale && setKeyState({ status: 'error', error }));
    }, KEY_CHECK_DELAY_MS);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  }, [infoPath, encrypted, key]);

  useEffect(() => {
    if (encrypted && !key) keyInputRef.current?.focus();
  }, [encrypted, infoPath]); // eslint-disable-line react-hooks/exhaustive-deps

  const keyReady = encrypted === false || ['valid', 'checking', 'error'].includes(keyState.status);
  const canStart = Boolean(info) && !running && !inspecting && keyReady;

  const start = async () => {
    if (!canStart) return;
    setRunning(true);
    setCancelling(false);
    setOutcome(null);
    setJobError(null);
    setProgress(null);
    try {
      await api.startDecrypt(info.path, encrypted ? key : '', unpack, outputParent);
    } catch (error) {
      setRunning(false);
      setJobError(error);
    }
  };

  const cancel = () => {
    setCancelling(true);
    api.cancelDecrypt().catch(() => {});
  };

  const browse = async () => {
    const picked = await api.pickFile([
      { name: t.haBackup, extensions: ['tar'] },
      { name: t.allFiles, extensions: ['*'] },
    ]);
    if (picked) openBackup(picked);
  };

  const browseKey = async () => {
    const picked = await api.pickFile([
      { name: t.textFiles, extensions: ['txt'] },
      { name: t.allFiles, extensions: ['*'] },
    ]);
    if (picked) loadKeyFile(picked);
  };

  const chooseOutput = async () => {
    const picked = await api.pickFolder(outputParent || parentFolder(info?.path));
    if (picked) {
      setOutputParent(picked);
      setOutcome(null);
      setJobError(null);
    }
  };

  const reset = () => {
    setOutputParent(null);
    setOutcome(null);
    setJobError(null);
    setPathInput('');
    setPath('');
    setKey('');
  };

  return (
    <div className="app">
      <UpdateBar status={update} busy={running} />

      <main className="content" ref={contentRef}>
        <div className="content-inner" ref={innerRef}>
          <section className="card">
            <form
              className="row"
              onSubmit={(event) => {
                event.preventDefault();
                openBackup(pathInput);
              }}
            >
              <input
                id="backup-path"
                className="input mono"
                aria-label={t.backupLabel}
                value={pathInput}
                placeholder={t.pathPlaceholder}
                spellCheck={false}
                autoComplete="off"
                disabled={running}
                onChange={(event) => setPathInput(event.target.value)}
                onBlur={() => cleanPath(pathInput) !== path && openBackup(pathInput)}
              />
              <button type="button" className="button" onClick={browse} disabled={running}>
                <Icon name="file" />
                {t.browse}
              </button>
            </form>
            {inspecting && (
              <div className="hint">
                <Icon name="spinner" size={14} />
                {t.inspecting}
              </div>
            )}
            <ErrorBox error={inspectError} />
            {info && <BackupInfo info={info} />}
          </section>

          {info && encrypted && (
            <section className="card">
              <div className="card-head">
                <label className="field-label" htmlFor="backup-key">
                  {t.keyLabel}
                </label>
                <KeyStatus state={keyState} />
              </div>
              <div className="row">
                <div className={`input-wrap key-${keyState.status}`}>
                  <input
                    id="backup-key"
                    ref={keyInputRef}
                    className="input mono"
                    type={showKey ? 'text' : 'password'}
                    value={key}
                    placeholder={t.keyPlaceholder}
                    title={t.keyHint}
                    spellCheck={false}
                    autoComplete="off"
                    disabled={running}
                    onChange={(event) => {
                      setKey(event.target.value);
                      setKeyError(null);
                    }}
                    onKeyDown={(event) => event.key === 'Enter' && start()}
                  />
                  <button
                    type="button"
                    className="icon-button"
                    title={showKey ? t.hideKey : t.showKey}
                    aria-label={showKey ? t.hideKey : t.showKey}
                    onClick={() => setShowKey(!showKey)}
                  >
                    <Icon name={showKey ? 'eyeOff' : 'eye'} />
                  </button>
                </div>
                <button type="button" className="button" onClick={browseKey} disabled={running}>
                  <Icon name="key" />
                  {t.keyFromFile}
                </button>
              </div>
              {!key && <div className="hint">{t.keyHint}</div>}
              <ErrorBox error={keyError} />
            </section>
          )}

          {info && (
            <section className="card">
              <label className="check" title={t.unpackHint}>
                <input
                  type="checkbox"
                  checked={unpack}
                  disabled={running}
                  onChange={(event) => {
                    setUnpack(event.target.checked);
                    // Other options mean another run: bring the Decrypt button back.
                    setOutcome(null);
                    setJobError(null);
                  }}
                />
                <span className="check-title">{t.unpackLabel}</span>
                <span className="check-hint">{t.unpackHint}</span>
              </label>
              <div className="output">
                <span className="output-label">{t.outputLabel}</span>
                {/* Right-to-left box: a long path is cut at its start, the folder name stays visible. */}
                <span className="output-path selectable" title={outcome?.outputDir || outputPreview}>
                  <bdi>{outcome?.outputDir || outputPreview}</bdi>
                </span>
                {!running && (
                  <span className="output-actions">
                    <button type="button" className="link-button" title={t.changeOutputHint} onClick={chooseOutput}>
                      {t.changeOutput}
                    </button>
                    {outputParent && (
                      <button type="button" className="link-button" title={t.resetOutputHint} onClick={() => setOutputParent(null)}>
                        {t.resetOutput}
                      </button>
                    )}
                  </span>
                )}
              </div>
              {running && <Progress progress={progress} info={info} cancelling={cancelling} onCancel={cancel} />}
              {!running && outcome && (
                <Result outcome={outcome} onOpen={() => api.openFolder(outcome.outputDir).catch(setJobError)} onAgain={reset} />
              )}
              {!running && <ErrorBox error={jobError} />}
              {!running && !outcome && (
                <div className="actions">
                  <button type="button" className="button primary" onClick={start} disabled={!canStart}>
                    <Icon name={encrypted ? 'unlock' : 'archive'} />
                    {encrypted ? t.decrypt : t.extract}
                  </button>
                </div>
              )}
            </section>
          )}
        </div>
      </main>

      <footer className="statusbar">
        <span>v{version}</span>
        <UpdateFooter status={update} />
      </footer>

      {dragging && !running && (
        <div className="drop-overlay">
          <div className="drop-box">
            <Icon name="download" size={32} />
            <div className="drop-title">{t.dropTitle}</div>
            <div className="drop-text">{t.dropText}</div>
          </div>
        </div>
      )}
    </div>
  );
}
