import { useState } from 'react';
import Icon from './Icons.jsx';
import { encryptionName, encryptionShort, formatBytes, formatDate, t } from './strings.js';

function memberIcon(member) {
  if (!member.archive) return 'file';
  if (member.name.startsWith('homeassistant.')) return 'home';
  return 'archive';
}

/** Backup summary in three lines; the member list opens on demand. */
export default function BackupInfo({ info }) {
  const [open, setOpen] = useState(false);
  const { meta } = info;
  const title = meta?.name || info.fileName;
  const kind = meta?.kind === 'full' ? t.typeFull : meta?.kind === 'partial' ? t.typePartial : meta?.kind;
  const facts = [
    kind,
    meta?.homeassistant && `${t.metaVersion} ${meta.homeassistant}`,
    formatDate(meta?.date),
    info.layout === 'single' && t.singleNote,
  ].filter(Boolean);

  return (
    <div className="backup">
      <div className="backup-head">
        <Icon name={info.encryption === 'none' ? 'unlock' : 'lock'} />
        <span className="backup-title selectable" title={title}>
          {title}
        </span>
        <span className="backup-size">{formatBytes(info.size)}</span>
      </div>
      <div className="backup-facts">
        {facts.map((fact) => (
          <span key={fact}>{fact}</span>
        ))}
        <span title={encryptionName(info.encryption)}>{encryptionShort(info.encryption)}</span>
      </div>
      {info.layout === 'archive' && !meta && <div className="message message-warn">{t.noMeta}</div>}
      {info.members.length > 1 && (
        <>
          <button type="button" className="disclosure" aria-expanded={open} onClick={() => setOpen(!open)}>
            <Icon name="chevron" size={14} className={open ? 'turned' : ''} />
            {t.contents(info.members.length)}
          </button>
          {open && (
            <ul className="members">
              {info.members.map((member) => (
                <li key={member.name} className="member">
                  <Icon name={memberIcon(member)} size={14} />
                  <span className="member-name">
                    {member.title && <span className="member-title">{member.title}</span>}
                    <span className="member-file mono">{member.name}</span>
                  </span>
                  <span className="member-size">{formatBytes(member.size)}</span>
                  <span
                    className={`member-lock ${member.encryption === 'none' ? 'off' : 'on'}`}
                    title={member.encryption === 'none' ? t.notEncrypted : `${t.encrypted}: ${encryptionName(member.encryption)}`}
                  >
                    <Icon name={member.encryption === 'none' ? 'unlock' : 'lock'} size={13} />
                  </span>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </div>
  );
}
