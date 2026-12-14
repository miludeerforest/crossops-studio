import React, { useState } from 'react';

export function Intake({ load, onExit, reload, paused, checks, refreshQueue, selected, clear, onlyPaused, togglePaused }) {
  const [preview, setPreview] = useState(null);
  const [busy, setBusy] = useState('');
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');
  const batches = new Map();
  for (const [id, job] of paused || []) {
    const batch = batches.get(job) || { total: 0, done: 0, issues: 0 };
    batch.total++;
    if (checks.has(id)) {
      batch.done++;
      if (checks.get(id) !== 'ok') batch.issues++;
    }
    batches.set(job, batch);
  }

  async function request(action, body) {
    setError('');
    setMessage('');
    setBusy(action);
    if (action === 'preview' || action === 'import') setPreview(null);
    try {
      const result = await load('logistics/' + action, body);
      if (action === 'preview') setPreview(result);
      if (action === 'import') {
        setMessage('已新增 ' + result.inserted + ' 票，未创建抓取任务。');
        await reload();
      }
      if (action === 'updates') {
        setMessage('已加入 ' + result.added + ' 票，跳过已排队 ' + result.skipped + ' 票。执行仍暂停。');
        clear();
        await refreshQueue();
      }
      if (action.endsWith('/check')) {
        setMessage('本次离线检查 ' + result.checked + ' 票，未改写运单或抓取状态。');
        await refreshQueue();
      }
    } catch (err) {
      if (err.cause === 401) return onExit();
      setError({
        403: '需要管理员权限。', 409: '预检已失效，请重新选择文件。', 413: '文件不能超过 4 MiB。',
        422: action === 'preview' ? '请检查 XLSX、运单号表头、行列数和解压大小。' : '运单选择已失效，请刷新。',
        429: '正在处理另一份表格，请稍后再试。',
      }[err.cause] || '请求或刷新失败，请刷新页面核对结果。');
    } finally { setBusy(''); }
  }
  function choose(event) {
    const file = event.target.files[0];
    event.target.value = '';
    if (!file) return;
    if (file.size > 4 * 1024 * 1024 || !/\.xlsx$/i.test(file.name)) {
      setPreview(null); setMessage(''); setError('请选择不超过 4 MiB 的 .xlsx 文件。'); return;
    }
    request('preview', file);
  }
  return <div className="intake">
    <details>
      <summary>从 Excel 导入运单</summary>
      <p>首张表须有“运单号”列，可含入仓单号、品名、SKU 和最新路由。最多 5,000 行、64 列、4 MiB。</p>
      <div className="row"><input aria-label="选择 XLSX 预检" type="file" accept=".xlsx" onChange={choose} disabled={!!busy} />
        <small>只新增，不覆盖；文件内重复保留首条。预检 10 分钟内有效。</small></div>
      {preview && <div className="sample">
        <strong>可新增 {preview.ready} 票</strong> · 已存在 {preview.existing} · 文件重复 {preview.duplicates} · 无效 {preview.invalid}
        {preview.invalid > 0 && <p>无效行号（前 10 条）：{preview.invalidLines.join('、')}</p>}
        {preview.sample.map(row => <p key={row.waybill}>{row.carrier_name} · {row.waybill} · {row.product_name || '未登记品名'} · {row.product_sku || '无 SKU'}</p>)}
        <div className="row"><button className="primary" disabled={!!busy || !preview.ready}
          onClick={() => request('import', { token: preview.token })}>确认新增 {preview.ready} 票</button>
          <button onClick={() => setPreview(null)}>取消</button></div>
      </div>}
    </details>
    <div className="row">
      <button className="secondary" disabled={!!busy || !selected.length || !paused}
        onClick={() => request('updates', { ids: selected })}>加入更新队列（{selected.length}）</button>
      <label><input type="checkbox" checked={onlyPaused} disabled={!paused} onChange={togglePaused} />仅看新队列（{paused?.size ?? '—'}）</label>
      <small>仅本页勾选有效 · 执行暂停，不联系物流商</small>
    </div>
    {batches.size > 0 && <details className="checkpoints">
      <summary>离线检查 · {checks.size} / {paused.size} 票已检查</summary>
      <p>核对新队列中的单号、物流商与已有路由格式。每次最多 10 票，进度可续，不代表物流商已更新。</p>
      {[...batches].map(([job, batch]) => <div className="row" key={job}>
        <strong>#{job}</strong><progress aria-label={'任务 ' + job + ' 离线进度'} value={batch.done} max={batch.total} />
        <span>{batch.done} / {batch.total} · 需核对 {batch.issues}</span>
        {batch.done < batch.total && <button className="secondary" disabled={!!busy}
          onClick={() => request('updates/' + job + '/check', {})}>{batch.done ? '继续检查' : '开始检查'}</button>}
      </div>)}
    </details>}
    <div role="status">{busy ? '正在处理…' : message}</div>
    {error && <p role="alert">{error}</p>}
  </div>;
}
