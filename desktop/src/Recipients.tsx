import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Identity, shortId } from './Identity';

export type Contact = [Identity, string, boolean];

export default function Recipients({
  chosen,
  contacts,
  change,
}: {
  chosen: Identity[];
  contacts: Contact[];
  change: (list: Identity[]) => void;
}) {
  const [query, setQuery] = useState('');
  const [open, setOpen] = useState(false);
  const [activeIdx, setActiveIdx] = useState(0);
  const [error, setError] = useState('');

  const search = query.trim().toLowerCase();
  const available = contacts.filter(
    ([id, alias]) =>
      !chosen.some(c => c.pk_fp === id.pk_fp) &&
      [id.nickname, alias, id.pk_fp, shortId(id.pk_fp)].some(s => s.toLowerCase().includes(search)),
  );

  function select(id: Identity) {
    if (!chosen.some(c => c.pk_fp === id.pk_fp)) {
      change([...chosen, id]);
    }
    setQuery('');
    setOpen(false);
    setActiveIdx(0);
    setError('');
  }

  async function addCard() {
    try {
      select(await invoke<Identity>('decode_card', { card: query.trim() }));
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <div
      className="recipient-field"
      onBlur={e => {
        if (!e.currentTarget.contains(e.relatedTarget as Node)) {
          setOpen(false);
        }
      }}
    >
      <div className="address-box">
        {chosen.map(id => {
          const contact = contacts.find(([c]) => c.pk_fp === id.pk_fp);
          const verified = Boolean(contact?.[2]);
          const display = contact?.[1] || id.nickname;
          return (
            <button
              key={id.pk_fp}
              type="button"
              className={`recipient-chip ${verified ? 'verified' : 'unverified'}`}
              title={id.pk_fp}
              aria-label={`移除 ${display}`}
              onClick={() => change(chosen.filter(c => c.pk_fp !== id.pk_fp))}
            >
              <span>{display}</span>
              <span className="mono">{shortId(id.pk_fp)}</span>
              <span>{verified ? '✓已核验' : '!未核验'}</span>
              <span aria-hidden="true">×</span>
            </button>
          );
        })}
        <input
          id="address-search"
          autoComplete="off"
          placeholder="点击选择联系人、输入昵称/备注/短 ID，或粘贴 FFCARD:// 名片"
          value={query}
          onFocus={() => setOpen(true)}
          onClick={() => setOpen(true)}
          onChange={e => {
            setQuery(e.target.value);
            setOpen(true);
            setActiveIdx(0);
            setError('');
          }}
          onKeyDown={e => {
            if (e.key === 'Escape') {
              setOpen(false);
            } else if (e.key === 'Backspace' && !query && chosen.length) {
              change(chosen.slice(0, -1));
            } else if (e.key === 'ArrowDown') {
              e.preventDefault();
              setOpen(true);
              setActiveIdx(i => (available.length ? (i + 1) % available.length : 0));
            } else if (e.key === 'ArrowUp') {
              e.preventDefault();
              setOpen(true);
              setActiveIdx(i => (available.length ? (i - 1 + available.length) % available.length : 0));
            } else if (e.key === 'Enter') {
              if (search.startsWith('ffcard://') || search.startsWith('{')) {
                e.preventDefault();
                addCard();
              } else if (open && available.length) {
                e.preventDefault();
                const picked = available[Math.min(activeIdx, available.length - 1)];
                if (picked) select(picked[0]);
              }
            }
          }}
        />
      </div>
      {open && (
        <div className="address-menu">
          {available.map(([id, alias, verified], idx) => (
            <button
              key={id.pk_fp}
              type="button"
              style={idx === activeIdx ? { background: 'var(--ff-primary-soft)' } : undefined}
              title={id.pk_fp}
              onMouseDown={e => {
                e.preventDefault();
                select(id);
              }}
            >
              <span>
                <strong>{alias || id.nickname}</strong>
                {alias ? <span className="muted"> ({id.nickname})</span> : null}{' '}
                <span className="mono muted">{shortId(id.pk_fp)}</span>
              </span>
              <span className={`badge ${verified ? 'badge-verified' : 'badge-unverified'}`}>
                {verified ? '✓ 已核验' : '! 未核验'}
              </span>
            </button>
          ))}
          {search.startsWith('ffcard://') || search.startsWith('{') ? (
            <button type="button" onMouseDown={e => { e.preventDefault(); addCard(); }}>
              <span>使用粘贴的名片作为收件人</span>
              <span className="badge badge-unverified">! 未核验</span>
            </button>
          ) : (
            !available.length && <p>没有匹配的联系人，可直接粘贴 FFCARD:// 名片</p>
          )}
        </div>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
    </div>
  );
}
