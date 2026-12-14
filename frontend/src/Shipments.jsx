import React, { useEffect, useMemo, useRef, useState } from 'react';
import { filterShipments, stage, stages } from './shipmentFilters.js';
import { Intake } from './Intake.jsx';

const localTime = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai', year: 'numeric', month: '2-digit', day: '2-digit',
  hour: '2-digit', minute: '2-digit', hourCycle: 'h23',
});

function History({ row, load, close, onExit }) {
  const ref = useRef(null);
  const [events, setEvents] = useState(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    const dialog = ref.current;
    dialog.showModal();
    load('logistics/shipments/' + row.id + '/route-history').then(value => {
      if (active) setEvents(value.route_history);
    }).catch(err => {
      if (!active) return;
      if (err.cause === 401) onExit();
      else setFailed(true);
    });
    return () => { active = false; dialog.close(); };
  }, [load, onExit, row.id]);
  return <dialog ref={ref} aria-labelledby="history-title" onClose={close}>
    <div className="row"><h2 id="history-title">路由历史</h2>
      <button onClick={() => ref.current.close()}>关闭</button></div>
    <h3>{row.waybill}</h3>
    <p>{row.carrier_name} · 入仓号 {row.inbound_number || '—'}</p>
    <p>{row.product_name || '未登记品名'} · {row.product_sku || '无 SKU'}</p>
    <p>抓取记录：{row.status}</p>
    {failed ? <p role="alert">读取失败，请关闭后重试。</p> : !events ? <p role="status">读取中…</p> :
      events.length === 0 ? <p>暂无路由历史。</p> :
        <ol className="timeline">{events.map(({ time, info }, index) => <li key={index}>
          <time>{time}</time><div>{info}</div>
        </li>)}</ol>}
  </dialog>;
}

export function Shipments({ rows: initial, load, onExit, admin }) {
  const [rows, setRows] = useState(initial);
  const [selected, setSelected] = useState([]);
  const [paused, setPaused] = useState(null);
  const [checks, setChecks] = useState(new Map());
  function showQueue(data) {
    setPaused(new Map(data.paused));
    setChecks(new Map(data.checks));
  }
  const [onlyPaused, setOnlyPaused] = useState(false);
  const [queueError, setQueueError] = useState(false);
  async function refreshQueue() {
    const data = await load('logistics/updates');
    showQueue(data);
  }
  useEffect(() => {
    if (!admin) return;
    let active = true;
    load('logistics/updates').then(data => {
      if (active) showQueue(data);
    }).catch(err => {
      if (!active) return;
      if (err.cause === 401) onExit();
      else setQueueError(true);
    });
    return () => { active = false; };
  }, [admin, load, onExit]);
  async function reload() {
    const next = await load('logistics/shipments');
    setRows(next); setPage(1); setSelected([]);
  }
  function go(next) { setPage(next); setSelected([]); }
  const [filters, setFilters] = useState({});
  const [page, setPage] = useState(1);
  const [size, setSize] = useState(20);
  const [detail, setDetail] = useState(null);
  const [download, setDownload] = useState('');
  const carriers = useMemo(() => new Map(rows.map(r => [r.carrier_code, r.carrier_name])), [rows]);
  const statuses = useMemo(() => [...new Set(rows.map(r => r.status))], [rows]);
  const filtered = useMemo(() => filterShipments(onlyPaused ? rows.filter(r => paused?.has(r.id)) : rows, filters),
    [rows, filters, onlyPaused, paused]);
  const pages = Math.max(1, Math.ceil(filtered.length / size));
  const invalid = filters.from && filters.to && filters.from > filters.to;
  function search(event) {
    event.preventDefault();
    setFilters(Object.fromEntries(new FormData(event.currentTarget)));
    go(1);
  }
  async function exportAll() {
    setDownload('busy');
    try {
      const response = await fetch('/api/v2/logistics/export', { cache: 'no-store' });
      if (response.status === 401) return onExit();
      if (!response.ok) throw new Error();
      const link = document.createElement('a');
      link.href = URL.createObjectURL(await response.blob());
      link.download = 'crossops-shipments.xlsx';
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 30000);
      setDownload('');
    } catch { setDownload('error'); }
  }
  return <section className="panel shipments">
    <div className="row toolbar">
      <h2>头程运单 <small>{rows.length.toLocaleString('zh-CN')} 票 · {carriers.size} 家物流商</small></h2>
      <span>{rows.length > 0 && '最近导入 ' + localTime.format(rows[0].imported_at) + '（北京时间）'}</span>
      <button className="secondary" onClick={exportAll} disabled={!rows.length || download === 'busy'}>
        {download === 'busy' ? '导出中…' : '导出全部 XLSX'}</button>
    </div>
    {download === 'error' && <p className="notice" role="alert">导出失败，请稍后再试。</p>}
    {admin && <Intake load={load} onExit={onExit} reload={reload} paused={paused} checks={checks} refreshQueue={refreshQueue}
      selected={selected} clear={() => setSelected([])} onlyPaused={onlyPaused}
      togglePaused={() => { setOnlyPaused(!onlyPaused); go(1); }} />}
    {queueError && <p className="notice" role="alert">队列读取失败，请刷新。</p>}
    <form className="query" onSubmit={search} onReset={() => { setFilters({}); setOnlyPaused(false); go(1); }}>
      <label>运单号 / 入仓号<input name="bills" autoComplete="off" spellCheck={false} placeholder="可用空格分隔多个单号…" /></label>
      <label>主品名 / SKU<input name="product" autoComplete="off" placeholder="输入关键词…" /></label>
      <label>物流商<select name="carrier"><option value="">全部物流商</option>
        {[...carriers].map(([code, name]) => <option value={code} key={code}>{name}</option>)}</select></label>
      <label>路由状态<select name="stage"><option value="">全部路由</option>
        {Object.entries(stages).map(([key, name]) => <option key={key} value={key}>{name}</option>)}</select></label>
      <label>最新路由起始日<input name="from" type="date" /></label>
      <label>最新路由截止日<input name="to" type="date" /></label>
      <label>抓取记录<select name="status"><option value="">全部状态</option>
        {statuses.map(name => <option key={name}>{name}</option>)}</select></label>
      <div><button type="reset">重置</button><button className="primary">查询</button></div>
    </form>
    {invalid ? <p className="notice" role="alert">起始日期不能晚于截止日期。</p> : <>
      <div className="row toolbar pagination">
        <span aria-live="polite">匹配 {filtered.length.toLocaleString('zh-CN')} 票 · 第 {page} / {pages} 页</span>
        <div className="filters">
          <select aria-label="每页条数" value={size} onChange={e => { setSize(Number(e.target.value)); go(1); }}>
            <option value="20">20 条</option><option value="50">50 条</option>
          </select>
          <button disabled={page <= 1} onClick={() => go(page - 1)}>上一页</button>
          <button disabled={page >= pages} onClick={() => go(page + 1)}>下一页</button>
        </div>
      </div>
      {!filtered.length ? <div className="empty">没有匹配的运单，请调整筛选条件。</div> :
        <div key={page + ':' + size + ':' + JSON.stringify(filters)} className="scroll" role="region" aria-label="运单列表" tabIndex={0}>
          <table><thead><tr><th>运单号 / 入仓号</th><th>物流商</th><th>主品名 / SKU</th><th>最新路由</th><th>抓取记录</th></tr></thead>
            <tbody>{filtered.slice((page - 1) * size, page * size).map(row => <tr key={row.id}>
              <td><div className="pick">{admin && <label><input type="checkbox" aria-label={'选择 ' + row.waybill}
                disabled={!paused || paused.has(row.id)} checked={selected.includes(row.id)}
                onChange={e => setSelected(e.target.checked ? [...selected, row.id] : selected.filter(id => id !== row.id))} /></label>}
                <button className="bill" onClick={() => setDetail(row)}><b>{row.waybill}</b>
                <small>{row.inbound_number || '查看路由历史'}</small>
                {paused?.has(row.id) && <small>暂停 · #{paused.get(row.id)}</small>}
                {checks.has(row.id) && <small>{{ ok: '本地通过', no_history: '暂无历史', mismatch: '物流商不符', invalid_history: '历史格式异常' }[checks.get(row.id)]}</small>}
              </button></div></td>
              <td>{row.carrier_name}</td>
              <td className="product">{row.product_name || '—'}<code>{row.product_sku}</code></td>
              <td className="route"><small>{row.route_time} · {stages[stage(row.route_info)]}</small>{row.route_info || '—'}</td>
              <td>{row.status}</td>
            </tr>)}</tbody>
          </table>
        </div>}
    </>}
    {detail && <History row={detail} close={() => setDetail(null)} load={load} onExit={onExit} />}
  </section>;
}
