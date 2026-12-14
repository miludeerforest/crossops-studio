import React, { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { Brand, Workspace } from './Workspace.jsx';
import './style.css';
import './operations.css';

async function api(path, body) {
  const upload = body instanceof File;
  const response = await fetch('/api/v2/' + path, {
    method: body ? 'POST' : 'GET',
    headers: body ? { 'Content-Type': upload ? 'application/octet-stream' : 'application/json', 'X-CrossOps': '1' } : {},
    body: upload ? body : body && JSON.stringify(body),
    cache: 'no-store',
    signal: AbortSignal.timeout(upload ? 30000 : 15000),
  });
  if (!response.ok) throw new Error('请求失败', { cause: response.status });
  return response.status === 204 ? null : response.json();
}

function Login({ onLogin }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  async function submit(event) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    setBusy(true);
    setError('');
    try {
      onLogin(await api('auth/login', Object.fromEntries(data)));
    } catch (err) {
      setError(err.cause === 401 ? '账号或密码不正确，请重新输入。' : '登录暂不可用，请稍后再试。');
    } finally {
      setBusy(false);
    }
  }
  return <main className="entry"><form onSubmit={submit} className="panel login">
    <Brand />
    <h1>登录运营工作台</h1>
    <label>账号<input name="username" autoComplete="username" spellCheck={false} required /></label>
    <label>密码<input name="password" type="password" autoComplete="current-password" required /></label>
    {error && <p role="alert">{error}</p>}
    <button className="primary" disabled={busy}>{busy ? '登录中…' : '登录'}</button>
  </form></main>;
}

function App() {
  const [user, setUser] = useState(undefined);
  const [error, setError] = useState('');
  useEffect(() => {
    api('auth/me').then(setUser).catch(err => {
      if (err.cause === 401) setUser(null);
      else setError('无法连接工作台，请检查网络或 API 服务。');
    });
  }, []);
  if (user === undefined) return <main className="entry"><div role="status">
    {error || '正在确认登录状态…'} {error && <button onClick={() => location.reload()}>重试</button>}
  </div></main>;
  if (user === null) return <Login onLogin={setUser} />;
  return <Workspace user={user} load={api} onExit={() => setUser(null)} />;
}

createRoot(document.getElementById('root')).render(<App />);
