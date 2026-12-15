import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

export type ThemeMode = 'light' | 'dark';
export type FontSizeMode = 'small' | 'medium' | 'large' | 'xlarge';

export function passwordStrength(pw: string): { level: 'weak' | 'fair' | 'strong'; label: string; pct: number } {
  if (!pw || pw.length < 8 || new Set(pw).size < 2) {
    return { level: 'weak', label: '弱（至少 8 位）', pct: pw ? 30 : 0 };
  }
  let score = 1;
  if (pw.length >= 12) score++;
  if (/[a-z]/.test(pw) && /[A-Z]/.test(pw)) score++;
  if (/\d/.test(pw)) score++;
  if (/[^a-zA-Z0-9\s]/.test(pw)) score++;
  if (score >= 4) return { level: 'strong', label: '强', pct: 100 };
  if (score >= 2) return { level: 'fair', label: '中', pct: 66 };
  return { level: 'weak', label: '弱（建议混合字母、数字或符号）', pct: 35 };
}

export default function Preferences({
  theme,
  fontSize,
  autoLockMinutes,
  dataDir,
  onChangeTheme,
  onChangeFontSize,
  onChangeAutoLock,
}: {
  theme: ThemeMode;
  fontSize: FontSizeMode;
  autoLockMinutes: number;
  dataDir: string;
  onChangeTheme: (theme: ThemeMode) => void;
  onChangeFontSize: (size: FontSizeMode) => void;
  onChangeAutoLock: (minutes: number) => void;
}) {
  const [currentPassword, setCurrentPassword] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [pwBusy, setPwBusy] = useState(false);
  const [pwError, setPwError] = useState('');
  const [pwNote, setPwNote] = useState('');
  const strength = passwordStrength(newPassword);

  async function submitPassword(e: React.FormEvent) {
    e.preventDefault();
    setPwError('');
    setPwNote('');
    if (newPassword !== confirmPassword) {
      setPwError('两次输入的新密码不一致');
      return;
    }
    setPwBusy(true);
    try {
      await invoke('change_password', {
        currentPassword,
        newPassword,
        confirmation: confirmPassword,
      });
      setCurrentPassword('');
      setNewPassword('');
      setConfirmPassword('');
      setPwNote('登录密码已更新，下次解锁本机账号请使用新密码');
    } catch (err) {
      setPwError(String(err));
    } finally {
      setPwBusy(false);
    }
  }

  return (
    <div className="page-wrap list-stack" style={{ gap: 16 }}>
      <div className="page-header" style={{ marginBottom: 2 }}>
        <div>
          <h2>显示与安全设置</h2>
          <p className="sub">调整外观主题、阅读字号及共用电脑空闲自动锁屏策略</p>
        </div>
      </div>

      <section className="card-box">
        <h3 style={{ marginTop: 0, fontSize: '1.05rem' }}>显示主题</h3>
        <p className="muted" style={{ fontSize: '0.88rem', marginTop: 0 }}>
          在弱光环境或夜间读信时可切换为夜晚模式，所有弹窗、列表与阅读区均同步适配。
        </p>
        <div className="pref-grid">
          <button
            type="button"
            data-label="☀️ 浅色模式"
            className={`pref-card ${theme === 'light' ? 'active' : ''}`}
            onClick={() => onChangeTheme('light')}
          >
            <strong>☀️ 浅色模式</strong>
            <span className="muted">温和护眼浅绿白底，适合白天使用</span>
          </button>
          <button
            type="button"
            data-label="🌙 夜晚模式"
            className={`pref-card ${theme === 'dark' ? 'active' : ''}`}
            onClick={() => onChangeTheme('dark')}
          >
            <strong>🌙 夜晚模式</strong>
            <span className="muted">低眩光深墨绿炭底，适合夜间阅读</span>
          </button>
        </div>
      </section>

      <section className="card-box">
        <h3 style={{ marginTop: 0, fontSize: '1.05rem' }}>显示字体大小</h3>
        <p className="muted" style={{ fontSize: '0.88rem', marginTop: 0 }}>
          调整邮件正文、列表、侧边栏与按钮的全局文字大小。
        </p>
        <div className="tab-strip" style={{ marginBottom: 12 }}>
          {(
            [
              ['small', '小'],
              ['medium', '中（默认）'],
              ['large', '大'],
              ['xlarge', '超大'],
            ] as const
          ).map(([value, label]) => (
            <button
              key={value}
              type="button"
              className={fontSize === value ? 'active' : ''}
              onClick={() => onChangeFontSize(value)}
            >
              {label}
            </button>
          ))}
        </div>
        <div className="card-box tinted">
          <div style={{ fontWeight: 600, marginBottom: 4 }}>预览效果 · 萤火家书</div>
          <div className="muted">
            家里一切安好，东区水站每日 08:00–11:00 正常供水，下周携带萤火 U 盘到社区站同步。
          </div>
        </div>
      </section>

      <section className="card-box">
        <h3 style={{ marginTop: 0, fontSize: '1.05rem' }}>空闲自动锁屏</h3>
        <p className="muted" style={{ fontSize: '0.88rem', marginTop: 0 }}>
          在共用电脑离开时，若在设定时间内无鼠标键盘操作，系统将自动清空内存密钥并返回登录锁屏页。
        </p>
        <label style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
          <span style={{ fontWeight: 600 }}>无操作自动锁定时间</span>
          <select
            className="field-select"
            style={{ width: 'auto', minWidth: 160 }}
            value={autoLockMinutes}
            onChange={e => onChangeAutoLock(Number(e.target.value))}
          >
            <option value={5}>5 分钟</option>
            <option value={15}>15 分钟（推荐）</option>
            <option value={30}>30 分钟</option>
            <option value={60}>60 分钟</option>
            <option value={0}>关闭自动锁屏</option>
          </select>
        </label>
      </section>

      <section className="card-box">
        <h3 style={{ marginTop: 0, fontSize: '1.05rem' }}>修改登录密码</h3>
        <p className="muted" style={{ fontSize: '0.88rem', marginTop: 0 }}>
          修改密码仅会使用新口令重新封装本账号主密钥（历史邮件与身份密钥无需重加密）。全离线架构下新密码遗失后无法通过外部渠道找回，请务必牢记。
        </p>
        <form className="policy" onSubmit={submitPassword}>
          <label className="full-span">
            当前密码
            <input
              required
              type="password"
              value={currentPassword}
              placeholder="输入当前正在使用的登录密码"
              onChange={e => {
                setCurrentPassword(e.target.value);
                setPwError('');
                setPwNote('');
              }}
            />
          </label>
          <label className="full-span">
            新密码
            <input
              required
              type="password"
              value={newPassword}
              placeholder="至少 8 位（建议 ≥ 12 位混合字符）"
              onChange={e => {
                setNewPassword(e.target.value);
                setPwError('');
                setPwNote('');
              }}
            />
          </label>
          <div className="pw-meter full-span" style={{ marginTop: 0 }}>
            <div className="pw-track">
              <div className={`pw-bar ${strength.level}`} style={{ width: `${strength.pct}%` }} />
            </div>
            <div className="pw-meta">
              <span>新口令强度：{strength.label}</span>
              <span>离线不可找回</span>
            </div>
          </div>
          <label className="full-span">
            确认新密码
            <input
              required
              type="password"
              value={confirmPassword}
              placeholder="再次输入新密码"
              onChange={e => {
                setConfirmPassword(e.target.value);
                setPwError('');
                setPwNote('');
              }}
            />
          </label>
          <div className="full-span">
            <button type="submit" className="primary" disabled={pwBusy}>
              更新登录密码
            </button>
          </div>
        </form>
        {pwError && (
          <p role="alert" className="error" style={{ marginTop: 10 }}>
            {pwError}
          </p>
        )}
        {pwNote && (
          <output role="status" style={{ display: 'block', marginTop: 10 }}>
            {pwNote}
          </output>
        )}
      </section>

      <section className="card-box tinted">
        <h3 style={{ marginTop: 0, fontSize: '1rem' }}>本机数据存储位置</h3>
        <p className="muted" style={{ fontSize: '0.86rem', margin: '0 0 6px' }}>
          所有本地账号、身份密钥、通讯录与邮件均加密保存在以下应用数据目录的 <code>firefly.sqlite</code> 中（升级客户端不会覆盖此目录）：
        </p>
        <div className="path">{dataDir || '应用数据目录'}</div>
        <p className="muted" style={{ fontSize: '0.82rem', margin: '8px 0 0' }}>
          安全边界提示：本地库主密钥采用 Argon2id（64 MiB）包裹；若设备或数据库文件落入他人手中，离线抗爆破强度取决于您的登录口令复杂度，建议使用 12 位以上强口令并开启系统全盘加密。
        </p>
      </section>
    </div>
  );
}
