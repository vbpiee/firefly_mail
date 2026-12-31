import { useEffect, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { invoke } from '@tauri-apps/api/core';
import './style.css';
import appIconUrl from './assets/app-icon.png';
import AdminPolicy from './AdminPolicy';
import AdminAccounts from './AdminAccounts';
import AboutModal, { APP_VERSION } from './AboutModal';
import TermsModal from './TermsModal';
import AttachmentPreview, { Attachment, ComposerAttachmentPreview, formatMiB } from './AttachmentPreview';
import Preferences, { FontSizeMode, passwordStrength, ThemeMode } from './Preferences';
import VideoRecorderModal from './VideoRecorderModal';
import Usb from './Usb';
import Contacts from './Contacts';
import Recipients, { Contact } from './Recipients';
import { Identity, IdentitySettingRow, IdentityWorkspace, shortId } from './Identity';
import { HelpButton, HelpModal, HelpTopic } from './HelpModal';

type Kind = 'DIRECT' | 'PUBLIC';
type TtlDays = 3 | 7 | 14;
type Draft = {
  kind?: Kind;
  ttl_days?: TtlDays;
  subject: string;
  text: string;
  recipient: string;
  sender: string;
  reply: string | null;
  attachments: Attachment[];
};
type Address = { nickname: string | null; pk_fp: string };
type DeliveryTuple = [string, boolean, boolean, number | null];
type Mail = {
  kind: Kind;
  sent: number | null;
  received: number | null;
  recipients: Address[];
  sender: Identity | null;
  id: string;
  owner: string;
  html: string;
  is_read?: boolean;
  body: { subject: string; body_markdown?: string; attachments: Attachment[] };
  delivery: null | { expires: number; recipients: DeliveryTuple[] };
};
type Counts = {
  inbox: number;
  inbox_unread: number;
  outbox: number;
  sent: number;
  drafts: number;
  public: number;
};

const folders: Record<string, string> = {
  INBOX: '收件箱',
  OUTBOX: '待发队列',
  SENT: '已发送',
  PUBLIC: '公共广场',
};

const mime: Record<string, string> = {
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  png: 'image/png',
  webp: 'image/webp',
  mp3: 'audio/mpeg',
  ogg: 'audio/ogg',
  wav: 'audio/wav',
  m4a: 'audio/mp4',
  mp4: 'video/mp4',
  webm: 'video/webm',
  txt: 'text/plain',
  md: 'text/markdown',
};

function time(value: number | null) {
  return value == null ? '未记录' : new Date(value * 1000).toLocaleString();
}

function Delivery({ mail, resolve }: { mail: Mail; resolve: (fp: string, fallback?: string | null) => { name: string } }) {
  const delivery = mail.delivery;
  if (!delivery?.recipients.length) return null;
  const confirmedCount = delivery.recipients.filter(([, ok]) => ok).length;
  return (
    <section className="delivery-card">
      <div className="delivery-head">
        <span>投递确认进度（仅依据本机已核验回执）</span>
        <b>
          {delivery.expires * 1000 < Date.now() ? '已到期，' : ''}
          本机已确认 {confirmedCount}/{delivery.recipients.length}
        </b>
      </div>
      <div className="delivery-chips">
        {delivery.recipients.map(([fp, ok, written, confirmedAt]) => (
          <span
            key={fp}
            className={`delivery-chip ${ok ? 'ok' : written ? 'written' : ''}`}
            title={fp}
          >
            {ok ? '✓' : written ? '💾' : '⏳'} {resolve(fp).name} ({shortId(fp)}) ·{' '}
            {ok
              ? `收件设备已确认接收${confirmedAt ? ' · ' + time(confirmedAt) : ''}`
              : written
              ? '已写入 U 盘 · 回执未到'
              : '本地待发'}
          </span>
        ))}
      </div>
    </section>
  );
}

function Login({
  theme,
  lockReason,
  onToggleTheme,
  onOpenAbout,
  onOpenTerms,
  onLogin,
}: {
  theme: ThemeMode;
  lockReason: string;
  onToggleTheme: () => void;
  onOpenAbout: () => void;
  onOpenTerms: () => void;
  onLogin: (name: string, previousFailures?: number) => void;
}) {
  const [accounts, setAccounts] = useState<string[]>([]);
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [confirmation, setConfirmation] = useState('');
  const [create, setCreate] = useState(false);
  const [agreedTerms, setAgreedTerms] = useState(false);
  const [busy, setBusy] = useState(false);
  const [cooldown, setCooldown] = useState(0);
  const cooldownUntilRef = useRef(0);
  const [error, setError] = useState('');

  useEffect(() => {
    invoke<string[]>('accounts')
      .then(setAccounts)
      .catch(e => setError(String(e)));
  }, []);

  async function refreshCooldown(name: string) {
    const trimmed = name.trim();
    if (!trimmed || create) {
      cooldownUntilRef.current = 0;
      setCooldown(0);
      return;
    }
    try {
      const rem = await invoke<number>('login_lock_remaining', { username: trimmed });
      cooldownUntilRef.current = rem > 0 ? Date.now() + rem * 1000 : 0;
      setCooldown(rem);
    } catch {
      // Ignore pre-check error
    }
  }

  useEffect(() => {
    cooldownUntilRef.current = 0;
    setCooldown(0);
    if (create) {
      return;
    }
    const timer = setTimeout(() => {
      refreshCooldown(username);
    }, 120);
    return () => clearTimeout(timer);
  }, [username, create]);

  useEffect(() => {
    if (cooldown <= 0) return;
    const syncRemaining = () => {
      const rem = Math.max(0, Math.ceil((cooldownUntilRef.current - Date.now()) / 1000));
      setCooldown(rem);
    };
    const t = setInterval(syncRemaining, 250);
    window.addEventListener('focus', syncRemaining);
    document.addEventListener('visibilitychange', syncRemaining);
    return () => {
      clearInterval(t);
      window.removeEventListener('focus', syncRemaining);
      document.removeEventListener('visibilitychange', syncRemaining);
    };
  }, [cooldown > 0]);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    if (create && !agreedTerms) {
      setError('请先阅读并勾选同意《使用协议与免责声明》');
      return;
    }
    if (create && password !== confirmation) {
      setError('两次输入的密码不一致');
      return;
    }
    setBusy(true);
    try {
      if (create) {
        await invoke('create_account', {
          username: username.trim(),
          password,
          confirmation,
        });
        onLogin(username.trim(), 0);
      } else {
        const res = await invoke<{ previous_failures?: number }>('login', {
          username: username.trim(),
          password,
        });
        onLogin(username.trim(), res?.previous_failures || 0);
      }
    } catch (e) {
      const msg = String(e);
      setError(msg);
      if (!create) {
        await refreshCooldown(username);
      }
    } finally {
      setBusy(false);
    }
  }

  const strength = passwordStrength(password);

  return (
    <main className="login">
      <div className="login-top-actions">
        <button
          type="button"
          className="secondary"
          data-label="项目简介"
          onClick={onOpenAbout}
        >
          项目简介 ({APP_VERSION})
        </button>
        <button
          type="button"
          className="secondary"
          data-label="切换主题"
          onClick={onToggleTheme}
        >
          {theme === 'dark' ? '☀️ 浅色模式' : '🌙 夜晚模式'}
        </button>
      </div>
      <form className="login-card" onSubmit={submit}>
        <div className="login-brand">
          <img className="login-icon" src={appIconUrl} alt="萤火之光" />
          <h1>萤火之光</h1>
          <p className="subtitle">{create ? '创建本地账号' : '登录本地账号'}</p>
        </div>
        {lockReason && !create && (
          <div className="login-notice" role="status">
            {lockReason}
          </div>
        )}
        <label>
          账号
          <input
            required
            list="accounts"
            value={username}
            onChange={e => setUsername(e.target.value)}
            onBlur={() => refreshCooldown(username)}
          />
        </label>
        <datalist id="accounts">
          {accounts.map(x => (
            <option key={x}>{x}</option>
          ))}
        </datalist>
        <label>
          密码
          <input required type="password" value={password} onChange={e => setPassword(e.target.value)} />
        </label>
        {create && (
          <div className="pw-meter">
            <div className="pw-track">
              <div className={`pw-bar ${strength.level}`} style={{ width: `${strength.pct}%` }} />
            </div>
            <div className="pw-meta">
              <span>口令强度：{strength.label}（建议 ≥ 12 位防离线爆破）</span>
              <span>离线不可找回</span>
            </div>
          </div>
        )}
        {create && (
          <label>
            确认密码
            <input
              required
              type="password"
              value={confirmation}
              onChange={e => setConfirmation(e.target.value)}
            />
          </label>
        )}
        {create && (
          <div className="terms-agree-row">
            <label className="terms-check-label">
              <input
                id="agree-terms-checkbox"
                type="checkbox"
                checked={agreedTerms}
                onChange={e => setAgreedTerms(e.target.checked)}
              />
              <span>我已阅读并同意</span>
            </label>
            <button type="button" className="inline-link-btn" onClick={onOpenTerms}>
              《使用协议与免责声明》
            </button>
          </div>
        )}
        {!create && cooldown > 0 && (
          <div className="login-cooldown" role="status">
            密码错误次数过多，请等待 <b>{cooldown}</b> 秒后再试
          </div>
        )}
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        <button
          className="primary"
          data-label={create ? '确认创建' : '登录'}
          disabled={busy || (create && !agreedTerms) || (!create && cooldown > 0)}
        >
          {create ? '确认创建' : cooldown > 0 ? `登录（冷却 ${cooldown}s）` : '登录'}
        </button>
        <button
          type="button"
          disabled={busy}
          className="secondary"
          onClick={() => {
            setCreate(!create);
            setError('');
            setCooldown(0);
            setConfirmation('');
            setPassword('');
            setAgreedTerms(false);
          }}
        >
          {create ? '返回登录' : '创建账号'}
        </button>
      </form>
    </main>
  );
}

function inferMime(file: File): string {
  const ext = file.name.split('.').pop()?.toLowerCase() || '';
  if (mime[ext]) return mime[ext];
  const raw = (file.type || '').split(';')[0].trim().toLowerCase();
  return raw;
}

async function attachment(file: File): Promise<Attachment> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let binary = '';
  for (let i = 0; i < bytes.length; i += 8192) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  }
  return {
    filename: file.name,
    mime_type: inferMime(file),
    size_bytes: file.size,
    data_b64: btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, ''),
  };
}

function Mailbox({
  account,
  previousFailures,
  theme,
  fontSize,
  autoLockMinutes,
  dataDir,
  onChangeTheme,
  onChangeFontSize,
  onChangeAutoLock,
  onOpenAbout,
  onOpenTerms,
  onLock,
}: {
  account: string;
  previousFailures: number;
  theme: ThemeMode;
  fontSize: FontSizeMode;
  autoLockMinutes: number;
  dataDir: string;
  onChangeTheme: (next: ThemeMode) => void;
  onChangeFontSize: (next: FontSizeMode) => void;
  onChangeAutoLock: (minutes: number) => void;
  onOpenAbout: () => void;
  onOpenTerms: () => void;
  onLock: (reason?: string) => void;
}) {
  const [folder, setFolder] = useState('INBOX');
  const [messages, setMessages] = useState<Mail[]>([]);
  const [selected, setSelected] = useState<Mail | null>(null);
  const [error, setError] = useState('');
  const [toast, setToast] = useState('');
  const [helpTopic, setHelpTopic] = useState<HelpTopic | null>(null);
  const editorRef = useRef<HTMLTextAreaElement | null>(null);
  const lastActivityRef = useRef<number>(Date.now());
  const autoLockFiredRef = useRef(false);

  const [ids, setIds] = useState<Identity[]>([]);
  const [hasUnbacked, setHasUnbacked] = useState(false);
  const [selectedIdentityFp, setSelectedIdentityFp] = useState('');
  const [sender, setSender] = useState('');
  const [nickname, setNickname] = useState('');
  const [newId, setNewId] = useState(false);

  const [panel, setPanel] = useState('mail');
  const [admin, setAdmin] = useState(false);
  const [role, setRole] = useState('FIREFLY_NODE');
  const [confirmCoreOpen, setConfirmCoreOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [counts, setCounts] = useState<Counts>({
    inbox: 0,
    inbox_unread: 0,
    outbox: 0,
    sent: 0,
    drafts: 0,
    public: 0,
  });

  const [reportRows, setReportRows] = useState<[number, string][]>([]);
  const [reportTab, setReportTab] = useState<'delivery' | 'logs'>('delivery');
  const [reportStatusFilter, setReportStatusFilter] = useState<'all' | 'pending' | 'written' | 'confirmed' | 'expired'>('all');
  const [reportSenderFilter, setReportSenderFilter] = useState('all');
  const [reportQuery, setReportQuery] = useState('');
  const [sent, setSent] = useState<Mail[]>([]);

  const [filterByIdentity, setFilterByIdentity] = useState(false);
  const [chosen, setChosen] = useState<Identity[]>([]);
  const [kind, setKind] = useState<Kind>('DIRECT');
  const [ttlDays, setTtlDays] = useState<TtlDays>(7);
  const [recorderOpen, setRecorderOpen] = useState(false);
  const [contacts, setContacts] = useState<Contact[]>([]);
  const [subject, setSubject] = useState('');
  const [text, setText] = useState('');
  const [files, setFiles] = useState<File[]>([]);
  const [busy, setBusy] = useState(false);
  const [draftId, setDraftId] = useState('');
  const [drafts, setDrafts] = useState<[string, Draft][]>([]);
  const [reply, setReply] = useState<string | null>(null);
  const [savedFiles, setSavedFiles] = useState<Attachment[]>([]);
  const [confirmDelete, setConfirmDelete] = useState(false);

  function notify(msg: string) {
    setToast(msg);
  }

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(''), 3200);
    return () => clearTimeout(t);
  }, [toast]);

  useEffect(() => {
    if (previousFailures >= 3) {
      setToast(`安全提醒：本次登录前检测到 ${previousFailures} 次失败的登录尝试`);
    }
  }, [previousFailures]);

  useEffect(() => {
    lastActivityRef.current = Date.now();
    autoLockFiredRef.current = false;
    if (autoLockMinutes <= 0) return;

    let lastRecorded = Date.now();
    const markActive = () => {
      const now = Date.now();
      if (now - lastRecorded > 1000) {
        lastRecorded = now;
        lastActivityRef.current = now;
      }
    };
    const events = ['mousemove', 'mousedown', 'keydown', 'wheel', 'touchstart', 'pointerdown'] as const;
    for (const ev of events) {
      window.addEventListener(ev, markActive, { passive: true });
    }
    const timer = setInterval(() => {
      if (autoLockFiredRef.current) return;
      if (Date.now() - lastActivityRef.current >= autoLockMinutes * 60_000) {
        autoLockFiredRef.current = true;
        invoke('lock_account')
          .catch(() => {})
          .finally(() => onLock(`因连续 ${autoLockMinutes} 分钟无操作，账号已自动锁定`));
      }
    }, 5000);
    return () => {
      for (const ev of events) {
        window.removeEventListener(ev, markActive);
      }
      clearInterval(timer);
    };
  }, [autoLockMinutes, onLock]);

  function go(value: string) {
    setConfirmDelete(false);
    setError('');
    setPanel(value);
  }

  async function run(fn: () => Promise<void>) {
    setBusy(true);
    setError('');
    try {
      await fn();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function reloadContacts() {
    setContacts(await invoke<Contact[]>('contact_list'));
  }

  async function reloadCounts() {
    try {
      setCounts(await invoke<Counts>('folder_counts'));
    } catch {
      // Ignore background count refresh errors while locked
    }
  }

  async function refreshIdentityBackupFlag(rows?: IdentitySettingRow[]) {
    const list = rows || (await invoke<IdentitySettingRow[]>('identity_settings'));
    setHasUnbacked(list.some(([, , backedUp]) => !backedUp));
  }

  useEffect(() => {
    Promise.all([
      invoke<Identity[]>('identities'),
      invoke<boolean>('admin_status'),
      invoke<string>('get_role'),
      invoke<IdentitySettingRow[]>('identity_settings'),
      invoke<Contact[]>('contact_list'),
      invoke<Counts>('folder_counts'),
    ])
      .then(([list, isAdmin, r, settings, contactRows, c]) => {
        setIds(list);
        setSender(list[0]?.pk_fp || '');
        setSelectedIdentityFp(settings[0]?.[0].pk_fp || list[0]?.pk_fp || '');
        setHasUnbacked(settings.some(([, , backedUp]) => !backedUp));
        setAdmin(isAdmin);
        setRole(r);
        setContacts(contactRows);
        setCounts(c);
      })
      .catch(e => setError(String(e)));
  }, []);

  useEffect(() => {
    if (panel === 'compose' || panel === 'mail') {
      reloadContacts().catch(e => setError(String(e)));
    }
  }, [panel]);

  async function refreshMail() {
    const rows = await invoke<Mail[]>('archives', { origin: folder });
    setMessages(rows);
    setSelected(null);
    await reloadCounts();
  }

  const isMailPanel = panel === 'mail';
  useEffect(() => {
    if (!isMailPanel) return;
    let current = true;
    invoke<Mail[]>('archives', { origin: folder })
      .then(rows => {
        if (current) {
          setMessages(rows);
          setSelected(old =>
            old ? rows.find(r => r.id === old.id && r.owner === old.owner) || null : null,
          );
        }
      })
      .catch(e => setError(String(e)));
    reloadCounts();
    return () => {
      current = false;
    };
  }, [folder, isMailPanel]);

  function resolveParty(fp: string, fallback?: string | null) {
    const me = ids.find(i => i.pk_fp === fp);
    if (me) return { name: me.nickname, isMe: true, verified: null as boolean | null, inContacts: true };
    const contact = contacts.find(([c]) => c.pk_fp === fp);
    if (contact) {
      return {
        name: contact[1] || contact[0].nickname,
        isMe: false,
        verified: contact[2],
        inContacts: true,
      };
    }
    return { name: fallback || shortId(fp), isMe: false, verified: null as boolean | null, inContacts: false };
  }

  function renderBadge(fp: string) {
    const p = resolveParty(fp);
    if (p.isMe) return <span className="badge badge-firefly">我</span>;
    if (p.verified === true) return <span className="badge badge-verified">✓ 已核验</span>;
    if (p.verified === false) return <span className="badge badge-unverified">! 未核验</span>;
    return <span className="badge badge-muted">未入联系人</span>;
  }

  function compose(
    to: Identity | null = null,
    title = '',
    parent: string | null = null,
    mode: Kind = 'DIRECT',
    initialText = '',
  ) {
    setDraftId('');
    setKind(mode);
    setTtlDays(7);
    setChosen(to ? [to] : []);
    setSubject(title);
    setText(initialText);
    setFiles([]);
    setSavedFiles([]);
    setReply(parent);
    go('compose');
    requestAnimationFrame(() => {
      const el = editorRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(0, 0);
        el.scrollTop = 0;
      }
    });
  }

  function replyTo(mail: Mail) {
    if (!mail.sender) return;
    if (folder === 'INBOX' && ids.some(id => id.pk_fp === mail.owner)) {
      setSender(mail.owner);
    }
    const rawTitle = mail.body.subject || '无主题';
    const replyTitle = rawTitle.startsWith('回复：') ? rawTitle : `回复：${rawTitle}`;
    const senderInfo = resolveParty(mail.sender.pk_fp, mail.sender.nickname);
    const senderLabel = `${senderInfo.name} (${shortId(mail.sender.pk_fp)})`;
    const recipientLabel =
      mail.kind === 'PUBLIC'
        ? 'Public'
        : mail.recipients.map(r => `${resolveParty(r.pk_fp, r.nickname).name} (${shortId(r.pk_fp)})`).join('、') ||
          '本机收件身份';
    const rawBody = (mail.body.body_markdown || '').trim();
    const quotedLines = (rawBody ? rawBody.split(/\r?\n/) : ['（原邮件无文本正文）'])
      .map(line => `> ${line}`)
      .join('\n');
    const historyBlock = [
      '',
      '',
      '---',
      '> **原始邮件**',
      `> **发件人**：${senderLabel}`,
      `> **发送时间**：${time(mail.sent)}`,
      `> **收件人**：${recipientLabel}`,
      `> **主题**：${rawTitle}`,
      '>',
      quotedLines,
    ].join('\n');
    compose(mail.sender, replyTitle, mail.id, 'DIRECT', historyBlock);
  }

  const recipient = chosen.map(id => JSON.stringify(id)).join('\n');

  async function saveDraft() {
    const id = draftId || crypto.randomUUID();
    const attachments = [...savedFiles, ...(await Promise.all(files.map(attachment)))];
    await invoke('save_draft', { id, draft: { kind, ttl_days: ttlDays, subject, text, recipient, sender, reply, attachments } });
    await reloadCounts();
    await openDrafts();
    notify('草稿已加密保存');
  }

  async function openDrafts() {
    setDrafts(await invoke('draft_list'));
    await reloadCounts();
    go('drafts');
  }

  async function editDraft(id: string, d: Draft) {
    const mode = d.kind || 'DIRECT';
    let cards: Identity[] = [];
    if (mode === 'DIRECT' && d.recipient.trim()) {
      try {
        cards = [await invoke<Identity>('decode_card', { card: d.recipient })];
      } catch {
        cards = await Promise.all(
          d.recipient
            .split('\n')
            .filter(s => s.trim())
            .map(card => invoke<Identity>('decode_card', { card })),
        );
      }
    }
    setDraftId(id);
    setKind(mode);
    setTtlDays(d.ttl_days === 3 || d.ttl_days === 14 ? d.ttl_days : 7);
    setChosen(cards);
    setSubject(d.subject);
    setText(d.text);
    if (d.sender) setSender(d.sender);
    setReply(d.reply);
    setFiles([]);
    setSavedFiles(d.attachments);
    go('compose');
  }

  async function removeDraft(id: string) {
    await invoke('delete_draft', { id });
    setDrafts(old => old.filter(([dId]) => dId !== id));
    await reloadCounts();
    notify('已删除草稿');
  }

  async function createIdentity() {
    const id = await invoke<Identity>('new_identity', { nickname: nickname.trim() });
    setIds(old => [...old, id]);
    setSender(id.pk_fp);
    setSelectedIdentityFp(id.pk_fp);
    setNewId(false);
    setNickname('');
    await refreshIdentityBackupFlag();
    go('identity');
    notify('身份已创建，建议立即备份 18 词助记词');
  }

  const limitBytes = kind === 'PUBLIC' ? 2 * 1024 * 1024 : 20 * 1024 * 1024;
  const textUtf8Bytes = new TextEncoder().encode(subject).length + new TextEncoder().encode(text).length + 512;
  const headerReserveBytes = 1280 + (kind === 'DIRECT' ? Math.max(1, chosen.length) * 180 : 0);
  const encodedAttachBytes =
    savedFiles.reduce((n, a) => n + Math.ceil(a.size_bytes / 3) * 4 + 120, 0) +
    files.reduce((n, f) => n + Math.ceil(f.size / 3) * 4 + 120, 0);
  const usedBytes = headerReserveBytes + textUtf8Bytes + encodedAttachBytes;
  const remainingBytes = Math.max(0, limitBytes - usedBytes);
  const remainingRawAttachBytes = Math.max(0, Math.floor((remainingBytes - 120) * 3 / 4));
  const capacityPct = Math.min(100, Math.round((usedBytes / limitBytes) * 100));

  async function send() {
    if (kind === 'PUBLIC') {
      const hasVideo =
        files.some(f => /\.(mp4|webm)$/i.test(f.name)) ||
        savedFiles.some(a => /\.(mp4|webm)$/i.test(a.filename));
      if (hasVideo) throw Error('公共邮件禁止附带视频文件');
      if (usedBytes > limitBytes) throw Error('公共邮件附件与内容总量超过 2 MiB 上限');
    } else if (usedBytes > limitBytes) {
      throw Error('加密私信附件与正文编码后总量超过 20 MiB 上限');
    }

    await invoke('send_message', {
      sender,
      kind,
      recipient: kind === 'PUBLIC' ? 'Public' : recipient,
      subject,
      text,
      replyToId: reply,
      ttlDays,
      attachments: [...savedFiles, ...(await Promise.all(files.map(attachment)))],
    });
    if (draftId) await invoke('delete_draft', { id: draftId });
    setSubject('');
    setText('');
    setTtlDays(7);
    setChosen([]);
    setFiles([]);
    setSavedFiles([]);
    const targetFolder = kind === 'PUBLIC' ? 'PUBLIC' : 'SENT';
    setFolder(targetFolder);
    if (folder === targetFolder) await refreshMail();
    else await reloadCounts();
    go('mail');
    notify(kind === 'PUBLIC' ? '公共邮件已签名并写入广播队列' : '加密私信已写入待发队列');
  }

  async function openMail(m: Mail) {
    go('mail');
    setSelected(m);
    if (!m.is_read && (folder === 'INBOX' || folder === 'PUBLIC')) {
      setMessages(old =>
        old.map(item => (item.id === m.id && item.owner === m.owner ? { ...item, is_read: true } : item)),
      );
      setSelected({ ...m, is_read: true });
      try {
        await invoke('mark_read', { id: m.id, owner: m.owner, origin: folder });
        await reloadCounts();
      } catch {
        // Ignore non-fatal read receipt UI sync errors
      }
    }
  }

  async function reports() {
    go('reports');
    setReportRows(await invoke('reports'));
    setSent(await invoke('archives', { origin: 'SENT' }));
  }

  const identity = ids.find(i => i.pk_fp === sender);
  const q = query.trim().toLowerCase();
  const baseFolderMessages = messages.filter(m => {
    if (
      folder === 'OUTBOX' &&
      !(m.delivery && m.delivery.expires * 1000 > Date.now() && m.delivery.recipients.some(([, ok, written]) => !ok && !written))
    ) {
      return false;
    }
    return true;
  });
  const visibleMessages = baseFolderMessages.filter(m => {
    if (filterByIdentity && sender && folder !== 'PUBLIC' && m.owner !== sender) {
      return false;
    }
    if (!q) return true;
    const senderInfo = m.sender ? resolveParty(m.sender.pk_fp, m.sender.nickname) : null;
    const hay = [
      m.body.subject,
      m.sender?.nickname || '',
      senderInfo?.name || '',
      m.sender ? shortId(m.sender.pk_fp) : '',
      ...m.recipients.map(r => `${r.nickname || ''} ${resolveParty(r.pk_fp, r.nickname).name} ${shortId(r.pk_fp)}`),
    ]
      .join(' ')
      .toLowerCase();
    return hay.includes(q);
  });

  const rq = reportQuery.trim().toLowerCase();
  const trackedSent = sent.filter(m => {
    const recs = m.delivery?.recipients || [];
    if (!recs.length) return false;
    if (reportSenderFilter !== 'all' && m.owner !== reportSenderFilter) return false;
    const allConfirmed = recs.every(([, ok]) => ok);
    const isExpired = (m.delivery?.expires || 0) * 1000 < Date.now();
    const hasWrittenPending = recs.some(([, ok, written]) => !ok && written);
    const hasLocalPending = recs.some(([, ok, written]) => !ok && !written);
    if (reportStatusFilter === 'confirmed' && !allConfirmed) return false;
    if (reportStatusFilter === 'written' && (allConfirmed || !hasWrittenPending)) return false;
    if (reportStatusFilter === 'pending' && (allConfirmed || isExpired || !hasLocalPending)) return false;
    if (reportStatusFilter === 'expired' && (allConfirmed || !isExpired)) return false;
    if (!rq) return true;
    const hay = [
      m.body.subject,
      m.sender?.nickname || '',
      shortId(m.owner),
      ...m.recipients.map(r => `${r.nickname || ''} ${resolveParty(r.pk_fp, r.nickname).name} ${shortId(r.pk_fp)}`),
    ]
      .join(' ')
      .toLowerCase();
    return hay.includes(rq);
  });

  const isSelectedSenderMine = Boolean(selected?.sender && ids.some(id => id.pk_fp === selected.sender!.pk_fp));
  const isSelectedSenderKnown = Boolean(selected?.sender && contacts.some(([c]) => c.pk_fp === selected.sender!.pk_fp));
  const showImportSenderBtn = Boolean(
    selected?.sender && !isSelectedSenderMine && (selected.kind === 'PUBLIC' || !isSelectedSenderKnown),
  );

  return (
    <div className="shell">
      <header className="topbar">
        <div className="brand">
          <img src={appIconUrl} alt="萤火之光" />
          <div className="brand-text">
            <strong>萤火之光</strong>
            <small>Firefly Mail</small>
          </div>
        </div>

        <div className="topbar-actions">
          <button type="button" className="primary" data-label="新建邮件" onClick={() => compose()}>
            + 新建邮件
          </button>
          <button
            type="button"
            className="soft-btn"
            data-label="新建公共邮件"
            onClick={() => compose(null, '', null, 'PUBLIC')}
          >
            新建公共邮件
          </button>
          <button type="button" className="secondary" onClick={() => go('usb')}>
            同步 U 盘
          </button>
          <button
            type="button"
            className="secondary"
            data-label="新建身份"
            onClick={() => {
              setNewId(true);
              setError('');
            }}
          >
            新建身份
          </button>
        </div>

        <div className="topbar-spacer" />

        <div className="topbar-identity">
          <select
            id="active-sender-select"
            aria-label="当前发信身份"
            title={identity ? `${identity.nickname} · ${identity.pk_fp}` : '尚无发信身份'}
            value={sender}
            onChange={e => setSender(e.target.value)}
          >
            {!ids.length && <option value="">尚无发信身份</option>}
            {ids.map(i => (
              <option key={i.pk_fp} value={i.pk_fp}>
                {i.nickname} · {shortId(i.pk_fp)}
              </option>
            ))}
          </select>
          <label className="identity-filter-toggle" title="仅显示当前选中身份收发的邮件，避免误看或用错身份回复">
            <input
              type="checkbox"
              aria-label="仅显示当前身份邮件"
              checked={filterByIdentity}
              onChange={e => setFilterByIdentity(e.target.checked)}
            />
            <span>仅显示身份「{identity?.nickname || '当前身份'}」的邮件</span>
          </label>
        </div>

        <div className="topbar-status">
          <span className={`badge ${role === 'CORE_NODE' ? 'badge-core' : 'badge-firefly'}`}>
            <span className="role-dot" />
            {role === 'CORE_NODE' ? '骨干节点' : '萤火节点'}
          </span>
          <div className="account-meta">
            <strong>
              {account}
              {admin ? ' · 管理员' : ''}
            </strong>
            {hasUnbacked && (
              <button
                type="button"
                className="backup-remind"
                onClick={() => go('identity')}
              >
                💡 建议备份身份密钥
              </button>
            )}
          </div>
          <button
            type="button"
            className="secondary"
            data-label="切换主题"
            title="切换浅色 / 夜晚模式"
            onClick={() => onChangeTheme(theme === 'dark' ? 'light' : 'dark')}
          >
            {theme === 'dark' ? '☀️ 浅色' : '🌙 夜晚'}
          </button>
          <button
            type="button"
            className="secondary"
            data-label="锁定账号"
            onClick={() =>
              run(async () => {
                await invoke('lock_account');
                onLock();
              })
            }
          >
            锁定账号
          </button>
        </div>
      </header>

      <div className={panel === 'mail' ? 'columns' : 'columns workspace'}>
        <nav className="sidebar">
          <div className="nav-group">
            <h3>我的邮箱</h3>
            {(['INBOX', 'OUTBOX', 'SENT'] as const).map(key => {
              const badgeVal =
                key === 'INBOX'
                  ? counts.inbox_unread || counts.inbox
                  : key === 'OUTBOX'
                  ? counts.outbox
                  : counts.sent;
              const badgeClass =
                key === 'INBOX' && counts.inbox_unread > 0
                  ? 'nav-count unread'
                  : key === 'OUTBOX' && counts.outbox > 0
                  ? 'nav-count pending'
                  : 'nav-count';
              return (
                <button
                  key={key}
                  type="button"
                  data-label={folders[key]}
                  className={`nav-btn ${panel === 'mail' && folder === key ? 'chosen' : ''}`}
                  onClick={() => {
                    go('mail');
                    if (folder === key && panel === 'mail') {
                      setSelected(null);
                      refreshMail().catch(e => setError(String(e)));
                    } else {
                      setSelected(null);
                      setFolder(key);
                    }
                  }}
                >
                  <span className="nav-btn-label">{folders[key]}</span>
                  {badgeVal > 0 && <span className={badgeClass}>{badgeVal}</span>}
                </button>
              );
            })}
            <button
              type="button"
              data-label="草稿箱"
              className={`nav-btn ${panel === 'drafts' ? 'chosen' : ''}`}
              onClick={() => run(openDrafts)}
            >
              <span className="nav-btn-label">草稿箱</span>
              {counts.drafts > 0 && <span className="nav-count">{counts.drafts}</span>}
            </button>
          </div>

          <div className="nav-group">
            <h3>社区广场</h3>
            <button
              type="button"
              data-label="公共广场"
              className={`nav-btn ${panel === 'mail' && folder === 'PUBLIC' ? 'chosen' : ''}`}
              onClick={() => {
                go('mail');
                if (folder === 'PUBLIC' && panel === 'mail') {
                  setSelected(null);
                  refreshMail().catch(e => setError(String(e)));
                } else {
                  setSelected(null);
                  setFolder('PUBLIC');
                }
              }}
            >
              <span className="nav-btn-label">公共广场</span>
              {counts.public > 0 && <span className="nav-count">{counts.public}</span>}
            </button>
          </div>

          <div className="nav-group nav-divider">
            <h3>管理与同步</h3>
            <button
              type="button"
              data-label="联系人与核验"
              className={`nav-btn ${panel === 'contacts' ? 'chosen' : ''}`}
              onClick={() => go('contacts')}
            >
              联系人与核验
            </button>
            <button
              type="button"
              data-label="我的身份"
              className={`nav-btn ${panel === 'identity' ? 'chosen' : ''}`}
              onClick={() => go('identity')}
            >
              我的身份
            </button>
            <button
              type="button"
              data-label="U盘管理与同步"
              className={`nav-btn ${panel === 'usb' ? 'chosen' : ''}`}
              onClick={() => go('usb')}
            >
              U盘管理与同步
            </button>
            <button
              type="button"
              data-label="传递报告"
              className={`nav-btn ${panel === 'reports' ? 'chosen' : ''}`}
              onClick={() => run(reports)}
            >
              传递报告
            </button>
            <button
              type="button"
              data-label="显示与安全设置"
              className={`nav-btn ${panel === 'prefs' ? 'chosen' : ''}`}
              onClick={() => go('prefs')}
            >
              显示与安全设置
            </button>
            {admin && (
              <button
                type="button"
                data-label="节点管理"
                className={`nav-btn ${panel === 'admin' ? 'chosen' : ''}`}
                onClick={() => go('admin')}
              >
                节点管理
              </button>
            )}
          </div>

          <div className="sidebar-foot">
            <button
              type="button"
              className="version-btn"
              data-label="项目简介"
              onClick={onOpenAbout}
            >
              版本 {APP_VERSION} · 项目简介
            </button>
            <button
              type="button"
              className="version-btn"
              data-label="使用协议与免责声明"
              onClick={onOpenTerms}
            >
              使用协议与免责声明
            </button>
          </div>
        </nav>

        <section className="list">
          <div className="list-head">
            <div className="list-title-row">
              <h2>{folders[folder]}</h2>
              <span>
                {filterByIdentity && sender && folder !== 'PUBLIC'
                  ? `已筛选 ${visibleMessages.length} / ${baseFolderMessages.length} 封`
                  : `${visibleMessages.length} 封`}
              </span>
            </div>
            {folder === 'OUTBOX' && (
              <p className="muted" style={{ margin: '0 0 8px', fontSize: '0.8rem', lineHeight: 1.35 }}>
                尚未同步写入 U 盘的加密私信，插盘双向同步后自动移出
              </p>
            )}
            <input
              aria-label="搜索邮件"
              placeholder="搜索主题、备注、发/收件人或短码"
              value={query}
              onChange={e => setQuery(e.target.value)}
            />
          </div>
          <div className="list-scroll">
            {!visibleMessages.length && (
              <p className="muted" style={{ padding: 20, textAlign: 'center' }}>
                暂无邮件
              </p>
            )}
            {visibleMessages.map(m => {
              const isSentView = folder === 'SENT' || folder === 'OUTBOX';
              const senderInfo = m.sender ? resolveParty(m.sender.pk_fp, m.sender.nickname) : null;
              const personLine = isSentView
                ? '收件人：' +
                  (m.kind === 'PUBLIC'
                    ? 'Public'
                    : m.recipients.map(r => resolveParty(r.pk_fp, r.nickname).name).join('、'))
                : m.sender
                ? senderInfo && !senderInfo.inContacts && !senderInfo.isMe
                  ? `${senderInfo.name} (${shortId(m.sender.pk_fp)})`
                  : senderInfo?.name || m.sender.nickname
                : shortId(m.owner);
              const unread = !isSentView && m.is_read === false;
              const confirmedCount = m.delivery?.recipients.filter(([, ok]) => ok).length || 0;
              const totalCount = m.delivery?.recipients.length || 0;
              return (
                <button
                  key={m.id + m.owner}
                  type="button"
                  className={`mail-row ${
                    selected?.id === m.id && selected.owner === m.owner ? 'chosen' : ''
                  } ${unread ? 'unread' : ''}`}
                  onClick={() => openMail(m)}
                >
                  <div className="mail-row-top">
                    <span className="mail-row-person">
                      {unread && <span className="unread-dot" />}
                      <span className="ellipsis">{personLine}</span>
                      {!isSentView && senderInfo?.verified === true && (
                        <span style={{ color: 'var(--ff-verified-text)', fontSize: '0.82rem' }} title="已当面核验">
                          ✓
                        </span>
                      )}
                    </span>
                    <span className="mail-row-time">{time(m.sent)}</span>
                  </div>
                  <div className="mail-row-subject">{m.body.subject || '无主题'}</div>
                  <div className="mail-row-foot">
                    <span>{m.kind === 'PUBLIC' ? '公共邮件' : '加密私信'}</span>
                    <span>
                      {m.body.attachments.length ? `📎 ${m.body.attachments.length} ` : ''}
                      {totalCount > 0 ? `确认 ${confirmedCount}/${totalCount}` : ''}
                    </span>
                  </div>
                </button>
              );
            })}
          </div>
        </section>

        <article className="workspace-main">
          {error && !newId && (
            <p className="error" role="alert">
              {error}
            </p>
          )}

          {panel === 'contacts' ? (
            <Contacts
              write={card => compose(card)}
              writePublic={() => compose(null, '', null, 'PUBLIC')}
              onOpenHelp={setHelpTopic}
              onToast={notify}
            />
          ) : panel === 'drafts' ? (
            <div className="page-wrap">
              <div className="page-header">
                <div>
                  <h2>草稿箱</h2>
                  <p className="sub">草稿使用当前账号主密钥本地加密保存，按本地账号严格隔离</p>
                </div>
                <div className="page-actions">
                  <HelpButton onClick={() => setHelpTopic('compose')} label="写信帮助" />
                  <button type="button" className="primary" onClick={() => compose()}>
                    + 新建邮件
                  </button>
                </div>
              </div>
              {!drafts.length && (
                <div className="card-box tinted">
                  <p className="muted" style={{ margin: 0 }}>暂无草稿</p>
                </div>
              )}
              <div className="list-stack">
                {drafts.map(([id, d]) => (
                  <div key={id} className="card-box" style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                        <span className={`badge ${d.kind === 'PUBLIC' ? 'badge-public' : 'badge-firefly'}`}>
                          {d.kind === 'PUBLIC' ? '公共邮件' : '加密私信'}
                        </span>
                        <strong>{d.subject || '无主题'}</strong>
                        {d.attachments.length > 0 && (
                          <span className="muted" style={{ fontSize: 12 }}>
                            📎 {d.attachments.length} 个附件
                          </span>
                        )}
                      </div>
                      <div className="muted" style={{ fontSize: 12, marginTop: 4 }}>
                        收件人：{d.kind === 'PUBLIC' ? 'Public' : d.recipient ? '已填写收件人' : '未选收件人'}
                      </div>
                    </div>
                    <div className="page-actions">
                      <button type="button" className="soft-btn" onClick={() => run(() => editDraft(id, d))}>
                        继续编辑
                      </button>
                      <button type="button" className="danger-link" onClick={() => run(() => removeDraft(id))}>
                        删除草稿
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          ) : panel === 'usb' ? (
            <Usb ids={ids} admin={admin} onSync={refreshMail} onOpenHelp={setHelpTopic} />
          ) : panel === 'identity' ? (
            <IdentityWorkspace
              selectedFp={selectedIdentityFp || sender}
              onSelect={fp => setSelectedIdentityFp(fp)}
              onDeleted={() => {
                setSelected(null);
                setDrafts([]);
                setSent([]);
                setMessages([]);
                refreshMail().catch(e => setError(String(e)));
              }}
              onChange={(list, allRows) => {
                setIds(list);
                if (!list.some(id => id.pk_fp === sender)) setSender(list[0]?.pk_fp || '');
                if (allRows) setHasUnbacked(allRows.some(([, , backedUp]) => !backedUp));
                else refreshIdentityBackupFlag().catch(() => {});
              }}
              onNewIdentity={() => {
                setNewId(true);
                setError('');
              }}
              onOpenHelp={setHelpTopic}
              onToast={notify}
            />
          ) : panel === 'reports' ? (
            <div className="page-wrap">
              <div className="page-header">
                <div>
                  <h2>传递报告</h2>
                  <p className="sub">按本机已核验凭据展示逐收件人送达进度与 U 盘同步流水</p>
                </div>
                <div className="page-actions">
                  <HelpButton onClick={() => setHelpTopic('reports')} label="报告说明" />
                  <div className="tab-strip">
                    <button
                      type="button"
                      className={reportTab === 'delivery' ? 'active' : ''}
                      onClick={() => setReportTab('delivery')}
                    >
                      发件投递追踪
                    </button>
                    <button
                      type="button"
                      className={reportTab === 'logs' ? 'active' : ''}
                      onClick={() => setReportTab('logs')}
                    >
                      同步流水日志
                    </button>
                  </div>
                </div>
              </div>
              {!reportRows.length && !sent.length && (
                <div className="card-box tinted">
                  <p className="muted" style={{ margin: 0 }}>暂无记录</p>
                </div>
              )}
              {reportTab === 'delivery' ? (
                <div className="list-stack" style={{ gap: 12 }}>
                  <div className="report-filter-bar card-box tinted">
                    <select
                      aria-label="筛选投递状态"
                      className="field-select"
                      value={reportStatusFilter}
                      onChange={e => setReportStatusFilter(e.target.value as typeof reportStatusFilter)}
                    >
                      <option value="all">全部状态</option>
                      <option value="pending">含本地待发</option>
                      <option value="written">已写盘 · 回执未到</option>
                      <option value="confirmed">已全部确认接收</option>
                      <option value="expired">已到期未集齐</option>
                    </select>
                    <select
                      aria-label="筛选发信身份"
                      className="field-select"
                      value={reportSenderFilter}
                      onChange={e => setReportSenderFilter(e.target.value)}
                    >
                      <option value="all">全部发信身份</option>
                      {ids.map(id => (
                        <option key={id.pk_fp} value={id.pk_fp}>
                          {id.nickname} · {shortId(id.pk_fp)}
                        </option>
                      ))}
                    </select>
                    <input
                      aria-label="搜索传递报告"
                      className="field-input"
                      placeholder="搜索主题、收件人备注或短码..."
                      value={reportQuery}
                      onChange={e => setReportQuery(e.target.value)}
                    />
                  </div>
                  {trackedSent.map(m => (
                    <section key={m.id} className="card-box">
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: 8, marginBottom: 8 }}>
                        <h3 style={{ margin: 0, fontSize: '1.05rem' }}>{m.body.subject || '无主题'}</h3>
                        <span className="muted" style={{ fontSize: '0.82rem' }}>
                          发信 {time(m.sent)} · 有效期至 {m.delivery ? time(m.delivery.expires) : '未记录'}
                        </span>
                      </div>
                      <Delivery mail={m} resolve={resolveParty} />
                    </section>
                  ))}
                  {!trackedSent.length && sent.some(m => m.delivery?.recipients.length) && (
                    <div className="card-box tinted">
                      <p className="muted" style={{ margin: 0 }}>当前筛选条件下没有匹配的发件投递记录</p>
                    </div>
                  )}
                  {!sent.some(m => m.delivery?.recipients.length) && reportRows.length > 0 && (
                    <div className="card-box">
                      {reportRows.map(([t, note], i) => (
                        <p key={i} style={{ margin: '6px 0' }}>
                          {new Date(t * 1000).toLocaleString()} · {note}
                        </p>
                      ))}
                    </div>
                  )}
                </div>
              ) : (
                <div className="card-box">
                  {!reportRows.length && <p className="muted" style={{ margin: 0 }}>暂无同步流水</p>}
                  {reportRows.map(([t, note], i) => (
                    <p key={i} className="report-log-row">
                      <span className="muted">{new Date(t * 1000).toLocaleString()}</span> · {note}
                    </p>
                  ))}
                </div>
              )}
            </div>
          ) : panel === 'prefs' ? (
            <Preferences
              theme={theme}
              fontSize={fontSize}
              autoLockMinutes={autoLockMinutes}
              dataDir={dataDir}
              onChangeTheme={onChangeTheme}
              onChangeFontSize={onChangeFontSize}
              onChangeAutoLock={onChangeAutoLock}
            />
          ) : panel === 'admin' && admin ? (
            <div className="page-wrap list-stack" style={{ gap: 16 }}>
              <div className="page-header" style={{ marginBottom: 4 }}>
                <div>
                  <h2>节点管理</h2>
                  <p className="sub">配置节点拓扑角色、防 DoS 准入配额、黑名单与本机管理员授权</p>
                </div>
                <HelpButton onClick={() => setHelpTopic('admin')} label="节点管理帮助" />
              </div>
              <div className="card-box tinted">
                <h3 style={{ marginTop: 0, fontSize: 15 }}>节点类型</h3>
                <select
                  className="field-select"
                  value={role}
                  onChange={e => {
                    const nextRole = e.target.value;
                    if (nextRole === 'CORE_NODE' && role !== 'CORE_NODE') {
                      setConfirmCoreOpen(true);
                      return;
                    }
                    run(async () => {
                      await invoke('set_role', { role: nextRole });
                      setRole(nextRole);
                      notify('节点类型已切换');
                    });
                  }}
                >
                  <option value="FIREFLY_NODE">萤火节点（居民终端 · 仅收发绑定身份与公共邮件）</option>
                  <option value="CORE_NODE">骨干节点（社区集散站 · 全量汇聚与转发）</option>
                </select>
              </div>
              <AdminPolicy />
              <AdminAccounts />
            </div>
          ) : panel === 'compose' ? (
            <section className="composer">
              <div className="composer-top">
                <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                  <span className={`badge ${kind === 'PUBLIC' ? 'badge-public' : 'badge-firefly'}`}>
                    {kind === 'PUBLIC' ? '新建公共邮件' : '新建邮件'}
                  </span>
                  <span className="muted" style={{ fontSize: 12.5 }}>
                    {kind === 'PUBLIC'
                      ? '明文广播至公共广场，上限 2 MiB，禁止附带视频'
                      : '端到端 HPKE 加密私信，上限 20 MiB'}
                  </span>
                </div>
                <div className="page-actions">
                  <HelpButton onClick={() => setHelpTopic('compose')} label="写信帮助" />
                  <button type="button" className="secondary" onClick={() => go('mail')}>
                    返回邮箱
                  </button>
                </div>
              </div>

              <div className="composer-row">
                <span className="composer-label">发件人</span>
                <select value={sender} onChange={e => setSender(e.target.value)}>
                  {!ids.length && <option value="">请选择启用的身份</option>}
                  {ids.map(i => (
                    <option key={i.pk_fp} value={i.pk_fp}>
                      {i.nickname} · {shortId(i.pk_fp)}
                    </option>
                  ))}
                </select>
              </div>

              <div className="composer-row">
                <span className="composer-label">收件人</span>
                {kind === 'PUBLIC' ? (
                  <div className="public-address">
                    <b>Public</b>
                    <span className="badge badge-public">已锁定</span>
                  </div>
                ) : (
                  <Recipients contacts={contacts} chosen={chosen} change={setChosen} />
                )}
              </div>

              <div className="composer-row">
                <label className="composer-label" htmlFor="compose-subject">
                  主题
                </label>
                <div className="compose-subject-row">
                  <input
                    id="compose-subject"
                    placeholder="请输入邮件主题..."
                    value={subject}
                    onChange={e => setSubject(e.target.value)}
                  />
                  <label className="ttl-select-wrap">
                    <span>投递有效期</span>
                    <select
                      aria-label="投递有效期"
                      value={ttlDays}
                      onChange={e => setTtlDays(Number(e.target.value) as TtlDays)}
                    >
                      <option value={3}>3 天（仅同城短时）</option>
                      <option value={7}>7 天（默认推荐）</option>
                      <option value={14}>14 天（跨站/容灾）</option>
                    </select>
                  </label>
                </div>
              </div>

              <div className="capacity-bar-wrap" data-label="剩余可用空间">
                <div className="capacity-meta">
                  <span>
                    已用 <b>{formatMiB(usedBytes)}</b> / {formatMiB(limitBytes)}（含编码开销）
                  </span>
                  <span className={usedBytes > limitBytes ? 'error' : 'muted'}>
                    {usedBytes > limitBytes
                      ? `超出上限 ${formatMiB(usedBytes - limitBytes)}`
                      : `剩余可用 ${formatMiB(remainingBytes)}（可添原始附件约 ${formatMiB(remainingRawAttachBytes)}）`}
                  </span>
                </div>
                <div className="capacity-track">
                  <div
                    className={`capacity-fill ${usedBytes > limitBytes ? 'over' : capacityPct > 80 ? 'warn' : ''}`}
                    style={{ width: `${capacityPct}%` }}
                  />
                </div>
              </div>

              <div className="composer-editor-wrap">
                <div className="composer-editor-head">
                  <span>正文（支持安全子集 Markdown，禁用 HTML 与外链）</span>
                  <span>自适应编辑区</span>
                </div>
                <textarea
                  ref={editorRef}
                  aria-label="正文"
                  className="message-editor"
                  placeholder="在此输入邮件正文..."
                  value={text}
                  onChange={e => setText(e.target.value)}
                />
              </div>

              <ComposerAttachmentPreview
                savedFiles={savedFiles}
                files={files}
                inferMime={inferMime}
                onRemoveSaved={i => setSavedFiles(old => old.filter((_, idx) => idx !== i))}
                onRemoveFile={i => setFiles(old => old.filter((_, idx) => idx !== i))}
              />

              <div className="composer-footer">
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  <label className="file-btn">
                    📎 添加附件
                    <input
                      type="file"
                      multiple
                      accept={Object.keys(mime)
                        .filter(ext => kind !== 'PUBLIC' || (ext !== 'mp4' && ext !== 'webm'))
                        .map(x => '.' + x)
                        .join(',')}
                      onChange={e => {
                        const picked = Array.from(e.target.files || []);
                        if (picked.length) setFiles(old => [...old, ...picked]);
                        e.target.value = '';
                      }}
                    />
                  </label>
                  {kind === 'DIRECT' && (
                    <button
                      type="button"
                      className="soft-btn"
                      data-label="录制视频"
                      onClick={() => setRecorderOpen(true)}
                    >
                      🎥 录制视频/音频
                    </button>
                  )}
                </div>
                <div className="page-actions">
                  <button type="button" className="secondary" disabled={busy} onClick={() => run(saveDraft)}>
                    保存草稿
                  </button>
                  <button
                    type="button"
                    className="primary"
                    disabled={busy || !identity || (kind === 'DIRECT' && !chosen.length) || usedBytes > limitBytes}
                    onClick={() => run(send)}
                  >
                    {kind === 'PUBLIC' ? '发送至 Public' : '发送'}
                  </button>
                </div>
              </div>
            </section>
          ) : selected ? (
            <div className="page-wrap">
              <div className="reader-toolbar">
                <div className="page-actions">
                  {selected.sender && (folder === 'INBOX' || !isSelectedSenderMine) && (
                    <button
                      type="button"
                      className="primary"
                      onClick={() => replyTo(selected)}
                    >
                      回复发件人
                    </button>
                  )}
                  {showImportSenderBtn && selected.sender && (
                    <button
                      type="button"
                      className="soft-btn"
                      disabled={busy || isSelectedSenderKnown}
                      onClick={() =>
                        run(async () => {
                          await invoke('import_contact', { card: selected.sender });
                          await reloadContacts();
                          notify('已将发件人导入联系人（未核验）');
                        })
                      }
                    >
                      {isSelectedSenderKnown ? '已在联系人中' : '添加发件人为联系人（未核验）'}
                    </button>
                  )}
                </div>
                {folder !== 'PUBLIC' && (
                  <button
                    type="button"
                    className={confirmDelete ? 'danger' : 'danger-link'}
                    onClick={() =>
                      confirmDelete
                        ? run(async () => {
                            await invoke('delete_mail', {
                              id: selected.id,
                              owner: selected.owner,
                              origin: folder === 'OUTBOX' ? 'SENT' : folder,
                            });
                            await refreshMail();
                            setConfirmDelete(false);
                            notify('已删除此本机归档');
                          })
                        : setConfirmDelete(true)
                    }
                  >
                    {confirmDelete ? '确认删除此归档' : '删除'}
                  </button>
                )}
              </div>

              <div className="reader-title">
                <span className={`badge ${selected.kind === 'PUBLIC' ? 'badge-public' : 'badge-firefly'}`}>
                  {selected.kind === 'PUBLIC' ? 'PUBLIC' : '加密私信'}
                </span>
                <h2>{selected.body.subject || '无主题'}</h2>
              </div>

              <dl className="mail-meta">
                <dt>发件人</dt>
                <dd>
                  {selected.sender ? (
                    <>
                      <strong>{resolveParty(selected.sender.pk_fp, selected.sender.nickname).name}</strong>
                      <span className="mono muted">{shortId(selected.sender.pk_fp)}</span>
                      {renderBadge(selected.sender.pk_fp)}
                      {!isSelectedSenderMine && !isSelectedSenderKnown && (
                        <span className="muted" style={{ fontSize: '0.78rem' }}>
                          （来信昵称未经签名，请以本地备注与短码核验为准）
                        </span>
                      )}
                    </>
                  ) : (
                    '未记录'
                  )}
                </dd>
                <dt>收件人</dt>
                <dd>
                  {selected.kind === 'PUBLIC' ? (
                    <span className="badge badge-public">Public</span>
                  ) : (
                    selected.recipients.map(id => (
                      <span key={id.pk_fp} title={id.pk_fp} style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                        <span>{resolveParty(id.pk_fp, id.nickname).name}</span>
                        <span className="mono muted">{shortId(id.pk_fp)}</span>
                        {renderBadge(id.pk_fp)}
                      </span>
                    ))
                  )}
                </dd>
                <dt>发送时间</dt>
                <dd>{time(selected.sent)}</dd>
                {['INBOX', 'PUBLIC'].includes(folder) && (
                  <>
                    <dt>本机接收时间</dt>
                    <dd>{time(selected.received)}</dd>
                  </>
                )}
              </dl>

              <Delivery mail={selected} resolve={resolveParty} />

              <div className="body" dangerouslySetInnerHTML={{ __html: selected.html }} />

              <AttachmentPreview attachments={selected.body.attachments} />
            </div>
          ) : (
            <div className="empty">
              <h2>选择一封邮件</h2>
              <p className="muted">点击左侧列表阅读邮件，或使用顶部「新建邮件」「新建公共邮件」发信</p>
            </div>
          )}
        </article>
      </div>

      {newId && (
        <div className="overlay">
          <form
            role="dialog"
            aria-modal="true"
            aria-label="新建身份"
            className="card"
            onSubmit={e => {
              e.preventDefault();
              run(createIdentity);
            }}
          >
            <h2>新建身份</h2>
            <p className="muted" style={{ fontSize: 12.5, marginTop: 0 }}>
              新建分身将自动生成独立的双公钥与 18 词中文助记词，创建后请记得备份。
            </p>
            <label>
              身份昵称
              <input
                autoFocus
                required
                maxLength={64}
                value={nickname}
                onChange={e => setNickname(e.target.value)}
              />
            </label>
            {error && (
              <p className="error" role="alert">
                {error}
              </p>
            )}
            <div className="modal-actions">
              <button
                type="button"
                className="secondary"
                disabled={busy}
                onClick={() => {
                  setNewId(false);
                  setError('');
                  setNickname('');
                }}
              >
                取消
              </button>
              <button className="primary" disabled={busy || !nickname.trim()}>
                保存身份
              </button>
            </div>
          </form>
        </div>
      )}

      <VideoRecorderModal
        open={recorderOpen}
        maxRawBytes={remainingRawAttachBytes}
        onClose={() => setRecorderOpen(false)}
        onAttach={file => {
          setFiles(old => [...old, file]);
          notify(`已录制并添加视频附件：${file.name}`);
        }}
      />

      <HelpModal topic={helpTopic} onClose={() => setHelpTopic(null)} />

      {confirmCoreOpen && (
        <div
          className="overlay"
          onClick={e => {
            if (e.target === e.currentTarget && !busy) setConfirmCoreOpen(false);
          }}
        >
          <section className="card" role="alertdialog" aria-modal="true" aria-labelledby="core-role-warn-title">
            <h2 id="core-role-warn-title">切换为「骨干节点」最低硬件与介质要求</h2>
            <p>
              「骨干节点」将全量接收并中转所有未签收邮件，并支持单次最高 <strong>2 GiB</strong> 骨干 U 盘快照交换：
            </p>
            <ul style={{ margin: '8px 0 14px', paddingLeft: 20, lineHeight: 1.65 }}>
              <li>
                <strong>最低电脑内存要求：至少 8 GB 物理内存</strong>（同步大快照时需校验并驻留整批载荷，低内存老旧设备可能卡顿或溢出）；
              </li>
              <li>
                <strong>骨干 U 盘空间与格式：</strong>因双代原子提交机制，建议为骨干 U 盘保留至少 <strong>6–8 GiB</strong> 可用空间，且使用跨平台 <strong>exFAT</strong> 格式（禁用 NTFS）。
              </li>
            </ul>
            <div className="modal-actions">
              <button
                type="button"
                className="secondary"
                disabled={busy}
                onClick={() => setConfirmCoreOpen(false)}
              >
                取消
              </button>
              <button
                type="button"
                className="primary"
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    await invoke('set_role', { role: 'CORE_NODE' });
                    setRole('CORE_NODE');
                    setConfirmCoreOpen(false);
                    notify('节点类型已切换为骨干节点');
                  })
                }
              >
                了解要求，确认切换为骨干节点
              </button>
            </div>
          </section>
        </div>
      )}

      {toast && (
        <div className="toast" role="status">
          {toast}
        </div>
      )}
    </div>
  );
}

function App() {
  const [account, setAccount] = useState('');
  const [previousFailures, setPreviousFailures] = useState(0);
  const [lockReason, setLockReason] = useState('');
  const [aboutOpen, setAboutOpen] = useState(false);
  const [termsOpen, setTermsOpen] = useState(false);
  const [theme, setTheme] = useState<ThemeMode>(
    () => (localStorage.getItem('ff_theme') === 'dark' ? 'dark' : 'light'),
  );
  const [fontSize, setFontSize] = useState<FontSizeMode>(() => {
    const saved = localStorage.getItem('ff_font_size');
    return saved === 'small' || saved === 'large' || saved === 'xlarge' ? saved : 'medium';
  });
  const [autoLockMinutes, setAutoLockMinutes] = useState(15);
  const [dataDir, setDataDir] = useState('');

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem('ff_theme', theme);
  }, [theme]);

  useEffect(() => {
    document.documentElement.dataset.fontSize = fontSize;
    localStorage.setItem('ff_font_size', fontSize);
  }, [fontSize]);

  useEffect(() => {
    invoke<{
      theme: ThemeMode;
      font_size: FontSizeMode;
      auto_lock_minutes: number;
      data_dir: string;
    }>('get_ui_prefs')
      .then(p => {
        if (p.theme === 'light' || p.theme === 'dark') setTheme(p.theme);
        if (
          p.font_size === 'small' ||
          p.font_size === 'medium' ||
          p.font_size === 'large' ||
          p.font_size === 'xlarge'
        ) {
          setFontSize(p.font_size);
        }
        if (typeof p.auto_lock_minutes === 'number') setAutoLockMinutes(p.auto_lock_minutes);
        if (p.data_dir) setDataDir(p.data_dir);
      })
      .catch(() => {});
  }, []);

  async function updateTheme(next: ThemeMode) {
    setTheme(next);
    try {
      await invoke('save_display_prefs', { theme: next, fontSize });
    } catch {
      // Ignore persistence error
    }
  }

  async function updateFontSize(next: FontSizeMode) {
    setFontSize(next);
    try {
      await invoke('save_display_prefs', { theme, fontSize: next });
    } catch {
      // Ignore persistence error
    }
  }

  async function updateAutoLock(minutes: number) {
    setAutoLockMinutes(minutes);
    try {
      await invoke('save_auto_lock', { minutes });
    } catch {
      // Ignore persistence error
    }
  }

  return (
    <>
      {account ? (
        <Mailbox
          key={account}
          account={account}
          previousFailures={previousFailures}
          theme={theme}
          fontSize={fontSize}
          autoLockMinutes={autoLockMinutes}
          dataDir={dataDir}
          onChangeTheme={updateTheme}
          onChangeFontSize={updateFontSize}
          onChangeAutoLock={updateAutoLock}
          onOpenAbout={() => setAboutOpen(true)}
          onOpenTerms={() => setTermsOpen(true)}
          onLock={reason => {
            setAccount('');
            setPreviousFailures(0);
            setLockReason(reason || '');
          }}
        />
      ) : (
        <Login
          theme={theme}
          lockReason={lockReason}
          onToggleTheme={() => updateTheme(theme === 'dark' ? 'light' : 'dark')}
          onOpenAbout={() => setAboutOpen(true)}
          onOpenTerms={() => setTermsOpen(true)}
          onLogin={(name, fails = 0) => {
            setLockReason('');
            setPreviousFailures(fails);
            setAccount(name);
          }}
        />
      )}
      <AboutModal open={aboutOpen} onClose={() => setAboutOpen(false)} />
      <TermsModal open={termsOpen} onClose={() => setTermsOpen(false)} />
    </>
  );
}

createRoot(document.getElementById('root')!).render(<App />);
