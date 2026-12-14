import React, { useState } from 'react';

const labels = { empty: '未配置', sealed: '已加密 · 未验证登录', unreadable: '无法解密，请检查密钥' };
const date = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'short', timeStyle: 'short', timeZone: 'Asia/Shanghai' });

export function CarrierSettings({ initial, load, onExit }) {
  const [status, setStatus] = useState(initial);
  const [edit, setEdit] = useState(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [message, setMessage] = useState('');

  function choose(code, clear = false, reset = false) {
    setMessage(''); setError(''); setEdit({ code, clear, reset });
  }
  async function submit(event, carrier) {
    event.preventDefault();
    const form = event.currentTarget;
    const data = new FormData(form);
    const change = edit.reset ? { reset: true } : edit.clear ? { clear: true } : {
      credentials: { username: data.get('account'), password: data.get('secret') },
    };
    setError(''); setBusy(true);
    try {
      await load('admin/carriers/' + carrier.code, { revision: carrier.revision, ...change });
      form.reset();
      setEdit(null);
      setMessage(carrier.name + (edit.reset ? '已解除保护，未发起登录。' : edit.clear ? '凭据已清除。' : '凭据已加密保存，未发起登录。'));
      setStatus(await load('system/status'));
    } catch (err) {
      if (err.cause === 401) return onExit();
      setError({ 409: '配置已变化，请刷新后再操作。', 422: '请检查账号和密码，不能留空或包含控制字符。',
        403: '仅管理员可修改。' }[err.cause] || '请求失败，请刷新确认当前状态。');
    } finally { setBusy(false); }
  }
  return <section className="panel setting vault" aria-labelledby="vault-title">
    <div className="row"><h2 id="vault-title">物流商账号</h2><small>外部抓取已关闭</small></div>
    <p>账号和密码一起加密，不会回显。修改时需要重新填写两项。</p>
    <p>各物流商独立计数。账号或密码错误 2 次即停止重试；账号异常立即停止。保存凭据不会解除保护。</p>
    {!status.vaultReady && <p role="alert">服务器密钥未就绪，暂不可修改。</p>}
    {status.carriers.map(c => <article key={c.code}>
      <div className="row">
        <div><strong>{c.name}</strong><small>{c.readOnly ? '只读详情' : '支持刷新路由'}</small>
          <p>{labels[c.state]} {c.changedAt && <small>· {date.format(c.changedAt)} 北京时间</small>}</p></div>
        <div className="row">
          {c.blocked && c.state === 'sealed' && <button className="secondary" disabled={busy}
            onClick={() => choose(c.code, false, true)}>解除保护</button>}
          {c.state !== 'empty' && <button className="danger" disabled={!status.vaultReady || busy}
            aria-label={'清除' + c.name + '凭据'} onClick={() => choose(c.code, true)}>清除</button>}
          <button className="secondary" disabled={!status.vaultReady || busy} aria-expanded={edit?.code === c.code && !edit.clear && !edit.reset}
            aria-label={'配置' + c.name + '凭据'} onClick={() => choose(c.code)}>{c.state === 'empty' ? '配置账号' : '替换凭据'}</button>
        </div>
      </div>
      {c.blocked ? <p role="alert">已停止重试 · 账密错误 {c.credentialErrors}/2。请核实账号状态及凭据后手动解除。</p> :
        c.credentialErrors > 0 && <p>账密错误 {c.credentialErrors}/2 · 再错一次将停止重试。{c.retryAt > Date.now() && '冷却至 ' + date.format(c.retryAt) + '（北京时间）'}</p>}
      {edit?.code === c.code && <form key={String(edit.clear) + String(edit.reset)} onSubmit={e => submit(e, c)} autoComplete="off">
        {edit.reset ? <p>已核实{c.name}账号和密码？确认后清零错误次数，不会立即登录。</p> :
          edit.clear ? <p>确认清除{c.name}账号和密码？此操作不可撤销。</p> : <>
          <label>物流商账号<input name="account" autoComplete="off" spellCheck={false} maxLength={192} required /></label>
          <label>密码<input name="secret" autoComplete="new-password" type="password" maxLength={512} required /></label>
        </>}
        <button className="primary" disabled={busy}>{busy ? '提交中…' : edit.reset ? '确认解除' : edit.clear ? '确认清除' : '加密保存'}</button>
        <button type="button" disabled={busy} onClick={() => { setEdit(null); setError(''); }}>取消</button>
      </form>}
    </article>)}
    {message && <div role="status">{message}</div>}
    {error && <p role="alert">{error}</p>}
  </section>;
}
