import React, { useEffect, useRef, useState } from 'react';
import { domains, statuses, selectTasks } from './tasks.js';
import { Accounts } from './Accounts.jsx';
import { Shipments } from './Shipments.jsx';
import { CarrierSettings } from './CarrierSettings.jsx';

const paths = {
  overview: 'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
  commerce: 'M3 21V4M3 21h18M7 15l5-5 3 3 6-8M16 5h5v5',
  studio: 'M3 5h12v14H3zM15 10l6-4v12l-6-4',
  logistics: 'M3 7l9-5 9 5v10l-9 5-9-5zM3 7l9 5 9-5M12 12v10M7 5l9 5',
  shipments: 'M2 5h12v12H2zM14 9h4l4 5v3h-8M8 19a2 2 0 1 1-4 0 2 2 0 1 1 4 0M20 19a2 2 0 1 1-4 0 2 2 0 1 1 4 0',
  users: 'M15 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0M3 21a8 7 0 0 1 16 0M18 6h5m-2.5-2.5v5',
  system: 'M3 7h5m4 0h9M3 17h9m4 0h5M8 4h4v6H8zM12 14h4v6h-4z',
  moon: 'M21 14A9 9 0 0 1 10 3a9 9 0 1 0 11 11Z',
  sun: 'M16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5',
  close: 'M6 6l12 12M6 18L18 6',
  refresh: 'M19 4v6h-6M5 20v-6h6M19 10a7.5 7.5 0 0 0-14-1M5 14a7.5 7.5 0 0 0 14 1',
  arrow: 'M9 6l6 6-6 6',
};
function Icon({ name }) {
  return <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor"
    strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={paths[name]} /></svg>;
}

export function Brand() {
  return <div className="brand" translate="no">
    <svg width="34" height="34" viewBox="0 0 36 36" aria-hidden="true">
      <rect width="36" height="36" rx="10" fill="#2563eb" />
      <path d="M26 10H15l-8 8 8 8h11M15 18h13" fill="none" stroke="white" strokeWidth="3" />
    </svg>CrossOps <small>Studio</small>
  </div>;
}

const mx = { timeZone: 'America/Mexico_City', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' };
const clock = new Intl.DateTimeFormat('zh-CN', mx);
const stamp = new Intl.DateTimeFormat('zh-CN', { ...mx, month: '2-digit', day: '2-digit' });
function Clock() {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 10000);
    return () => clearInterval(timer);
  }, []);
  return <span className="clock">墨西哥城 <b>{clock.format(now)}</b></span>;
}

function Detail({ task, close }) {
  const dialog = useRef(null);
  useEffect(() => {
    const element = dialog.current;
    element.showModal();
    return () => element.close();
  }, []);
  return <dialog ref={dialog} aria-labelledby="detail" onClose={close}>
    <div className="row"><h2 id="detail">任务详情</h2>
      <button aria-label="关闭详情" onClick={() => dialog.current.close()}><Icon name="close" /></button>
    </div>
    <h3>{task.title}</h3>
    <dl>{[['任务编号', '#' + task.id], ['业务域', domains[task.domain]], ['当前状态', statuses[task.status]],
      ['更新时间（墨西哥城）', stamp.format(task.updated)]].map(([label, value]) =>
      <div key={label} className="row"><dt>{label}</dt><dd>{value}</dd></div>)}</dl>
  </dialog>;
}

function TaskList({ rows, domain }) {
  const [status, setStatus] = useState('');
  const [query, setQuery] = useState('');
  const [detail, setDetail] = useState(null);
  const scoped = selectTasks(rows, domain, '', '');
  const visible = selectTasks(scoped, '', status, query);
  const selected = scoped.find(row => row.id === detail);
  return <>
    <div className="metrics">
      {Object.entries(statuses).map(([key, label]) => <button key={key} className={'panel ' + key}
        aria-pressed={status === key} onClick={() => setStatus(status === key ? '' : key)}>
        <span><i />{label}</span><strong>{scoped.filter(row => row.status === key).length}</strong>
      </button>)}
    </div>
    <section className="panel tasks">
      <div className="toolbar row"><h2>任务中心 <small aria-live="polite">{visible.length} 条</small></h2>
        <div className="filters">
          <input type="search" name="query" aria-label="搜索任务名称或编号" placeholder="搜索任务名称或编号…"
            spellCheck={false} autoComplete="off" value={query} onChange={event => setQuery(event.target.value)} />
          <select name="status" aria-label="任务状态" value={status} onChange={event => setStatus(event.target.value)}>
            <option value="">全部状态</option>
            {Object.entries(statuses).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
          </select>
        </div>
      </div>
      {visible.length ? <div className="scroll" role="region" aria-label="任务列表" tabIndex={0}>
        <table><thead><tr><th>任务名称</th><th>业务域</th><th>状态</th><th>更新于 · 墨西哥城</th><th>详情</th></tr></thead>
          <tbody>{visible.map(task => <tr key={task.id}>
            <td><button className="task" onClick={() => setDetail(task.id)}><code>#{task.id}</code>{task.title}</button></td>
            <td>{domains[task.domain]}</td>
            <td><span className={'badge ' + task.status}><i />{statuses[task.status]}</span></td>
            <td>{stamp.format(task.updated)}</td>
            <td><button aria-label={'查看任务 ' + task.id} onClick={() => setDetail(task.id)}><Icon name="arrow" /></button></td>
          </tr>)}</tbody>
        </table>
      </div> : <div className="empty">{scoped.length ? <>没有匹配的任务。 <button onClick={() => {
        setQuery(''); setStatus('');
      }}>清除筛选</button></> : '最近 50 条任务中暂无相关记录。'}</div>}
    </section>
    {selected && <Detail task={selected} close={() => setDetail(null)} />}
  </>;
}

const creative = '/assets/creative/index.html#';
const operations = '/assets/operations/index.html#';
function Launchpad({user}) {
  const admin = user.role === 'admin';
  const sections = [
    ['studio','AI 创作工作台',creative,[['simple-batch','单图批量'],['batch','图片生成'],['video','视频生成'],['story','故事创作'],['mexico-beauty','墨西哥美妆站'],['voice-clone','语音处理'],['gallery','素材库与历史'],['public','共享画廊'],['profile','个人资料']]],
    ...(admin || user.logistics_read ? [['logistics','经营与头程物流',operations,[['home','经营驾驶舱'],['routes','路由数据'],['/#shipments','导入与暂停队列'],...(admin ? [['settings','计划与模型'],['/#system','物流商账号']] : [])]]] : []),
    ...(admin ? [
      ['commerce','电商运营',operations,[['mercado','ML 标题与上架'],['hs-code','HS 编码'],['mlm-watch','MLM 竞品盯盘']]],
      ['system','管理工具',creative,[['monitor','创作监控'],['settings','创作设置'],['api-workbench','API 工作台'],['/#users','账号与权限']]],
    ] : []),
  ];
  return <><div className="launchpad">{sections.map(([key,title,base,links])=>
    <section className="panel" key={key}><h2><Icon name={key}/>{title}</h2>
      <div>{links.map(([slug,label])=><a key={slug} href={slug.startsWith('/') ? slug : base+slug}>{label}<Icon name="arrow"/></a>)}</div>
    </section>)}</div><p className="pause-note">当前可使用历史素材、路由和本地分析。外部 AI、飞书同步和物流自动更新均未开启。</p></>;
}

export function Workspace({ user, load, onExit, demo = false }) {
  const pages = demo ? {overview:'任务总览', ...domains} : {overview:'工作台', studio:'AI 创作', ...(user.role==='admin'?{commerce:'电商运营'}:{}),tasks:'任务中心'};
  if (!demo && (user.role === 'admin' || user.logistics_read)) {
    pages.logistics = '物流驾驶舱';
    pages.shipments = '头程运单';
  }
  if (user.role === 'admin') {
    pages.users = '用户管理';
    pages.system = '系统配置';
  }
  const [route, setRoute] = useState(() => location.hash.slice(1));
  const external = demo ? {} : { studio:creative+'simple-batch',commerce:operations+'mercado',logistics:operations+'home' };
  const page = Object.hasOwn(pages, route) ? route : 'overview';
  const home = page === 'overview' && !demo;
  const [dark, setDark] = useState(() => {
    try { return localStorage.getItem('crossops.theme.v1') === 'dark'; } catch { return false; }
  });
  const [data, setData] = useState(null);
  const [error, setError] = useState('');
  const [revision, setRevision] = useState(0);
  const [exiting, setExiting] = useState(false);
  const system = page === 'system';
  const endpoint = { system: 'system/status', users: 'admin/users', shipments: 'logistics/shipments' }[page] || 'dashboard/jobs';
  const description = home ? '选择要进入的业务，使用当前账号直接打开。' : {
    system: '仅管理员可配置。保存凭据不会发起登录或抓取。',
    users: '普通账号默认无物流权限。变更权限或启停账号后，需要重新登录。',
    shipments: '点击运单号查看历史。原系统的“排队中”仅为快照，不会触发抓取。',
  }[page] || '我的任务 · 按更新时间取最近 50 条，再按业务域和状态筛选';
  useEffect(() => {
    const change = () => setRoute(location.hash.slice(1));
    window.addEventListener('hashchange', change);
    return () => window.removeEventListener('hashchange', change);
  }, []);
  useEffect(() => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
    document.querySelector('meta[name="theme-color"]').content = dark ? '#0b1120' : '#f5f7fb';
    try { localStorage.setItem('crossops.theme.v1', dark ? 'dark' : 'light'); } catch { /* optional preference */ }
  }, [dark]);
  useEffect(() => {
    if (home) return;
    let active = true;
    setError('');
    setData(null);
    load(endpoint).then(value => {
      if (active) setData({ endpoint, revision, value });
    }).catch(err => {
      if (!active) return;
      if (err.cause === 401) onExit();
      else setError('读取失败，请刷新重试。');
    });
    return () => { active = false; };
  }, [endpoint, revision, load, onExit, home]);
  async function logout() {
    setExiting(true);
    try { await load('auth/logout', {}); onExit(); }
    catch { setExiting(false); setError('退出失败，请重新退出。'); }
  }
  const ready = data?.endpoint === endpoint && data.revision === revision;
  return <div className="shell">
    <a className="skip" href="#content" onClick={event => {
      event.preventDefault(); document.getElementById('content').focus();
    }}>跳到主要内容</a>
    <aside><Brand />
      <nav aria-label="业务导航">{Object.entries(pages).map(([key, label]) =>
        <a key={key} href={external[key] || '#' + key} aria-current={key === page ? 'page' : undefined}>
          <Icon name={key==='tasks' ? 'refresh' : key} />{label}
        </a>)}</nav>
      <div className="account"><span>{user.username}</span>
        {demo ? <small>演示数据</small> : <button disabled={exiting} onClick={logout}>{exiting ? '退出中…' : '退出'}</button>}
      </div>
    </aside>
    <div className="body">
      <header className="row"><span>运营工作台　/　<b>{pages[page]}</b></span>
        <div className="row"><Clock />
          <button aria-label={dark ? '使用浅色主题' : '使用深色主题'} onClick={() => setDark(!dark)}>
            <Icon name={dark ? 'sun' : 'moon'} />
          </button>
        </div>
      </header>
      <main id="content" tabIndex={-1}>
        <div className="row heading"><div><h1>{pages[page]}</h1>
          <p>{description}</p>
        </div>{!demo && !home && <button className="primary" onClick={() => setRevision(n => n + 1)} disabled={!ready && !error}>
          <Icon name="refresh" />刷新</button>}</div>
        {home ? <Launchpad user={user}/> : error ? <p role="alert">{error}</p> : !ready ? <p role="status">正在读取…</p> : system ?
          <><CarrierSettings key={revision} initial={data.value} load={load} onExit={onExit} />
            <section className="panel setting"><h2>AI 网关</h2><p>{data.value.aiConfigured ? '已配置地址与并发上限，尚未检查连通性。' : '未配置网关。'}</p></section></> :
          page === 'users' ? <Accounts rows={data.value} load={load} onExit={onExit} refresh={() => setRevision(n => n + 1)} /> :
          page === 'shipments' ? <Shipments rows={data.value} load={load} onExit={onExit} admin={user.role === 'admin'} /> :
          <TaskList key={page} rows={data.value} domain={page === 'overview' || page === 'tasks' ? '' : page} />}
      </main>
    </div>
  </div>;
}
