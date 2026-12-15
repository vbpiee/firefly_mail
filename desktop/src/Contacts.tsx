import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Identity, IdentityCard, shortId, verifyWords } from './Identity';
import { HelpButton, HelpTopic } from './HelpModal';
import { scanQrFromFile } from './qrScan';

type Contact = [Identity, string, boolean];
type ContactVerificationEvent = { action: string; method: string; note: string; at_time: number };
type QrCheckState = { matched: boolean; fp: string; nickname: string; message: string } | null;

const METHOD_LABELS: Record<string, string> = {
  QR_PHOTO: '回传二维码照片核对',
  VERIFY_CODE: 'VRF 确认码（100-bit）',
  IN_PERSON_WORDS: '短码 + 四个核验词人工核对',
  MANUAL_UNVERIFY: '手动取消核验',
  MANUAL: '手动核验',
};

async function verifyCode(fp: string) {
  const label = new TextEncoder().encode('FF_VERIFY31\0');
  const bytes = new Uint8Array(label.length + 32);
  bytes.set(label);
  bytes.set(
    fp.match(/../g)!.map(b => parseInt(b, 16)),
    label.length,
  );
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  const bits = Array.from(hash, b => b.toString(2).padStart(8, '0'))
    .join('')
    .slice(0, 100);
  const code = bits
    .match(/.{5}/g)!
    .map(b => '0123456789ABCDEFGHJKMNPQRSTVWXYZ'[parseInt(b, 2)])
    .join('');
  return 'VRF-' + code.match(/.{4}/g)!.join('-');
}

export default function Contacts({
  write,
  writePublic,
  onOpenHelp,
  onToast,
}: {
  write: (card: Identity) => void;
  writePublic: () => void;
  onOpenHelp: (topic: HelpTopic) => void;
  onToast: (msg: string) => void;
}) {
  const [list, setList] = useState<Contact[]>([]);
  const [search, setSearch] = useState('');
  const [input, setInput] = useState('');
  const [importOpen, setImportOpen] = useState(false);
  const [card, setCard] = useState<Identity | null>(null);
  const [alias, setAlias] = useState('');
  const [code, setCode] = useState('');
  const [qrCheck, setQrCheck] = useState<QrCheckState>(null);
  const [shortUnlocked, setShortUnlocked] = useState(false);
  const [wordsUnlocked, setWordsUnlocked] = useState<[boolean, boolean, boolean, boolean]>([
    false,
    false,
    false,
    false,
  ]);
  const [history, setHistory] = useState<ContactVerificationEvent[]>([]);
  const [confirmUnverify, setConfirmUnverify] = useState(false);
  const [error, setError] = useState('');

  const refresh = async () => {
    const next = await invoke<Contact[]>('contact_list');
    setList(next);
    return next;
  };

  const loadHistory = async (fp: string) => {
    try {
      setHistory(await invoke<ContactVerificationEvent[]>('contact_verify_history', { fp }));
    } catch {
      setHistory([]);
    }
  };

  useEffect(() => {
    refresh()
      .then(next => {
        if (next.length && !card) select(next[0][0], next);
      })
      .catch(e => setError(String(e)));
  }, []);

  function resetVerifyInputs() {
    setCode('');
    setQrCheck(null);
    setShortUnlocked(false);
    setWordsUnlocked([false, false, false, false]);
    setConfirmUnverify(false);
  }

  function select(id: Identity, source: Contact[] = list) {
    setCard(id);
    setAlias(source.find(([c]) => c.pk_fp === id.pk_fp)?.[1] || '');
    resetVerifyInputs();
    setError('');
    loadHistory(id.pk_fp);
  }

  const conflict = (id: Identity) =>
    list.some(
      ([other]) =>
        other.pk_fp !== id.pk_fp &&
        (other.nickname === id.nickname || shortId(other.pk_fp) === shortId(id.pk_fp)),
    );

  async function saveAliasOnly() {
    if (!card) return;
    try {
      const currentEntry = list.find(([c]) => c.pk_fp === card.pk_fp);
      await invoke('save_contact', {
        card,
        alias,
        verified: Boolean(currentEntry?.[2]),
        method: null,
      });
      const next = await refresh();
      setCard(card);
      setAlias(next.find(([c]) => c.pk_fp === card.pk_fp)?.[1] || alias);
      setInput('');
      setError('');
      onToast(currentEntry ? '个人备注已保存' : '联系人与备注已保存');
    } catch (e) {
      setError(String(e));
    }
  }

  async function commitVerification(method: 'QR_PHOTO' | 'VERIFY_CODE' | 'IN_PERSON_WORDS', message: string) {
    if (!card) return;
    await invoke('save_contact', { card, alias, verified: true, method });
    const next = await refresh();
    select(card, next);
    setInput('');
    onToast(message);
  }

  async function confirmQrVerify() {
    if (!card) return;
    setError('');
    if (!qrCheck?.matched || qrCheck.fp !== card.pk_fp) {
      setError('请先上传并核对与当前联系人一致的回传二维码照片');
      return;
    }
    try {
      await commitVerification('QR_PHOTO', '回传二维码完整指纹一致，已升级为「已当面核验」');
    } catch (e) {
      setError(String(e));
    }
  }

  async function confirmVerifyCode() {
    if (!card) return;
    setError('');
    const normalized = code.trim().toUpperCase();
    if (!normalized) {
      setError('请输入 VRF 确认码');
      return;
    }
    try {
      if ((await verifyCode(card.pk_fp)) !== normalized) {
        throw Error('VRF 确认码不匹配，请仔细核对 20 位编码（100-bit）');
      }
      await commitVerification('VERIFY_CODE', 'VRF 确认码一致，已升级为「已当面核验」');
    } catch (e) {
      setError(String(e));
    }
  }

  async function confirmInPerson() {
    if (!card) return;
    setError('');
    if (!(shortUnlocked && wordsUnlocked.every(Boolean))) {
      setError('请依次点击解锁短码及全部四个核验词后再确认');
      return;
    }
    try {
      await commitVerification('IN_PERSON_WORDS', '已完成短码与四个核验词当面核对，已升级为「已当面核验」');
    } catch (e) {
      setError(String(e));
    }
  }

  async function doUnverify() {
    if (!card) return;
    try {
      await invoke('unverify_contact', { fp: card.pk_fp });
      const next = await refresh();
      select(card, next);
      onToast('已取消核验，该联系人已恢复为「未核验」');
    } catch (e) {
      setError(String(e));
    }
  }

  async function removeContact(fp: string) {
    try {
      await invoke('delete_contact', { fp });
      const next = await refresh();
      setCard(next[0]?.[0] || null);
      if (next[0]) select(next[0][0], next);
      onToast('已删除联系人（不影响既有邮件）');
    } catch (e) {
      setError(String(e));
    }
  }

  async function importFromString(raw: string) {
    try {
      const decoded = await invoke<Identity>('decode_card', { card: raw });
      select(decoded);
      setImportOpen(false);
      setInput('');
      onToast('已解析名片，可核对指纹后保存');
    } catch (e) {
      setError(String(e));
    }
  }

  async function handleImportPhoto(file: File | undefined) {
    if (!file) return;
    setError('');
    try {
      const text = await scanQrFromFile(file);
      setInput(text);
      await importFromString(text);
    } catch (e) {
      setError(String(e));
    }
  }

  async function handleVerifyPhoto(file: File | undefined) {
    if (!file || !card) return;
    setError('');
    setQrCheck(null);
    try {
      const text = await scanQrFromFile(file);
      const scanned = await invoke<Identity>('decode_card', { card: text });
      if (scanned.pk_fp !== card.pk_fp) {
        const mismatchMsg = `图片名片（${scanned.nickname} · ${shortId(scanned.pk_fp)}）与当前联系人指纹不一致，请谨防冒充！`;
        setQrCheck({ matched: false, fp: scanned.pk_fp, nickname: scanned.nickname, message: mismatchMsg });
        setError(mismatchMsg);
        return;
      }
      setQrCheck({
        matched: true,
        fp: scanned.pk_fp,
        nickname: scanned.nickname,
        message: `✓ 回传二维码指纹与 ${scanned.nickname} (${shortId(scanned.pk_fp)}) 完全一致，请点击「确认二维码核验」`,
      });
    } catch (e) {
      setQrCheck(null);
      setError(String(e));
    }
  }

  const q = search.trim().toLowerCase();
  const filtered = list.filter(([c, name]) =>
    [c.nickname, name, shortId(c.pk_fp), c.pk_fp].some(s => s.toLowerCase().includes(q)),
  );
  const currentEntry = card ? list.find(([c]) => c.pk_fp === card.pk_fp) : undefined;
  const words = card ? verifyWords(card.pk_fp) : [];
  const unlockedCount = (shortUnlocked ? 1 : 0) + wordsUnlocked.filter(Boolean).length;
  const allPillsUnlocked = shortUnlocked && wordsUnlocked.every(Boolean);

  return (
    <div className="page-wrap">
      <div className="page-header">
        <div>
          <h2>联系人与核验</h2>
          <p className="sub">按当前账号严格隔离，支持二维码照片比对、VRF 确认码（100-bit）与短码 + 核验词当面核对</p>
        </div>
        <div className="page-actions">
          <HelpButton onClick={() => onOpenHelp('contacts')} label="核验帮助" />
          <button
            type="button"
            className="primary"
            onClick={() => {
              setError('');
              setImportOpen(true);
            }}
          >
            + 导入名片
          </button>
        </div>
      </div>

      {error && !importOpen && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <div className="split-layout">
        <div className="list-stack">
          <div className="public-address">
            <div>
              <strong>Public</strong>
              <div className="muted" style={{ fontSize: 12 }}>公共广场固定收件人</div>
            </div>
            <button type="button" className="soft-btn" onClick={writePublic}>
              新建公共邮件
            </button>
          </div>

          <input
            className="field-input"
            placeholder="搜索联系人昵称、备注或短码..."
            value={search}
            onChange={e => setSearch(e.target.value)}
          />

          {!filtered.length && (
            <div className="card-box tinted">
              <p className="muted" style={{ margin: 0, fontSize: 13 }}>
                暂无联系人，可从「公共广场」导入或点击右上角「+ 导入名片」。
              </p>
            </div>
          )}

          {filtered.map(([c, name, verified]) => (
            <div
              key={c.pk_fp}
              className={`select-card ${card?.pk_fp === c.pk_fp ? 'active' : ''}`}
              onClick={() => select(c)}
            >
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}>
                <strong>
                  {name || c.nickname}
                  {conflict(c) ? ` · ${c.pk_fp.slice(-8)}` : ''}
                </strong>
                <span className={`badge ${verified ? 'badge-verified' : 'badge-unverified'}`}>
                  {verified ? '已当面核验' : '未核验'}
                </span>
              </div>
              <div className="muted mono" style={{ margin: '4px 0 8px' }}>
                {shortId(c.pk_fp)} {name ? `· 昵称 ${c.nickname}` : ''}
              </div>
              <div style={{ display: 'flex', gap: 8 }} onClick={e => e.stopPropagation()}>
                <button
                  type="button"
                  className="soft-btn"
                  style={{ padding: '4px 10px', fontSize: 12 }}
                  onClick={() => write(c)}
                >
                  写信
                </button>
                <button
                  type="button"
                  className="secondary"
                  style={{ padding: '4px 10px', fontSize: 12 }}
                  onClick={() => select(c)}
                >
                  查看与核验
                </button>
              </div>
            </div>
          ))}
        </div>

        <div>
          {card ? (
            <div className="list-stack" style={{ gap: 16 }}>
              {conflict(card) && (
                <p className="error card-box conflict-alert" style={{ margin: 0 }}>
                  警告：检测到同短码/重名但公钥不同的新身份，已保护原有已核验联系人，请核对完整指纹！
                </p>
              )}

              {/* 1. 联系人概要操作条 */}
              <div className="card-box">
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'flex-start', flexWrap: 'wrap', gap: 10 }}>
                  <div>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                      <h3 style={{ margin: 0, fontSize: 18 }}>{alias || card.nickname}</h3>
                      {currentEntry && (
                        <span className={`badge ${currentEntry[2] ? 'badge-verified' : 'badge-unverified'}`}>
                          {currentEntry[2] ? '✓ 已当面核验' : '! 未核验'}
                        </span>
                      )}
                    </div>
                    <div className="muted mono" style={{ marginTop: 4 }}>
                      {shortId(card.pk_fp)} · {words.join(' · ')}
                    </div>
                  </div>
                  <div className="page-actions">
                    <button type="button" className="primary" onClick={() => write(card)}>
                      给 TA 写信
                    </button>
                    {currentEntry && (
                      <button type="button" className="danger-link" onClick={() => removeContact(card.pk_fp)}>
                        删除联系人
                      </button>
                    )}
                  </div>
                </div>
              </div>

              {/* 2. 离线名片码区 */}
              <IdentityCard identity={card} onToast={onToast} />

              {/* 3. 个人备注区（紧邻离线名片码下方） */}
              <div className="card-box" data-section="contact-remarks">
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
                  <strong style={{ fontSize: '0.94rem' }}>个人备注（本账号隔离）</strong>
                  <span className="muted" style={{ fontSize: '0.8rem' }}>
                    仅保存在当前登录账号本地，不影响对方原始昵称
                  </span>
                </div>
                <div className="remarks-row">
                  <input
                    className="field-input"
                    aria-label="个人备注"
                    placeholder="如：母亲、张医生…"
                    value={alias}
                    onChange={e => setAlias(e.target.value)}
                  />
                  <button type="button" className="soft-btn" onClick={saveAliasOnly}>
                    {currentEntry ? '保存备注' : '保存联系人'}
                  </button>
                </div>
              </div>

              {/* 4. 线下核验区（置于详情区最底部） */}
              <div className="card-box verify-section" data-section="contact-verify">
                {currentEntry?.[2] ? (
                  <>
                    <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, marginBottom: 10 }}>
                      <strong style={{ fontSize: '0.95rem' }}>✓ 已当面核验 · 核验历史</strong>
                      <button
                        type="button"
                        className="muted"
                        style={{ fontSize: '0.84rem', textDecoration: 'underline' }}
                        onClick={() => onOpenHelp('contacts')}
                      >
                        核验说明
                      </button>
                    </div>
                    {(() => {
                      const latestVerified = history.find(h => h.action === 'VERIFIED');
                      return (
                        <div className="verify-summary">
                          <span className="badge badge-verified">✓ 当前已核验</span>
                          <span className="muted" style={{ fontSize: '0.86rem' }}>
                            {latestVerified
                              ? `${new Date(latestVerified.at_time * 1000).toLocaleString()} · ${METHOD_LABELS[latestVerified.method] || latestVerified.method}`
                              : '历史版本已核验（无详细时间记录）'}
                          </span>
                        </div>
                      );
                    })()}
                    {history.length > 0 && (
                      <div className="verify-history-list">
                        {history.map((ev, i) => (
                          <div key={i} className="verify-history-row">
                            <span>
                              <strong>{ev.action === 'VERIFIED' ? '升级为已核验' : '取消核验'}</strong>
                              <span className="muted"> · {METHOD_LABELS[ev.method] || ev.method}</span>
                            </span>
                            <span className="muted" style={{ fontSize: '0.8rem' }}>
                              {new Date(ev.at_time * 1000).toLocaleString()}
                            </span>
                          </div>
                        ))}
                      </div>
                    )}
                    <div className="page-actions" style={{ marginTop: 12 }}>
                      {!confirmUnverify ? (
                        <button
                          type="button"
                          className="danger-link"
                          onClick={() => setConfirmUnverify(true)}
                        >
                          取消核验
                        </button>
                      ) : (
                        <>
                          <button type="button" className="danger" onClick={doUnverify}>
                            确认取消核验
                          </button>
                          <button
                            type="button"
                            className="secondary"
                            onClick={() => setConfirmUnverify(false)}
                          >
                            保留
                          </button>
                        </>
                      )}
                    </div>
                  </>
                ) : (
                  <>
                    <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 12 }}>
                      <div>
                        <strong style={{ fontSize: '0.96rem' }}>线下核验闭环</strong>
                        <p className="muted" style={{ margin: '2px 0 0', fontSize: '0.82rem' }}>
                          核验仅在本地生效；以下三种方式任选其一完成核对并单独点击确认按钮升级
                        </p>
                      </div>
                      <button
                        type="button"
                        className="muted"
                        style={{ fontSize: '0.84rem', textDecoration: 'underline' }}
                        onClick={() => onOpenHelp('contacts')}
                      >
                        如何核验？
                      </button>
                    </div>

                    <div className="verify-methods-stack">
                      {/* 方式 1：上传回传二维码照片核验（独立确认按钮） */}
                      <div className="verify-method-card" data-verify-method="qr">
                        <div className="verify-method-head">
                          <strong>方式一 · 上传回传二维码照片核验</strong>
                          <span className="muted" style={{ fontSize: '0.8rem' }}>完整公钥指纹机器比对</span>
                        </div>
                        <div className="verify-method-row">
                          <label className="file-btn">
                            📷 选择二维码图片
                            <input
                              type="file"
                              accept="image/*"
                              onChange={e => {
                                const f = e.target.files?.[0];
                                e.target.value = '';
                                handleVerifyPhoto(f);
                              }}
                            />
                          </label>
                          <button
                            type="button"
                            className="primary"
                            disabled={!qrCheck?.matched}
                            onClick={confirmQrVerify}
                          >
                            确认二维码核验
                          </button>
                        </div>
                        {qrCheck && (
                          <div className={`qr-match-banner ${qrCheck.matched ? 'ok' : 'err'}`} role="status">
                            {qrCheck.message}
                          </div>
                        )}
                      </div>

                      {/* 方式 2：VRF 确认码（独立确认按钮） */}
                      <div className="verify-method-card" data-verify-method="code">
                        <div className="verify-method-head">
                          <strong>方式二 · VRF 确认码（100-bit）</strong>
                          <span className="muted" style={{ fontSize: '0.8rem' }}>通过 verify.html 离线对照生成</span>
                        </div>
                        <div className="verify-method-row">
                          <input
                            className="field-input mono"
                            aria-label="VRF 确认码"
                            value={code}
                            placeholder="VRF-XXXX-XXXX-XXXX-XXXX-XXXX"
                            onChange={e => setCode(e.target.value)}
                          />
                          <button
                            type="button"
                            className="primary"
                            disabled={!code.trim()}
                            onClick={confirmVerifyCode}
                          >
                            VRF 确认码核验
                          </button>
                        </div>
                      </div>

                      {/* 方式 3：当面核对防误点解锁（短码 + 四个核验词共 5 项） */}
                      <div className="verify-method-card" data-verify-method="in-person">
                        <div className="verify-method-head">
                          <strong>方式三 · 当面核对短码与四个核验词</strong>
                          <span className="muted" style={{ fontSize: '0.8rem' }}>
                            已解锁 <b>{unlockedCount} / 5</b> 项
                          </span>
                        </div>
                        <p className="muted" style={{ margin: '0 0 10px', fontSize: '0.84rem' }}>
                          请与对方口头逐项核对无误后，依次点击下方全部 5 个校验项将其解锁，方可点击「确认已当面核验」：
                        </p>
                        <div className="verify-rows">
                          <div className="verify-row">
                            <span className="verify-row-label">短码</span>
                            <div className="verify-pills">
                              <button
                                type="button"
                                className={`verify-pill verify-pill-lg mono ${shortUnlocked ? 'unlocked' : ''}`}
                                aria-pressed={shortUnlocked}
                                onClick={() => setShortUnlocked(v => !v)}
                              >
                                {shortUnlocked ? '✓' : '🔒'} {shortId(card.pk_fp)}
                              </button>
                            </div>
                          </div>
                          <div className="verify-row">
                            <span className="verify-row-label">核验词</span>
                            <div className="verify-pills">
                              {words.map((word, idx) => (
                                <button
                                  key={`${word}-${idx}`}
                                  type="button"
                                  className={`verify-pill verify-pill-lg ${wordsUnlocked[idx] ? 'unlocked' : ''}`}
                                  aria-pressed={wordsUnlocked[idx]}
                                  onClick={() =>
                                    setWordsUnlocked(old => {
                                      const next: [boolean, boolean, boolean, boolean] = [...old];
                                      next[idx] = !next[idx];
                                      return next;
                                    })
                                  }
                                >
                                  {wordsUnlocked[idx] ? '✓' : '🔒'} {word}
                                </button>
                              ))}
                            </div>
                          </div>
                        </div>
                        <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 10 }}>
                          <button
                            type="button"
                            className="primary"
                            disabled={!allPillsUnlocked}
                            onClick={confirmInPerson}
                          >
                            确认已当面核验
                          </button>
                        </div>
                      </div>
                    </div>

                    {history.length > 0 && (
                      <div className="verify-history-list" style={{ marginTop: 14 }}>
                        <strong style={{ fontSize: '0.82rem' }} className="muted">过往核验记录</strong>
                        {history.map((ev, i) => (
                          <div key={i} className="verify-history-row">
                            <span>
                              <strong>{ev.action === 'VERIFIED' ? '升级为已核验' : '取消核验'}</strong>
                              <span className="muted"> · {METHOD_LABELS[ev.method] || ev.method}</span>
                            </span>
                            <span className="muted" style={{ fontSize: '0.8rem' }}>
                              {new Date(ev.at_time * 1000).toLocaleString()}
                            </span>
                          </div>
                        ))}
                      </div>
                    )}
                  </>
                )}
              </div>
            </div>
          ) : (
            <div className="card-box tinted">
              <p className="muted">选择左侧联系人查看详情与核验，或点击「+ 导入名片」。</p>
            </div>
          )}
        </div>
      </div>

      {importOpen && (
        <div className="overlay" onClick={e => { if (e.target === e.currentTarget) setImportOpen(false); }}>
          <section className="card modal-wide" role="dialog" aria-modal="true" aria-labelledby="import-card-title">
            <div className="modal-head">
              <h3 id="import-card-title">导入联系人名片</h3>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <button type="button" className="help-btn" onClick={() => onOpenHelp('contacts')}>
                  <span className="help-dot">?</span>查看说明
                </button>
                <button type="button" className="icon-close" onClick={() => setImportOpen(false)}>✕</button>
              </div>
            </div>
            <div className="scan-box" style={{ marginBottom: 12 }}>
              <span style={{ fontSize: 12.5 }}>📷 支持直接选择对方名片二维码照片自动识别</span>
              <label className="file-btn">
                上传二维码图片
                <input
                  type="file"
                  accept="image/*"
                  onChange={e => {
                    const f = e.target.files?.[0];
                    e.target.value = '';
                    handleImportPhoto(f);
                  }}
                />
              </label>
            </div>
            <label>
              或粘贴 FFCARD:// 名片内容
              <textarea rows={3} value={input} placeholder="FFCARD://..." onChange={e => setInput(e.target.value)} />
            </label>
            {error && <p role="alert" className="error">{error}</p>}
            <div className="modal-actions">
              <button type="button" className="secondary" onClick={() => setImportOpen(false)}>
                取消
              </button>
              <button type="button" className="primary" disabled={!input.trim()} onClick={() => importFromString(input)}>
                查看名片
              </button>
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
