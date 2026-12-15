import appIconUrl from './assets/app-icon.png';

export default function TermsModal({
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
      <section className="card modal-wide" role="dialog" aria-modal="true" aria-labelledby="terms-title">
        <div className="modal-head">
          <div className="modal-title-wrap">
            <img src={appIconUrl} alt="萤火之光" style={{ width: 32, height: 32, borderRadius: 8 }} />
            <div>
              <h3 id="terms-title" style={{ margin: 0 }}>使用协议与免责声明</h3>
              <small className="muted">PolyForm Noncommercial 1.0.0 · 仅限非商业学习与测试使用</small>
            </div>
          </div>
          <button type="button" className="icon-close" aria-label="关闭使用协议与免责声明" onClick={onClose}>
            ✕
          </button>
        </div>

        <p style={{ marginTop: 0, fontSize: '0.92rem' }}>
          使用「萤火之光（Firefly Mail）」前，请您仔细阅读并充分理解以下条款：
        </p>

        <div className="list-stack" style={{ gap: 10 }}>
          <div className="card-box tinted">
            <strong>1. 使用定位与非商业许可</strong>
            <p className="muted" style={{ margin: '4px 0 0', fontSize: '0.88rem' }}>
              本软件仅供个人开发学习、离线通信研究及网络测试使用，不适用于生产环境或对安全性、可靠性、合规性有严格要求的业务场景。本软件依据 <strong>PolyForm Noncommercial License 1.0.0</strong> 许可发布，仅限免费学习、测试与非营利用途，禁止任何商业使用或变相收费分发。
            </p>
          </div>
          <div className="card-box tinted">
            <strong>2. 技术与安全免责</strong>
            <p className="muted" style={{ margin: '4px 0 0', fontSize: '0.88rem' }}>
              本软件所使用的密码学组合、协议设计及工程架构均未经过独立第三方权威安全审计与严格检验，可能存在未知缺陷、实现漏洞或数据异常风险。本软件按“现状（AS IS）”提供，不附带任何明示或暗示的担保。
            </p>
          </div>
          <div className="card-box tinted">
            <strong>3. 信息与密钥自主责任</strong>
            <p className="muted" style={{ margin: '4px 0 0', fontSize: '0.88rem' }}>
              使用者须自行对通过本软件传递及存储信息的完整性、保密性、可用性负责，并自行妥善保管登录口令、18 词助记词及 `.ffkey` 备份文件。因采用全离线本地加密架构，口令或密钥遗失将导致数据永久无法恢复。
            </p>
          </div>
          <div className="card-box tinted">
            <strong>4. 合规使用与责任豁免</strong>
            <p className="muted" style={{ margin: '4px 0 0', fontSize: '0.88rem' }}>
              使用者须自觉遵守所在国家或地区的法律法规，不得将本软件用于任何违法违规活动。因使用、误用或无法使用本软件所产生的任何直接或间接后果（包括但不限于信息泄露、数据丢失、设备损坏或法律责任），均由使用者自行承担，开发者不承担任何责任。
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
