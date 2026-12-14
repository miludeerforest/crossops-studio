import React, { useState } from 'react';

export function Accounts({ rows, load, onExit, refresh }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  async function save(path, data) {
    setBusy(true);
    setError('');
    try {
      await load('admin/users' + path, data);
      refresh();
    } catch (err) {
      if (err.cause === 401) return onExit();
      setError(err.cause === 409 ? '账号已存在，请换一个名称。' : '保存失败，请检查输入和权限后重试。');
    } finally { setBusy(false); }
  }
  function create(event) {
    event.preventDefault();
    save('', Object.fromEntries(new FormData(event.currentTarget)));
  }
  function change(row, label, patch) {
    if (window.confirm('确认对“' + row.username + '”执行“' + label + '”？该账号的所有会话将失效。')) {
      save('/' + row.id + '/access', patch);
    }
  }
  return <section className="panel manage">
    <form onSubmit={create} className="toolbar row">
      <label>新账号<input name="username" required autoComplete="off" spellCheck={false} maxLength={64} /></label>
      <label>初始密码<input type="password" name="password" required autoComplete="new-password" minLength={12} maxLength={256} placeholder="至少 12 个字符…" /></label>
      <button className="primary" disabled={busy}>{busy ? '保存中…' : '创建普通账号'}</button>
    </form>
    {error && <p className="notice" role="alert">{error}</p>}
    <div className="scroll" role="region" aria-label="账号列表" tabIndex={0}><table>
      <thead><tr><th>账号</th><th>来源</th><th>角色</th><th>状态</th><th>物流数据</th><th>操作</th></tr></thead>
      <tbody>{rows.map(row => {
        const admin = row.role === 'admin';
        const toggle = row.enabled ? '停用' : '启用';
        const grant = row.logistics_read ? '撤销物流权限' : '授权查看物流';
        return <tr key={row.id}>
          <td>{row.username}</td><td>{({ local: '本地', sop: '物流', abp: '创作' })[row.source]}</td>
          <td>{admin ? '管理员' : '普通用户'}</td><td>{row.enabled ? '已启用' : '已停用'}</td>
          <td>{admin || row.logistics_read ? '可查看及导出' : '无权限'}</td>
          <td>{admin ? '受保护' : <>
            <button disabled={busy} onClick={() => change(row, toggle, { enabled: !row.enabled })}>{toggle}</button>
            <button disabled={busy} onClick={() => change(row, grant, { logistics_read: !row.logistics_read })}>{grant}</button>
          </>}</td>
        </tr>;
      })}</tbody>
    </table></div>
  </section>;
}
