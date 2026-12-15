import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Identity, shortId } from './Identity';
import { HelpButton, HelpTopic } from './HelpModal';

type DelegatedCandidate = {
  identity: Identity;
  account: string;
};

type Disk = {
  uuid: string;
  type: string;
  generation: number;
  owner: boolean;
  local_owned?: boolean;
  bound: string[];
  delegated_candidates?: DelegatedCandidate[];
  my_delegated?: string[];
  read_only: boolean;
  free_bytes?: number | null;
};

type SyncProgress = {
  percent: number;
  label: string;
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
  const [progress, setProgress] = useState<SyncProgress | null>(null);
  const [manualOpen, setManualOpen] = useState(false);
  const [manualPath, setManualPath] = useState('');

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    try {
      listen<SyncProgress>('usb-progress', event => {
        if (active && event.payload) {
          setProgress({
            percent: Math.min(100, Math.max(0, Number(event.payload.percent) || 0)),
            label: String(event.payload.label || '同步处理中…'),
          });
        }
      })
        .then(fn => {
          if (active) unlisten = fn;
          else fn();
        })
        .catch(() => {});
    } catch {
      // Ignore event subscription errors in restricted test hosts.
    }
    return () => {
      active = false;
      if (unlisten) unlisten();
    };
  }, []);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError('');
    setNote('');
    try {
      await action();
    } catch (e) {
      setProgress(null);
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function inspect(location: string) {
    const found = await invoke<Disk>('usb_inspect', { path: location });
    setDisk(found);
    const allowed = new Set([
      ...ids.map(id => id.pk_fp),
      ...(found.delegated_candidates || []).map(c => c.identity.pk_fp),
    ]);
    setMembers(found.bound.filter(fp => allowed.has(fp)));
  }

  async function selectFolderPath(folder: string) {
    setDisk(null);
    setBlank(false);
    setRemaining('');
    setProgress(null);
    setPath('');
    const [location, exists] = await invoke<[string, boolean]>('usb_location', { folder });
    setPath(location);
    setBlank(!exists);
    if (exists) await inspect(location);
  }

  async function choose() {
    try {
      const folder = await invoke<string | null>('choose_folder');
      if (!folder) return;
      await selectFolderPath(folder);
    } catch (e) {
      const msg = String(e);
      if (msg.includes('zenity') || msg.includes('手动输入路径')) {
        setManualOpen(true);
      }
      throw e;
    }
  }

  async function init() {
    setBlank(false);
    setProgress(null);
    await invoke('usb_init', { path, kind });
    await inspect(path);
    setNote('初始化完成。请选择允许通过此盘同步的身份。');
  }

  async function exchange(command: string) {
    setProgress({
      percent: 5,
      label: command === 'usb_sync' ? '准备执行 U 盘双向同步…' : '准备读取 U 盘新邮件…',
    });
    const result = await invoke<string>(command, { path, uuid: disk?.uuid });
    setRemaining(result === '请继续同步剩余批次' ? command : '');
    setProgress({
      percent: result === '请继续同步剩余批次' ? 45 : 100,
      label: result === '请继续同步剩余批次' ? '本批已完成，请点击继续同步剩余批次' : '同步完成',
    });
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
          <button
            type="button"
            className="secondary"
            disabled={busy}
            onClick={() => setManualOpen(v => !v)}
          >
            手动输入路径…
          </button>
          <button type="button" className="primary" disabled={busy} onClick={() => run(choose)}>
            选择 U 盘…
          </button>
        </div>
      </div>

      <fieldset disabled={busy} style={{ border: 0, padding: 0, margin: 0 }}>
        {manualOpen && (
          <form
            className="card-box"
            style={{ marginBottom: 14, display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}
            onSubmit={e => {
              e.preventDefault();
              const target = manualPath.trim();
              if (!target) return;
              run(async () => {
                await selectFolderPath(target);
                setManualOpen(false);
              });
            }}
          >
            <input
              className="field-input"
              style={{ flex: 1, minWidth: 240 }}
              aria-label="手动输入 U 盘挂载路径"
              placeholder="例如 /media/user/USB_DRIVE 或 U 盘根目录完整路径"
              value={manualPath}
              onChange={e => setManualPath(e.target.value)}
            />
            <button type="submit" className="primary">
              打开目录
            </button>
          </form>
        )}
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
            <p className="muted" style={{ fontSize: 12.5, marginTop: 4 }}>
              文件系统建议：跨 Windows / macOS / Linux 交换请首选 <strong>exFAT</strong>（小容量萤火 U 盘亦可用 FAT32）；<strong>骨干 U 盘禁止使用 NTFS</strong>，创建时将自动校验拦截并提示格式化为 exFAT。
            </p>
            <div className="page-actions">
              {admin && (
                <select className="field-select" style={{ width: 'auto' }} value={kind} onChange={e => setKind(e.target.value)}>
                  <option value="FIREFLY_NODE">萤火 U 盘</option>
                  <option value="CORE_NODE">骨干 U 盘</option>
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
                    第 {disk.generation} 代 · {disk.type === 'CORE_NODE' ? '骨干 U 盘' : '萤火 U 盘'}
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
                      授权骨干 U 盘
                    </button>
                  )}
                </div>
              </div>
            </div>

            {disk.type === 'FIREFLY_NODE' && (() => {
              const delegatedList = disk.delegated_candidates || [];
              const permittedSet = new Set([
                ...ids.map(id => id.pk_fp),
                ...delegatedList.map(c => c.identity.pk_fp),
              ]);
              const staleBound = disk.bound.filter(fp => !permittedSet.has(fp));
              const myDelegatedSet = new Set(disk.my_delegated || []);
              return (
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
                      {delegatedList.length > 0 && (
                        <div style={{ marginTop: 10 }}>
                          <div className="muted" style={{ fontSize: 12.5, marginBottom: 6 }}>
                            同机其他账号已授权代收发的身份（由对方登录并签名委托）：
                          </div>
                          <div className="two-col-cards" style={{ marginBottom: 10 }}>
                            {delegatedList.map(({ identity: cid, account: ownerAcct }) => (
                              <label
                                key={cid.pk_fp}
                                className={`identity-row ${members.includes(cid.pk_fp) ? 'active' : ''}`}
                                style={{ margin: 0, justifyContent: 'flex-start' }}
                              >
                                <input
                                  type="checkbox"
                                  disabled={disk.read_only}
                                  checked={members.includes(cid.pk_fp)}
                                  onChange={e =>
                                    setMembers(
                                      e.target.checked
                                        ? [...members, cid.pk_fp]
                                        : members.filter(fp => fp !== cid.pk_fp),
                                    )
                                  }
                                />
                                <span>
                                  <strong>{cid.nickname}</strong> · <span className="mono">{shortId(cid.pk_fp)}</span>{' '}
                                  <span className="badge badge-verified">账号 {ownerAcct} 已授权</span>
                                </span>
                              </label>
                            ))}
                          </div>
                        </div>
                      )}
                      {staleBound.length > 0 && (
                        <p className="muted" style={{ fontSize: 12.5, margin: '6px 0' }}>
                          提示：盘上原有指纹 {staleBound.map(shortId).join('、')} 已撤销授权或停用，请点击「保存绑定」将其移出名单。
                        </p>
                      )}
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
                            setProgress(null);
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
                    <>
                      <p className="muted" style={{ margin: 0, fontSize: 13 }}>
                        绑定身份：{disk.bound.map(shortId).join('、') || '无'}
                      </p>
                      {disk.local_owned && ids.length > 0 && (
                        <div style={{ marginTop: 12, paddingTop: 12, borderTop: '1px solid var(--ff-border)' }}>
                          <strong style={{ fontSize: 13.5 }}>委托此同机萤火 U 盘代收发我的身份</strong>
                          <p className="muted" style={{ fontSize: 12.5, margin: '4px 0 8px' }}>
                            该萤火 U 盘归属于本机其他账号。点击授权后，需由归属账号登录并勾选「保存绑定」写入 U 盘；盘主可代收您的加密密文但永远无法解密阅读，需等您本机登录后自动解锁并生成回执。
                          </p>
                          <div className="list-stack" style={{ gap: 8 }}>
                            {ids.map(id => {
                              const granted = myDelegatedSet.has(id.pk_fp);
                              return (
                                <div key={id.pk_fp} className={`identity-row ${granted ? 'active' : ''}`}>
                                  <span>
                                    <strong>{id.nickname}</strong> · <span className="mono">{shortId(id.pk_fp)}</span>{' '}
                                    <span className={`badge ${granted ? 'badge-verified' : 'badge-unverified'}`}>
                                      {granted ? '已授权此盘代收发' : '未授权'}
                                    </span>
                                  </span>
                                  <button
                                    type="button"
                                    className={granted ? 'danger-link' : 'soft-btn'}
                                    disabled={disk.read_only}
                                    onClick={() =>
                                      run(async () => {
                                        await invoke('usb_delegate', {
                                          path,
                                          uuid: disk.uuid,
                                          fp: id.pk_fp,
                                          grant: !granted,
                                        });
                                        await inspect(path);
                                        setNote(
                                          !granted
                                            ? `已授权此盘为「${id.nickname}」代收发，请切换归属账号保存绑定`
                                            : `已撤销对「${id.nickname}」的代收发授权，建议归属账号重新保存绑定`,
                                        );
                                      })
                                    }
                                  >
                                    {granted ? '撤销授权' : '授权代收发'}
                                  </button>
                                </div>
                              );
                            })}
                          </div>
                        </div>
                      )}
                    </>
                  )}
                </div>
              );
            })()}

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
                    setProgress(null);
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

      {progress && (
        <div
          className="usb-progress-wrap"
          role="progressbar"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={progress.percent}
        >
          <div className="usb-progress-head">
            <span>{progress.label}</span>
            <b>{progress.percent}%</b>
          </div>
          <div className="usb-progress-track">
            <div className="usb-progress-fill" style={{ width: `${progress.percent}%` }} />
          </div>
        </div>
      )}

      {(busy || note) && (
        <pre role="status" className="status-log" style={{ marginTop: 14 }}>
          {busy ? progress?.label || '处理中…' : note}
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
