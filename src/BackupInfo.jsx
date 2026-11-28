import Icon from './Icons.jsx';
import { encryptionName, formatBytes, formatDate, t } from './strings.js';

function memberIcon(member) {
  if (!member.archive) return 'file';
  if (member.name.startsWith('homeassistant.')) return 'home';
  return 'archive';
}

export default function BackupInfo({ info }) {
  const { meta } = info;
  const title = meta?.name || info.fileName;
  const kind = meta?.kind === 'full' ? t.typeFull : meta?.kind === 'partial' ? t.typePartial : meta?.kind;
  const rows = [
    [t.metaCreated, formatDate(meta?.date)],
    [t.metaVersion, meta?.homeassistant],
    [t.metaType, kind],
    [t.metaSize, formatBytes(info.size)],
    [t.metaEncryption, encryptionName(info.encryption)],
  ].filter(([, value]) => value);

  return (
    <div className="backup">
      <div className="backup-title">
        <Icon name={info.encryption === 'none' ? 'unlock' : 'lock'} size={18} />
        <span className="selectable">{title}</span>
      </div>
      {info.layout === 'single' && <div className="hint">{t.singleNote}</div>}
      {info.layout === 'archive' && !meta && <div className="message message-warn">{t.noMeta}</div>}
      <dl className="meta">
        {rows.map(([label, value]) => (
          <div key={label} className="meta-row">
            <dt>{label}</dt>
            <dd className="selectable">{value}</dd>
          </div>
        ))}
      </dl>
      {info.members.length > 0 && (
        <>
          <div className="field-label">{t.contents}</div>
          <ul className="members">
            {info.members.map((member) => (
              <li key={member.name} className="member">
                <Icon name={memberIcon(member)} />
                <span className="member-name">
                  {member.title && <span className="member-title">{member.title}</span>}
                  <span className="member-file mono">{member.name}</span>
                </span>
                <span className="member-size">{formatBytes(member.size)}</span>
                <span
                  className={`member-lock ${member.encryption === 'none' ? 'off' : 'on'}`}
                  title={member.encryption === 'none' ? t.notEncrypted : `${t.encrypted}: ${encryptionName(member.encryption)}`}
                >
                  <Icon name={member.encryption === 'none' ? 'unlock' : 'lock'} size={14} />
                </span>
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}
