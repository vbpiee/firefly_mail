import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Identity, shortId } from './Identity';
import { HelpButton, HelpTopic } from './HelpModal';

type Disk = {
  uuid: string;
  type: string;
  generation: number;
  owner: boolean;
  bound: string[];
  read_only: boolean;
  free_bytes?: number | null;
};

function formatSpace(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes)) return '';
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GiB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

export default function Usb({
  ids,
  admin,
  onSync,
  onOpenHelp,
}: {
  ids: Identity[];
  admin: boolean;
  onSync: () => Promise<void>;
  onOpenHelp: (topic: HelpTopic) => void;
}) {
  const [path, setPath] = useState('');
  const [disk, setDisk] = useState<Disk | null>(null);
  const [blank, setBlank] = useState(false);
  const [kind, setKind] = useState('FIREFLY_NODE');
  const [members, setMembers] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [note, setNote] = useState('');
  const [remaining, setRemaining] = useState('');

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError('');
    setNote('');
    try {
      await action();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function inspect(location: string) {
    const found = await invoke<Disk>('usb_inspect', { path: location });
    setDisk(found);
    setMembers(found.bound);
  }

  async function choose() {
    const folder = await invoke<string | null>('choose_folder');
    if (!folder) return;
    setDisk(null);
    setBlank(false);
    setRemaining('');
    setPath('');
    const [location, exists] = await invoke<[string, boolean]>('usb_location', { folder });
    setPath(location);
    setBlank(!exists);
    if (exists) await inspect(location);
  }

  async function init() {
    setBlank(false);
    await invoke('usb_init', { path, kind });
    await inspect(path);
    setNote('初始化完成。请选择允许通过此盘同步的身份。');
  }

  async function exchange(command: string) {
    const result = await invoke<string>(command, { path, uuid: disk?.uuid });
    setRemaining(result === '请继续同步剩余批次' ? command : '');
    setNote(result);
    await inspect(path);
    await onSync();
  }

  return (
    <div className="page-wrap">
      <div className="page-header">
        <div>
          <h2>U盘管理与同步</h2>
          <p className="sub">归属端可签名更新绑定名单；访客端严格只读原名单交换；双代提交保障意外拔盘可回退</p>
        </div>
        <div className="page-actions">
          <HelpButton onClick={() => onOpenHelp('usb')} label="同步帮助与流程" />
          <button type="button" className="primary" disabled={busy} onClick={() => run(choose)}>
            选择 U 盘…
          </button>
        </div>
      </div>

      <fieldset disabled={busy} style={{ border: 0, padding: 0, margin: 0 }}>
        {!path && (
          <div className="card-box tinted">
            <p className="muted" style={{ margin: 0 }}>
              请插入 U 盘并点击右上角「选择 U 盘…」选中盘的根目录；若是不懂操作流程，可点击「同步帮助与流程」。
            </p>
          </div>
        )}

        {path && (
          <div className="card-box tinted" style={{ marginBottom: 14 }}>
            <strong style={{ fontSize: 13 }}>当前选定交换目录</strong>
            <p className="path" style={{ margin: '4px 0 0' }}>{path}</p>
          </div>
        )}

        {blank && (
          <div className="card-box" style={{ marginBottom: 14 }}>
            <h3 style={{ marginTop: 0 }}>初始化新 U 盘</h3>
            <p className="muted" style={{ fontSize: 13 }}>
              将在所选位置新建 Firefly_USB_Root 目录，保留盘上原有其他文件。初始化默认不绑定任何身份。
            </p>
            <div className="page-actions">
              {admin && (
                <select className="field-select" style={{ width: 'auto' }} value={kind} onChange={e => setKind(e.target.value)}>
                  <option value="FIREFLY_NODE">普通萤火盘</option>
                  <option value="CORE_NODE">骨干盘</option>
                </select>
              )}
              <button type="button" className="primary" onClick={() => run(init)}>
                初始化 U 盘
              </button>
            </div>
          </div>
        )}

        {disk && (
          <div className="list-stack" style={{ gap: 14 }}>
            <div className="card-box tinted">
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'flex-start', flexWrap: 'wrap', gap: 12 }}>
                <div>
                  <h3 style={{ margin: '0 0 6px' }}>
                    <span className={`badge ${disk.owner ? 'badge-verified' : 'badge-unverified'}`}>
                      {disk.owner ? '归属盘 · 可更新绑定' : '访客盘 · 只读名单同步'}
                    </span>
                  </h3>
                  <p style={{ margin: 0, fontSize: '0.92rem' }}>
                    第 {disk.generation} 代 · {disk.type === 'CORE_NODE' ? '骨干盘' : '普通萤火盘'}
                    {disk.read_only ? ' · 只读恢复' : ''}
                    {disk.free_bytes != null ? ` · 剩余空间 ${formatSpace(disk.free_bytes)}` : ''}
                  </p>
                </div>
                <div className="page-actions">
                  <button
                    type="button"
                    className="primary"
                    disabled={disk.read_only}
                    onClick={() => run(() => exchange('usb_sync'))}
                  >
                    双向同步
                  </button>
                  <button
                    type="button"
                    className="secondary"
                    disabled={disk.read_only}
                    onClick={() => run(() => exchange('usb_receive'))}
                  >
                    接收邮件
                  </button>
                  {remaining && (
                    <button
                      type="button"
                      className="soft-btn"
                      onClick={() => run(() => exchange(remaining))}
                    >
                      继续同步剩余批次
                    </button>
                  )}
                  {admin && disk.type === 'CORE_NODE' && (
                    <button
                      type="button"
                      className="soft-btn"
                      onClick={() => run(async () => setNote(await invoke('authorize_core', { path })))}
                    >
                      授权骨干盘
                    </button>
                  )}
                </div>
              </div>
            </div>

            {disk.type === 'FIREFLY_NODE' && (
              <div className="card-box">
                <h3 style={{ marginTop: 0, fontSize: 15 }}>通过此盘同步的身份名单</h3>
                {disk.owner ? (
                  <>
                    <div className="two-col-cards" style={{ marginBottom: 10 }}>
                      {ids.map(id => (
                        <label
                          key={id.pk_fp}
                          className={`identity-row ${members.includes(id.pk_fp) ? 'active' : ''}`}
                          style={{ margin: 0, justifyContent: 'flex-start' }}
                        >
                          <input
                            type="checkbox"
                            disabled={disk.read_only}
                            checked={members.includes(id.pk_fp)}
                            onChange={e =>
                              setMembers(
                                e.target.checked
                                  ? [...members, id.pk_fp]
                                  : members.filter(fp => fp !== id.pk_fp),
                              )
                            }
                          />
                          <span>
                            <strong>{id.nickname}</strong> · <span className="mono">{shortId(id.pk_fp)}</span>
                          </span>
                        </label>
                      ))}
                    </div>
                    {members.length > 1 && (
                      <p className="muted" style={{ fontSize: 12.5, margin: '6px 0' }}>
                        盘上的多个身份可被同时观察到。
                      </p>
                    )}
                    <button
                      type="button"
                      className="soft-btn"
                      disabled={disk.read_only}
                      onClick={() =>
                        run(async () => {
                          await invoke('usb_bind', { path, uuid: disk.uuid, members });
                          await inspect(path);
                          setNote('绑定名单已保存');
                        })
                      }
                    >
                      保存绑定
                    </button>
                  </>
                ) : (
                  <p className="muted" style={{ margin: 0, fontSize: 13 }}>
                    绑定身份：{disk.bound.map(shortId).join('、') || '无'}
                  </p>
                )}
              </div>
            )}

            <div className="card-box" style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 12 }}>
              <div>
                <strong style={{ fontSize: 14 }}>制作客户端离线分发盘</strong>
                <p className="muted" style={{ margin: '4px 0 0', fontSize: 12.5 }}>
                  校验发布者签名及全部安装包摘要后，写入 U 盘 `client_installers/` 目录
                </p>
              </div>
              <button
                type="button"
                className="secondary"
                onClick={() =>
                  run(async () => {
                    const source = await invoke<string | null>('choose_folder');
                    if (source) setNote(await invoke('export_distribution', { source, path }));
                  })
                }
              >
                导出客户端离线安装包与签名校验清单…
              </button>
            </div>
          </div>
        )}
      </fieldset>

      {(busy || note) && (
        <pre role="status" className="status-log" style={{ marginTop: 14 }}>
          {busy ? '处理中…' : note}
        </pre>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
