import React, { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

type Policy = {
  direct_limit: number;
  public_limit: number;
  cold_limit: number;
  pow_bits: number;
  pool_bytes: number;
  batch_global_limit: number;
  untrusted_total_limit: number;
  untrusted_pool_bytes: number;
  usb_payload_bytes: number;
  core_usb_payload_bytes: number;
  banned: string[];
};

const fields = [
  ['direct_limit', '每位发件人的加密私信上限', 0, 4294967295],
  ['public_limit', '每位发件人的公共邮件上限', 0, 4294967295],
  ['cold_limit', '未核验发件人每批新信上限', 0, 4294967295],
  ['batch_global_limit', '单批陌生人全局新信上限', 0, 4294967295],
  ['untrusted_total_limit', '陌生人活跃总条数上限', 0, 4294967295],
  ['pow_bits', 'PoW 难度（位，默认 20；调高后低难度外部节点来信将被拒收）', 20, 32],
  ['pool_bytes', '中转池空间上限（字节）', 0, 2 ** 50],
  ['untrusted_pool_bytes', '陌生人总空间配额上限（字节）', 0, 2 ** 50],
  ['usb_payload_bytes', '萤火 U 盘单次快照负载预算（字节，20 MiB–512 MiB）', 20 * 1024 * 1024, 512 * 1024 * 1024],
  ['core_usb_payload_bytes', '骨干 U 盘单次快照负载预算（字节，20 MiB–2 GiB）', 20 * 1024 * 1024, 2 * 1024 * 1024 * 1024],
] as const;

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '无效';
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GiB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

export default function AdminPolicy() {
  const [policy, setPolicy] = useState<Policy | null>(null);
  const [bans, setBans] = useState('');
  const [status, setStatus] = useState('');

  useEffect(() => {
    invoke<Policy>('get_policy')
      .then(p => {
        setPolicy(p);
        setBans(p.banned.join('\n'));
      })
      .catch(e => setStatus(String(e)));
  }, []);

  async function save(event: React.FormEvent) {
    event.preventDefault();
    if (!policy) return;
    try {
      await invoke('save_policy', {
        policy: { ...policy, banned: bans.split(/\s+/).filter(Boolean) },
      });
      setStatus('准入设置已保存');
    } catch (e) {
      setStatus(String(e));
    }
  }

  return (
    <form className="card-box" onSubmit={save} onChange={() => setStatus('')}>
      <h3 style={{ marginTop: 0, fontSize: 15 }}>防 DoS 准入阈值与空间配额</h3>
      {policy && (
        <div className="policy">
          {fields.map(([key, label, min, max]) => {
            const isByteField =
              key === 'pool_bytes' ||
              key === 'untrusted_pool_bytes' ||
              key === 'usb_payload_bytes' ||
              key === 'core_usb_payload_bytes';
            return (
              <label key={key} className={isByteField ? 'full-span' : undefined}>
                <span>
                  {label}
                  {isByteField ? (
                    <span className="muted">（约 {formatBytes(policy[key])}）</span>
                  ) : null}
                </span>
              <input
                name={key}
                type="number"
                required
                min={min}
                max={max}
                step="1"
                value={Number.isNaN(policy[key]) ? '' : policy[key]}
                onChange={e => setPolicy({ ...policy, [key]: e.target.valueAsNumber })}
              />
            </label>
            );
          })}
          <label className="full-span">
            封禁发件人（每行一个完整指纹）
            <textarea
              name="banned"
              rows={3}
              className="mono"
              value={bans}
              onChange={e => setBans(e.target.value)}
            />
          </label>
          <div className="full-span">
            <button type="submit" className="primary">
              保存准入设置
            </button>
          </div>
        </div>
      )}
      <output role="status" style={{ display: 'block', marginTop: 8 }}>
        {status}
      </output>
    </form>
  );
}
