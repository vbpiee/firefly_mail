import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import QRCode from 'qrcode';
import { HelpButton, HelpTopic } from './HelpModal';

export type Identity = {
  pk_fp: string;
  nickname: string;
  ed25519_pk: string;
  x25519_pk: string;
};

export type IdentitySettingRow = [Identity, boolean, boolean, boolean];

export function shortId(fp: string) {
  return 'FH-' + fp.slice(0, 4).toUpperCase() + '-' + fp.slice(4, 8).toUpperCase();
}

export function verifyWords(fp: string): string[] {
  return (
    fp
      .slice(8, 16)
      .match(/../g)
      ?.map(byte => {
        const n = parseInt(byte, 16);
        return (
          '春夏秋冬晨暮晴霜星月云雪风雨山海'[n >> 4] +
          '灯舟竹石茶泉松桥帆羽叶花林钟铃谷'[n & 15]
        );
      }) || []
  );
}

export function encodeCard(identity: Identity): string {
  const { nickname, ed25519_pk, x25519_pk } = identity;
  const bytes = new TextEncoder().encode(JSON.stringify({ v: 31, nickname, ed25519_pk, x25519_pk }));
  return (
    'FFCARD://' +
    btoa(Array.from(bytes, b => String.fromCharCode(b)).join(''))
      .replace(/\+/g, '-')
      .replace(/\//g, '_')
      .replace(/=+$/, '')
  );
}

export function IdentityCard({
  identity,
  onToast,
  extraAction,
}: {
  identity: Identity;
  onToast?: (msg: string) => void;
  extraAction?: React.ReactNode;
}) {
  const { pk_fp, nickname } = identity;
  const words = verifyWords(pk_fp);
  const card = encodeCard(identity);
  const [qr, setQr] = useState('');

  useEffect(() => {
    let current = true;
    QRCode.toDataURL(card, { width: 240 })
      .then((url: string) => {
        if (current) setQr(url);
      })
      .catch(() => setQr(''));
    return () => {
      current = false;
    };
  }, [card]);

  async function copy(text: string, label: string) {
    try {
      await navigator.clipboard.writeText(text);
      onToast?.(`已复制${label}`);
    } catch {
      onToast?.('请手动全选下方文本框复制');
    }
  }

  return (
    <section className="identity card-box tinted">
      <div className="identity-card-panel">
        <div className="identity-qr-box">
          {qr && <img src={qr} alt="身份核验二维码" />}
          <small className="muted">FFCARD 离线名片码</small>
        </div>
        <div className="identity-info">
          <h2>{nickname}</h2>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', marginBottom: 8 }}>
            <b className="badge badge-firefly mono">{shortId(pk_fp)}</b>
            <span>{words.join(' · ')}</span>
          </div>
          <p className="muted" style={{ margin: '6px 0 4px', fontSize: 12 }}>完整公钥指纹</p>
          <code>{pk_fp}</code>
        </div>
      </div>
      <div className="identity-card-footer">
        <label style={{ display: 'block', marginTop: 12 }}>
          <span style={{ fontSize: 12, fontWeight: 600 }}>离线核验名片</span>
          <textarea readOnly rows={3} value={card} />
        </label>
        <div className="page-actions" style={{ marginTop: 10 }}>
          <button type="button" className="primary" onClick={() => copy(card, ' FFCARD 名片')}>
            复制 FFCARD 名片
          </button>
          <button type="button" className="secondary" onClick={() => copy(pk_fp, '完整指纹')}>
            复制指纹
          </button>
          {extraAction}
        </div>
      </div>
    </section>
  );
}

export function IdentityWorkspace({
  selectedFp,
  onSelect,
  onChange,
  onDeleted,
  onNewIdentity,
  onOpenHelp,
  onToast,
}: {
  selectedFp: string;
  onSelect: (fp: string) => void;
  onChange: (list: Identity[], allRows?: IdentitySettingRow[]) => void;
  onDeleted: () => void;
  onNewIdentity: () => void;
  onOpenHelp: (topic: HelpTopic) => void;
  onToast: (msg: string) => void;
}) {
  const [rows, setRows] = useState<IdentitySettingRow[]>([]);
  const [error, setError] = useState('');
  const [target, setTarget] = useState<Identity | null>(null);
  const [deleting, setDeleting] = useState(false);

  const [backupId, setBackupId] = useState<Identity | null>(null);
  const [mnemonic, setMnemonic] = useState<string | null>(null);
  const [passphrase, setPassphrase] = useState('');
  const [ffkey, setFfkey] = useState('');
  const [backupBusy, setBackupBusy] = useState(false);

  const [restoreOpen, setRestoreOpen] = useState(false);
  const [restoreMode, setRestoreMode] = useState<'mnemonic' | 'ffkey'>('mnemonic');
  const [restoreNick, setRestoreNick] = useState('');
  const [restoreText, setRestoreText] = useState('');
  const [restorePass, setRestorePass] = useState('');
  const [restoreBusy, setRestoreBusy] = useState(false);

  async function reload() {
    const list = await invoke<IdentitySettingRow[]>('identity_settings');
    setRows(list);
    onChange(
      list.filter(([, enabled]) => enabled).map(([id]) => id),
      list,
    );
  }

  useEffect(() => {
    reload().catch(e => setError(String(e)));
  }, []);

  async function toggleActive(fp: string, active: boolean) {
    try {
      await invoke('set_identity_active', { fp, active });
      await reload();
      setError('');
    } catch (e) {
      setError(String(e));
    }
  }

  async function remove() {
    if (!target) return;
    setDeleting(true);
    try {
      await invoke('delete_identity', { fp: target.pk_fp });
      setTarget(null);
      await reload();
      onDeleted();
      onToast('已永久删除身份及其本机邮件数据');
    } catch (e) {
      setError(String(e));
    } finally {
      setDeleting(false);
    }
  }

  async function openBackup(id: Identity) {
    setError('');
    setBackupId(id);
    setPassphrase('');
    setFfkey('');
    try {
      setMnemonic(await invoke<string | null>('export_mnemonic', { fp: id.pk_fp }));
    } catch (e) {
      setMnemonic(null);
      setError(String(e));
    }
  }

  async function generateFfkey() {
    if (!backupId) return;
    setBackupBusy(true);
    setError('');
    try {
      const result = await invoke<string>('export_ffkey', { fp: backupId.pk_fp, passphrase });
      setFfkey(result);
    } catch (e) {
      setError(String(e));
    } finally {
      setBackupBusy(false);
    }
  }

  async function confirmBackedUp() {
    if (!backupId) return;
    setBackupBusy(true);
    try {
      await invoke('mark_backed_up', { fp: backupId.pk_fp });
      await reload();
      setBackupId(null);
      onToast('已标记该身份为已备份');
    } catch (e) {
      setError(String(e));
    } finally {
      setBackupBusy(false);
    }
  }

  async function submitRestore(e: React.FormEvent) {
    e.preventDefault();
    setRestoreBusy(true);
    setError('');
    try {
      const restored =
        restoreMode === 'mnemonic'
          ? await invoke<Identity>('restore_mnemonic', { nickname: restoreNick, words: restoreText })
          : await invoke<Identity>('restore_ffkey', {
              payload: restoreText,
              passphrase: restorePass,
              nickname: restoreNick.trim() || null,
            });
      await reload();
      onSelect(restored.pk_fp);
      setRestoreOpen(false);
      setRestoreNick('');
      setRestoreText('');
      setRestorePass('');
      onDeleted();
      onToast(`身份「${restored.nickname}」已恢复并解锁解密待收队列`);
    } catch (e) {
      setError(String(e));
    } finally {
      setRestoreBusy(false);
    }
  }

  const current = rows.find(([id]) => id.pk_fp === selectedFp)?.[0] || rows[0]?.[0] || null;

  return (
    <div className="page-wrap">
      <div className="page-header">
        <div>
          <h2>我的身份与密钥备份</h2>
          <p className="sub">同一本地账号可管理多个独立分身，支持 18 词中文助记词与口令加密 `.ffkey` 备份恢复</p>
        </div>
        <div className="page-actions">
          <HelpButton onClick={() => onOpenHelp('identity')} label="备份与恢复帮助" />
          <button
            type="button"
            className="secondary"
            onClick={() => {
              setError('');
              setRestoreOpen(true);
            }}
          >
            从备份恢复身份
          </button>
          <button type="button" className="primary" onClick={onNewIdentity}>
            + 新建身份
          </button>
        </div>
      </div>

      {error && !target && !backupId && !restoreOpen && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <div className="split-layout">
        <div className="list-stack">
          {!rows.length && (
            <div className="card-box tinted">
              <p className="muted" style={{ margin: 0 }}>请新建身份或从备份恢复身份。</p>
            </div>
          )}
          {rows.map(([id, active, backedUp]) => (
            <div
              key={id.pk_fp}
              className={`select-card ${current?.pk_fp === id.pk_fp ? 'active' : ''}`}
              onClick={() => onSelect(id.pk_fp)}
            >
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                <strong>{id.nickname}</strong>
                <span className={`badge ${backedUp ? 'badge-verified' : 'badge-unverified'}`}>
                  {backedUp ? '已备份' : '建议备份'}
                </span>
              </div>
              <div className="muted mono" style={{ margin: '4px 0 8px' }}>
                {shortId(id.pk_fp)} · {verifyWords(id.pk_fp).join('·')}
              </div>
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  paddingTop: 8,
                  borderTop: '1px solid var(--ff-border)',
                }}
                onClick={e => e.stopPropagation()}
              >
                <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 12.5 }}>
                  <input
                    type="checkbox"
                    checked={active}
                    onChange={e => toggleActive(id.pk_fp, e.target.checked)}
                  />
                  启用身份
                </label>
                <div style={{ display: 'flex', gap: 6 }}>
                  <button
                    type="button"
                    className="soft-btn"
                    style={{ padding: '4px 9px', fontSize: 12 }}
                    onClick={() => openBackup(id)}
                  >
                    备份密钥
                  </button>
                  <button
                    type="button"
                    className="danger-link"
                    onClick={() => {
                      setTarget(id);
                      setError('');
                    }}
                  >
                    删除身份
                  </button>
                </div>
              </div>
            </div>
          ))}
        </div>

        <div>
          {current ? (
            <IdentityCard
              identity={current}
              onToast={onToast}
              extraAction={
                <button type="button" className="soft-btn" onClick={() => openBackup(current)}>
                  备份密钥 / 助记词
                </button>
              }
            />
          ) : (
            <div className="card-box tinted">
              <p className="muted">请新建或启用发信身份以查看离线名片与二维码。</p>
            </div>
          )}
        </div>
      </div>

      {target && (
        <div className="overlay">
          <section className="card" role="alertdialog" aria-modal="true" aria-labelledby="delete-title">
            <h2 id="delete-title">删除「{target.nickname}」？</h2>
            <b className="mono">{shortId(target.pk_fp)}</b>
            <p>
              删除身份后将永久丢失本机属于这个身份的所有邮件数据，包括收件、已发送归档和草稿。此操作无法撤销。若该身份曾绑定在某块 U 盘上，请在下次插盘时更新绑定名单。
            </p>
            {error && <p role="alert" className="error">{error}</p>}
            <div className="modal-actions">
              <button autoFocus className="secondary" disabled={deleting} onClick={() => setTarget(null)}>
                取消
              </button>
              <button className="danger" disabled={deleting} onClick={remove}>
                确认永久删除
              </button>
            </div>
          </section>
        </div>
      )}

      {backupId && (
        <div className="overlay" onClick={e => { if (e.target === e.currentTarget && !backupBusy) setBackupId(null); }}>
          <section className="card modal-wide" role="dialog" aria-modal="true" aria-labelledby="backup-title">
            <div className="modal-head">
              <h3 id="backup-title">离线备份「{backupId.nickname}」密钥</h3>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <button type="button" className="help-btn" onClick={() => onOpenHelp('identity')}>
                  <span className="help-dot">?</span>查看说明
                </button>
                <button type="button" className="icon-close" onClick={() => setBackupId(null)}>✕</button>
              </div>
            </div>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>
              <strong>首选建议纸面抄写 18 词助记词（128-bit 熵，不可暴力破解）</strong>；若导出加密 `.ffkey` 文件，请设置 ≥ 12 位高强度口令并仅存于离线私密介质，切勿随意拍照留存或上传网盘。
            </p>
            {mnemonic ? (
              <div>
                <strong style={{ fontSize: 13 }}>18 词中文助记词（含校验和）</strong>
                <div className="mnemonic-grid">
                  {mnemonic.split(/\s+/).map((w, i) => (
                    <div className="mnemonic-cell" key={i}>
                      <span>{i + 1}.</span>
                      {w}
                    </div>
                  ))}
                </div>
              </div>
            ) : (
              <p className="muted" style={{ fontSize: 12.5 }}>
                该身份为早期随机密钥创建，支持下方口令加密 `.ffkey` 备份导出。
              </p>
            )}
            <div className="card-box tinted" style={{ marginTop: 10 }}>
              <strong style={{ fontSize: 13 }}>导出加密备份包（.ffkey · Argon2id 64 MiB）</strong>
              <label style={{ margin: '8px 0' }}>
                设置备份口令（至少 12 位，建议字母+数字+符号，恢复时使用）
                <input
                  type="password"
                  value={passphrase}
                  placeholder="请输入至少 12 位备份口令"
                  onChange={e => setPassphrase(e.target.value)}
                />
              </label>
              <button
                type="button"
                className="soft-btn"
                disabled={backupBusy || passphrase.length < 12}
                onClick={generateFfkey}
              >
                生成加密备份串
              </button>
              {ffkey && (
                <div style={{ marginTop: 10 }}>
                  <textarea readOnly rows={3} value={ffkey} />
                  <div className="page-actions" style={{ marginTop: 8 }}>
                    <a
                      className="secondary"
                      style={{ textDecoration: 'none' }}
                      download={`${backupId.nickname}-${shortId(backupId.pk_fp)}.ffkey`}
                      href={`data:text/plain;charset=utf-8,${encodeURIComponent(ffkey)}`}
                    >
                      下载 .ffkey 备份文件
                    </a>
                  </div>
                </div>
              )}
            </div>
            {error && <p role="alert" className="error">{error}</p>}
            <div className="modal-actions">
              <button type="button" className="secondary" disabled={backupBusy} onClick={() => setBackupId(null)}>
                稍后备份
              </button>
              <button type="button" className="primary" disabled={backupBusy} onClick={confirmBackedUp}>
                我已妥善保存
              </button>
            </div>
          </section>
        </div>
      )}

      {restoreOpen && (
        <div className="overlay" onClick={e => { if (e.target === e.currentTarget && !restoreBusy) setRestoreOpen(false); }}>
          <form className="card modal-wide" role="dialog" aria-modal="true" aria-labelledby="restore-title" onSubmit={submitRestore}>
            <div className="modal-head">
              <h3 id="restore-title">从备份恢复身份</h3>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <button type="button" className="help-btn" onClick={() => onOpenHelp('identity')}>
                  <span className="help-dot">?</span>查看说明
                </button>
                <button type="button" className="icon-close" onClick={() => setRestoreOpen(false)}>✕</button>
              </div>
            </div>
            <div className="tab-strip" style={{ marginBottom: 12 }}>
              <button type="button" className={restoreMode === 'mnemonic' ? 'active' : ''} onClick={() => { setRestoreMode('mnemonic'); setError(''); }}>
                18 词中文助记词
              </button>
              <button type="button" className={restoreMode === 'ffkey' ? 'active' : ''} onClick={() => { setRestoreMode('ffkey'); setError(''); }}>
                .ffkey 加密备份
              </button>
            </div>
            <label>
              身份昵称{restoreMode === 'ffkey' ? '（留空沿用备份昵称）' : ''}
              <input
                required={restoreMode === 'mnemonic'}
                maxLength={64}
                placeholder="例如：家庭私密号"
                value={restoreNick}
                onChange={e => setRestoreNick(e.target.value)}
              />
            </label>
            {restoreMode === 'ffkey' && (
              <div style={{ marginBottom: 8 }}>
                <label className="file-btn" style={{ display: 'inline-flex', margin: 0 }}>
                  导入 .ffkey 文件
                  <input
                    type="file"
                    accept=".ffkey,.txt"
                    onChange={async e => {
                      const f = e.target.files?.[0];
                      if (f) setRestoreText((await f.text()).trim());
                    }}
                  />
                </label>
              </div>
            )}
            <label>
              {restoreMode === 'mnemonic' ? '18 个中文助记词（可用空格或顿号分隔）' : 'FFKEY31:// 备份内容'}
              <textarea
                required
                rows={3}
                value={restoreText}
                placeholder={restoreMode === 'mnemonic' ? '春灯 夏舟 ...（共 18 个词）' : 'FFKEY31://...'}
                onChange={e => setRestoreText(e.target.value)}
              />
            </label>
            {restoreMode === 'ffkey' && (
              <label>
                备份口令
                <input
                  required
                  type="password"
                  value={restorePass}
                  placeholder="导出时设置的口令"
                  onChange={e => setRestorePass(e.target.value)}
                />
              </label>
            )}
            {error && <p role="alert" className="error">{error}</p>}
            <div className="modal-actions">
              <button type="button" className="secondary" disabled={restoreBusy} onClick={() => setRestoreOpen(false)}>
                取消
              </button>
              <button type="submit" className="primary" disabled={restoreBusy}>
                确认恢复身份
              </button>
            </div>
          </form>
        </div>
      )}
    </div>
  );
}
