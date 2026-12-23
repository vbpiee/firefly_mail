import appIconUrl from './assets/app-icon.png';

export const APP_VERSION = '1.0.1';
export const PROTOCOL_LABEL = 'ffusb/3.1 · v=31';

export default function AboutModal({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  if (!open) return null;
  return (
    <div
      className="overlay"
      onClick={e => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <section className="card modal-wide" role="dialog" aria-modal="true" aria-labelledby="about-title">
        <div className="modal-head">
          <div className="modal-title-wrap">
            <img src={appIconUrl} alt="萤火之光" style={{ width: 32, height: 32, borderRadius: 8 }} />
            <div>
              <h3 id="about-title" style={{ margin: 0 }}>关于萤火之光</h3>
              <small className="muted">Firefly Mail · 离线社区分布式传信终端</small>
            </div>
          </div>
          <button type="button" className="icon-close" aria-label="关闭项目简介" onClick={onClose}>
            ✕
          </button>
        </div>

        <div className="about-hero">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', marginBottom: 8 }}>
            <span className="badge badge-firefly">当前版本 {APP_VERSION}</span>
            <span className="badge badge-public mono">协议 {PROTOCOL_LABEL}</span>
            <span className="badge badge-verified">全离线零外网</span>
            <span className="badge badge-unverified">PolyForm Noncommercial 1.0.0</span>
          </div>
          <p style={{ margin: 0, fontSize: '0.92rem' }}>
            假设在一个互联网与无线电通信完全消失的世界中，你我依靠U 盘接力传递交换信息、发布求助与动态。使相隔异地的家人、朋友也能彼此看见。让每一个志愿节点如同黑夜中的萤火虫，带来安全、可靠的微光连接。愿「萤火之光」伴你身边，希望永在！
          </p>
        </div>

        <div className="about-grid">
          <div className="card-box tinted">
            <strong>🔐 端到端混合信封加密</strong>
            <p className="muted">
              采用 RFC 9180 HPKE（X25519 + ChaCha20-Poly1305）与 Ed25519 签名；一封加密私信群发多人时载荷仅存 1 份，大幅节省 U 盘与节点空间。
            </p>
          </div>
          <div className="card-box tinted">
            <strong>💾 双代原子 U 盘同步</strong>
            <p className="muted">
              写入先校验再切换代际指针，意外拔盘可自动回退；严格区分「归属盘」与「访客盘」，锁屏状态下绝不提前签发回执。
            </p>
          </div>
          <div className="card-box tinted">
            <strong>🛡️ 共用电脑与防爆破隔离</strong>
            <p className="muted">
              同一台电脑按本地账号加密隔离收件箱、已发送与通讯录；配备 64 MiB Argon2id 密钥派生、登录渐进冷却与空闲自动锁屏。
            </p>
          </div>
          <div className="card-box tinted">
            <strong>♻️ 运输介质过期自动回收</strong>
            <p className="muted">
              支持自选 3 / 7 / 14 天投递有效期；全员签收或超出有效期（+12h 宽限）后，同步时自动清理介质过期密文以循环利用空间，个人归档永久保留。
            </p>
          </div>
        </div>

        <div className="modal-actions">
          <button type="button" className="primary" autoFocus onClick={onClose}>
            关闭
          </button>
        </div>
      </section>
    </div>
  );
}
