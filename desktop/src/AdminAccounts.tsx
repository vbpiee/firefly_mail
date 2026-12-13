import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';

type Account = [username: string, admin: boolean];

export default function AdminAccounts() {
  const [accounts, setAccounts] = useState<Account[] | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    invoke<Account[] | null>('managed_accounts')
      .then(setAccounts)
      .catch(e => setError(String(e)));
  }, []);

  async function update(username: string, enabled: boolean) {
    setPending(true);
    setError('');
    try {
      await invoke('set_account_admin', { username, enabled });
      setAccounts(await invoke<Account[]>('managed_accounts'));
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }

  return (
    <>
      {accounts && (
        <section className="card-box admin-accounts">
          <h3 style={{ marginTop: 0, fontSize: 15 }}>本机管理员账号授权</h3>
          {accounts.length === 0 && (
            <p className="muted" style={{ margin: 0, fontSize: 13 }}>
              创建其他本地账号后，可在此授权。
            </p>
          )}
          {accounts.map(([username, admin]) => (
            <div className="admin-account-row" key={username}>
              <span>
                <strong>{username}</strong> · {admin ? '管理员' : '普通账号'}
              </span>
              <button
                type="button"
                className={admin ? 'secondary' : 'soft-btn'}
                disabled={pending}
                onClick={() => update(username, !admin)}
              >
                {admin ? '撤销管理员' : '设为管理员'}
              </button>
            </div>
          ))}
        </section>
      )}
      {error && <p role="alert" className="error">{error}</p>}
    </>
  );
}
