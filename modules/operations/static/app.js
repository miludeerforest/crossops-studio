const $ = (selector) => document.querySelector(selector);
let initialView = 'home';
try {
  const savedView = location.hash.slice(1) || sessionStorage.getItem('first-leg-logistics.view');
  initialView = ['routes', 'settings', 'hs-code', 'mercado', 'mlm-watch'].includes(savedView) ? savedView : 'home';
} catch {
  // Ignore restricted storage environments and use the default home page.
}
const state = {
  rows: [],
  selected: new Set(),
  carriers: [],
  carrierCredentials: [],
  modelSettings: {
    model_url: '',
    model_name: '',
    api_key_configured: false,
    models: [],
  },
  users: [],
  username: '',
  role: 'user',
  waybillQuery: '',
  productQuery: '',
  statusFilter: 'all',
  routeStatusFilter: 'all',
  carrierFilter: 'all',
  routeDateFrom: '',
  routeDateTo: '',
  page: 1,
  mercado: {
    result: null,
    copyText: '',
  },
  mlmWatch: {
    result: null,
    copyText: '',
    files: [],
    pastedFiles: [],
    tasks: [],
    selectedTaskId: '',
    taskPollTimer: null,
    taskPolling: false,
  },
  pageSize: 20,
  jobs: [],
  view: initialView,
  dashboard: null,
  dashboardPeriod: 'weekly',
  waybillQueries: [],
  pollTimer: null,
  polling: false,
  mexicoClockTimer: null,
  routeHistoryRequests: new Map(),
  hsCode: {
    input: null,
    analysis: null,
    candidates: [],
    instances: [],
    detail: null,
    declaration: null,
  },
};

let pendingApiRequests = 0;
let requestBatchFailed = false;

function renderRequestFeedback() {
  const node = $('#requestFeedback');
  if (!node) return;
  node.textContent = pendingApiRequests ? `正在处理 ${pendingApiRequests} 个请求…` : requestBatchFailed ? '部分请求失败，请查看错误提示' : '当前请求已结束';
  node.classList.toggle('request-pending', pendingApiRequests > 0);
}

async function api(url, options = {}) {
  if (!pendingApiRequests) requestBatchFailed = false;
  pendingApiRequests += 1;
  renderRequestFeedback();
  try {
    const routes = {'/api/me':'auth/me','/api/logout':'auth/logout','/api/users':'admin/users'};
    const path = routes[url] || (url.endsWith('/route-history') ? 'logistics/' + url.slice(5) : url.startsWith('/api/v2/') ? url.slice(8) : 'ops' + url);
    const response = await fetch('/api/v2/' + path, {credentials:'same-origin', ...options, headers:{...options.headers,'X-CrossOps':'1'}});
    const type = response.headers.get('content-type') || '';
    const data = type.includes('json') ? await response.json() : null;
    if (!response.ok) {
      if (response.status === 401) location.replace('/');
      const error = new Error(data?.error || `请求失败 (${response.status})`);
      error.status = response.status;
      error.code = data?.code || '';
      throw error;
    }
    return data ?? response;
  } catch (error) {
    requestBatchFailed = true;
    throw error;
  } finally {
    pendingApiRequests -= 1;
    renderRequestFeedback();
  }
}

function json(method, body) {
  return { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
}

function escapeHtml(value = '') {
  return String(value).replace(/[&<>'"]/g, character => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', "'": '&#39;', '"': '&quot;',
  }[character]));
}

const shanghaiDateTimeFormatter = new Intl.DateTimeFormat('en-CA', {
  timeZone: 'Asia/Shanghai',
  year: 'numeric',
  month: '2-digit',
  day: '2-digit',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
  hourCycle: 'h23',
});

function formatDisplayDateTime(value) {
  const raw = String(value ?? '').trim();
  if (!raw) return '—';
  let normalized = raw.replace(' ', 'T');
  normalized = normalized.replace(/\.(\d{3})\d+/, '.$1');
  normalized = normalized.replace(/([+-]\d{2})$/, '$1:00');
  if (/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{3})?$/.test(normalized)) normalized += 'Z';
  const date = new Date(normalized);
  if (Number.isNaN(date.getTime())) return raw;
  const parts = Object.fromEntries(shanghaiDateTimeFormatter.formatToParts(date).filter(part => part.type !== 'literal').map(part => [part.type, part.value]));
  return `${parts.year}-${parts.month}-${parts.day} ${parts.hour}:${parts.minute}:${parts.second}`;
}

function productImageUrl(row) {
  const raw = String(row.product_image_url || '').trim();
  if (!/^https?:\/\//i.test(raw)) return '';
  return raw.replace(/^http:\/\//i, 'https://');
}

function productImageCell(row) {
  const url = productImageUrl(row);
  if (!url) return '<span class="image-placeholder" aria-label="暂无商品图片">—</span>';
  const name = String(row.product_name || '商品图片').trim();
  const sku = String(row.product_sku || '').trim();
  return `<a class="product-image-link" href="${escapeHtml(url)}" target="_blank" rel="noopener noreferrer" title="在新窗口打开原图" data-preview-url="${escapeHtml(url)}" data-product-name="${escapeHtml(name)}" data-sku="${escapeHtml(sku)}"><img class="product-image" src="${escapeHtml(url)}" alt="${escapeHtml(name)}" loading="lazy" referrerpolicy="no-referrer"></a>`;
}

function initImageHoverPreview() {
  const preview = $('#imageHoverPreview');
  const previewImg = $('#hoverPreviewImg');
  const previewName = $('#hoverPreviewName');
  const previewSku = $('#hoverPreviewSku');
  if (!preview || !previewImg) return;

  let activeLink = null;

  function showPreview(link) {
    activeLink = link;
    const url = link.dataset.previewUrl || link.href;
    const name = link.dataset.productName || '';
    const sku = link.dataset.sku || '';

    if (!url) return;

    previewImg.src = url;
    if (previewName) previewName.textContent = name;
    if (previewSku) {
      previewSku.textContent = sku ? `SKU: ${sku}` : '';
      previewSku.style.display = sku ? 'inline-block' : 'none';
    }

    updatePosition(link);
    preview.classList.add('visible');
  }

  function hidePreview() {
    activeLink = null;
    preview.classList.remove('visible');
  }

  function updatePosition(link) {
    if (!link) return;
    const rect = link.getBoundingClientRect();
    const previewWidth = 220;
    const previewHeight = 250;
    const gap = 12;

    let left = rect.right + gap;
    if (left + previewWidth > window.innerWidth - 16) {
      left = rect.left - previewWidth - gap;
    }
    if (left < 10) left = 10;

    let top = rect.top + (rect.height / 2) - (previewHeight / 2);
    if (top < 10) {
      top = 10;
    } else if (top + previewHeight > window.innerHeight - 10) {
      top = window.innerHeight - previewHeight - 10;
    }

    preview.style.left = `${Math.round(left)}px`;
    preview.style.top = `${Math.round(top)}px`;
  }

  document.addEventListener('mouseover', event => {
    const link = event.target.closest('.product-image-link');
    if (link) {
      showPreview(link);
    }
  });

  document.addEventListener('mouseout', event => {
    const link = event.target.closest('.product-image-link');
    if (link && activeLink === link) {
      const related = event.relatedTarget;
      if (link.contains(related)) return;
      hidePreview();
    }
  });

  window.addEventListener('scroll', () => {
    if (activeLink) updatePosition(activeLink);
  }, { passive: true });
}

function normalizeRouteText(value) {
  const entities = { nbsp: ' ', amp: '&', lt: '<', gt: '>', quot: '"', apos: "'" };
  return String(value ?? '')
    .replace(/&(#x[\da-f]+|#\d+|nbsp|amp|lt|gt|quot|apos);/gi, (entity, code) => {
      if (!code.startsWith('#')) return entities[code.toLowerCase()];
      const point = code[1].toLowerCase() === 'x' ? parseInt(code.slice(2), 16) : Number(code.slice(1));
      return point > 0 && point <= 0x10ffff && !(point >= 0xd800 && point <= 0xdfff)
        ? String.fromCodePoint(point) : entity;
    })
    .replace(/<(script|style)\b[^>]*>[\s\S]*?<\/\1\s*>/gi, '')
    .replace(/<\/?(?:br|p|div|li|ul|ol|tr|td|h[1-6])\b[^>]*>/gi, ' ')
    .replace(/<\/?(?:span|b|strong|i|em|u|a|font|small)\b[^>]*>/gi, '')
    .replace(/[\u200b\ufeff]/g, '')
    .replace(/\s+/g, ' ')
    .trim();
}

function latestRoute(row) {
  const info = normalizeRouteText(row.route_info);
  const empty = '等待更新路由信息';
  if (!info) return empty;
  const match = String(row.route_time || '').trim().match(/^(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})(?!\d)/);
  if (!match) return info;
  const year = Number(match[1]), month = Number(match[2]), day = Number(match[3]);
  const date = new Date(Date.UTC(year, month - 1, day));
  if (date.getUTCFullYear() !== year || date.getUTCMonth() !== month - 1 || date.getUTCDate() !== day) return info;

  // Only remove a complete leading date matching the event, never a date in the body.
  const prefix = info.match(/^(?:(\d{4})[-/.年])?(\d{1,2})[-/.月](\d{1,2})(?:日)?(?!\d)/);
  const duplicate = prefix && (!prefix[1] || Number(prefix[1]) === year)
    && Number(prefix[2]) === month && Number(prefix[3]) === day;
  const detail = duplicate ? info.slice(prefix[0].length).replace(/^[\s,，:：;；|｜·-]+/, '') : info;
  return detail ? `${month}.${day} ${detail}` : empty;
}


function showRouteHistoryState(message, error = false) {
  const node = $('#routeHistoryState');
  node.textContent = message;
  node.className = `route-history-state${error ? ' error' : ''}`;
}

function renderRouteHistory(data) {
  const events = Array.isArray(data?.route_history) ? data.route_history : [];
  const list = $('#routeHistoryList');
  list.innerHTML = '';
  if (!events.length) {
    showRouteHistoryState('暂未读取到完整路由信息');
    return;
  }
  $('#routeHistoryState').className = 'route-history-state hidden';
  list.innerHTML = events.map(event => `<li class="route-event"><time>${escapeHtml(normalizeRouteText(event.time) || '时间未知')}</time><p>${escapeHtml(normalizeRouteText(event.info) || '暂无路由描述')}</p></li>`).join('');
}

async function openRouteHistory(id) {
  const row = state.rows.find(item => item.id === id);
  const modal = $('#routeHistoryModal');
  if (!row || !modal) return;
  modal.dataset.shipmentId = String(id);
  const inbound = String(row.inbound_number || '').trim();
  $('#routeHistoryMeta').textContent = [row.waybill, inbound ? `入仓号 ${inbound}` : '', '最新记录在上'].filter(Boolean).join(' · ');
  $('#routeHistoryList').innerHTML = '';
  showRouteHistoryState('正在读取完整路由信息…');
  if (!modal.open) modal.showModal();
  const request = state.routeHistoryRequests.get(id) || api(`/api/shipments/${encodeURIComponent(id)}/route-history`);
  state.routeHistoryRequests.set(id, request);
  try {
    const data = await request;
    const events = Array.isArray(data?.route_history) ? data.route_history : [];
    if (modal.open && modal.dataset.shipmentId === String(id)) renderRouteHistory({ route_history: events });
  } catch (error) {
    if (modal.open && modal.dataset.shipmentId === String(id)) showRouteHistoryState(error.message, true);
  } finally {
    if (state.routeHistoryRequests.get(id) === request) state.routeHistoryRequests.delete(id);
  }
}

const ROUTE_STATUS_LABELS = {
  all: '全部路由状态',
  pending: '待更新',
  pickup: '待提柜',
  departed: '已起运',
  to_book: '待约仓',
  booked: '约仓',
  counting: '待清点',
  port: '到港',
  warehouse: '已到仓',
  signed: '已签收',
  other: '其他',
};

function routeStatus(row) {
  const text = String(row.route_info || '').trim().replace(/\s+/g, '');
  if (!text || /等待更新路由信息|暂无路由|未获取/.test(text)) return 'pending';
  if (/签收|妥投|已收货/.test(text)) return 'signed';
  if (/等待拆柜清点|等待清点|待清点|拆柜清点/.test(text)) return 'counting';
  if (/待约仓|等待约仓/.test(text)) return 'to_book';
  if (/清点上架/.test(text)) {
    return /可以预约|可预约|约仓时间|已约仓|已预约|约仓成功|已安排仓位/.test(text) ? 'booked' : 'to_book';
  }
  if (/等待提柜|待提柜|提柜/.test(text)) return 'pickup';
  if (/起运|开船|离港|已发运|运输中/.test(text)) return 'departed';
  if (/到港|港口/.test(text)) return 'port';
  if (/到仓|入仓|海外仓|入仓|仓库/.test(text)) return 'warehouse';
  return 'other';
}

function routeDate(row) {
  const routeTime = String(row.route_time || '');
  const routeInfo = String(row.route_info || '');
  const fullDate = routeTime.match(/^(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})/)
    || routeInfo.match(/^\s*(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})/);
  if (fullDate) {
    return `${fullDate[1]}-${String(fullDate[2]).padStart(2, '0')}-${String(fullDate[3]).padStart(2, '0')}`;
  }
  const shortDate = routeInfo.match(/^\s*(\d{1,2})\s*(?:[./-]|月)\s*(\d{1,2})\s*日?/);
  if (!shortDate) return '';
  const year = routeTime.match(/^(\d{4})/)?.[1]
    || String(row.updated_at || '').match(/^(\d{4})/)?.[1]
    || String(new Date().getFullYear());
  return `${year}-${String(shortDate[1]).padStart(2, '0')}-${String(shortDate[2]).padStart(2, '0')}`;
}

function syncRouteDateBounds() {
  $('#routeDateFrom').value = state.routeDateFrom;
  $('#routeDateTo').value = state.routeDateTo;
  const from = state.routeDateFrom, to = state.routeDateTo;
  $('#routeDateText').textContent = from && to ? (from === to ? from : `${from} 至 ${to}`) : '选择日期 / 时间段';
}

function initRouteCalendar() {
  const calendar = $('#routeCalendar'), trigger = $('#routeDateButton'), grid = $('#routeCalendarDays');
  const yearSelect = $('#routeCalendarYear'), monthSelect = $('#routeCalendarMonth');
  let month = '', start = '', hover = '';
  const dateKey = date => date.toISOString().slice(0, 10);
  const dateAt = key => new Date(`${key}T00:00:00Z`);
  const today = () => recentRouteRange(1)[0];
  const close = () => { calendar.hidePopover(); trigger.focus({ preventScroll: true }); };
  const apply = (from, to) => {
    state.routeDateFrom = from; state.routeDateTo = to;
    syncRouteDateBounds(); resetPageAndRender(); close();
  };
  const paint = () => {
    const [from, to] = start ? [start, hover || start].sort() : [state.routeDateFrom, state.routeDateTo];
    grid.querySelectorAll('[data-calendar-date]').forEach(button => {
      const day = button.dataset.calendarDate;
      const selected = day === from || day === to;
      button.classList.toggle('range-end', selected);
      button.classList.toggle('in-range', Boolean(from && to && day >= from && day <= to));
      button.setAttribute('aria-pressed', String(selected));
    });
    $('#routeCalendarHint').textContent = start ? `${start} 起 · 再选结束日期` : '选择开始日期 · 同日点两次选单日';
  };
  const renderMonth = () => {
    const first = dateAt(`${month}-01`), year = first.getUTCFullYear(), index = first.getUTCMonth();
    yearSelect.replaceChildren();
    for (let value = Math.min(2000, year); value <= Math.max(dateAt(today()).getUTCFullYear() + 5, year); value++) yearSelect.add(new Option(`${value}年`, String(value)));
    yearSelect.value = String(year); monthSelect.value = String(index);
    const offset = (first.getUTCDay() + 6) % 7;
    grid.innerHTML = Array.from({ length: 42 }, (_, i) => {
      const day = new Date(Date.UTC(year, index, 1 - offset + i)), key = dateKey(day);
      return `<button type="button" class="calendar-day${day.getUTCMonth() !== index ? ' outside-month' : ''}" data-calendar-date="${key}" aria-label="${key}"${key === today() ? ' aria-current="date"' : ''}>${day.getUTCDate()}</button>`;
    }).join('');
    paint();
  };
  const moveMonth = delta => {
    const date = dateAt(`${month}-01`);
    date.setUTCMonth(date.getUTCMonth() + delta); month = dateKey(date).slice(0, 7); hover = ''; renderMonth();
  };
  for (let index = 0; index < 12; index++) monthSelect.add(new Option(`${index + 1}月`, String(index)));
  trigger.addEventListener('click', () => {
    if (calendar.matches(':popover-open')) { close(); return; }
    start = ''; hover = ''; month = (state.routeDateFrom || today()).slice(0, 7);
    renderMonth(); calendar.showPopover(); trigger.setAttribute('aria-expanded', 'true');
    const anchor = trigger.getBoundingClientRect(), box = calendar.getBoundingClientRect();
    calendar.style.left = `${Math.max(12, Math.min(anchor.left, innerWidth - box.width - 12))}px`;
    calendar.style.top = `${Math.max(12, Math.min(anchor.bottom + 6, innerHeight - box.height - 12))}px`;
    const focusDay = state.routeDateFrom || today();
    grid.querySelector(`[data-calendar-date="${focusDay}"]`)?.focus({ preventScroll: true });
  });
  calendar.addEventListener('toggle', event => trigger.setAttribute('aria-expanded', String(event.newState === 'open')));
  $('#routeCalendarPrev').addEventListener('click', () => moveMonth(-1));
  $('#routeCalendarNext').addEventListener('click', () => moveMonth(1));
  const chooseMonth = () => { month = `${yearSelect.value}-${String(Number(monthSelect.value) + 1).padStart(2, '0')}`; hover = ''; renderMonth(); };
  yearSelect.addEventListener('change', chooseMonth); monthSelect.addEventListener('change', chooseMonth);
  $('#routeCalendarToday').addEventListener('click', () => { month = today().slice(0, 7); hover = ''; renderMonth(); });
  $('#routeCalendarClear').addEventListener('click', () => apply('', ''));
  $('#routeCalendarClose').addEventListener('click', close);
  grid.addEventListener('click', event => {
    const key = event.target.closest('[data-calendar-date]')?.dataset.calendarDate;
    if (!key) return;
    if (start) { const range = [start, key].sort(); apply(...range); return; }
    start = key; hover = ''; paint();
  });
  const preview = event => {
    if (!start) return;
    hover = event.target.closest('[data-calendar-date]')?.dataset.calendarDate || ''; paint();
  };
  grid.addEventListener('pointerover', preview); grid.addEventListener('focusin', preview);
  grid.addEventListener('pointerleave', () => { hover = ''; paint(); });
  grid.addEventListener('keydown', event => {
    const key = event.target.closest('[data-calendar-date]')?.dataset.calendarDate;
    const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 }[event.key];
    if (!key || !step) return;
    event.preventDefault();
    const date = dateAt(key); date.setUTCDate(date.getUTCDate() + step);
    const next = dateKey(date);
    if (!grid.querySelector(`[data-calendar-date="${next}"]`)) { month = next.slice(0, 7); renderMonth(); }
    grid.querySelector(`[data-calendar-date="${next}"]`).focus({ preventScroll: true });
  });
  window.addEventListener('resize', () => { if (calendar.matches(':popover-open')) close(); });
  syncRouteDateBounds();
}

const CHART_COLORS = ['#2563eb', '#14b8a6', '#f59e0b', '#f97316', '#8b5cf6', '#ec4899', '#64748b', '#0ea5e9'];

function formatDashboardNumber(value) {
  return Number(value || 0).toLocaleString('zh-CN');
}

function mexicoClockText() {
  const date = new Date(Date.now() - 6 * 60 * 60 * 1000);
  return date.toISOString().replace('T', ' ').slice(0, 19);
}

function startMexicoClock() {
  clearInterval(state.mexicoClockTimer);
  const update = () => { $('#mexicoTime').textContent = mexicoClockText(); };
  update();
  state.mexicoClockTimer = setInterval(update, 1000);
}

function chartEmpty(message = '当前周期暂无数据') {
  return `<div class="chart-empty">${escapeHtml(message)}</div>`;
}

function renderTrendChart(points) {
  if (!points.length || !points.some(point => point.value > 0)) return chartEmpty();
  const width = 720, height = 240, left = 42, right = 24, top = 20, bottom = 36;
  const max = Math.max(...points.map(point => point.value), 1);
  const x = index => left + (points.length === 1 ? (width - left - right) / 2 : index * (width - left - right) / (points.length - 1));
  const y = value => height - bottom - value * (height - top - bottom) / max;

  const pts = points.map((p, i) => ({ x: x(i), y: y(p.value), value: p.value, date: p.date }));

  let curvePath = '';
  if (pts.length === 1) {
    curvePath = `M ${pts[0].x - 10},${pts[0].y} L ${pts[0].x + 10},${pts[0].y}`;
  } else {
    curvePath = `M ${pts[0].x.toFixed(1)},${pts[0].y.toFixed(1)}`;
    for (let i = 0; i < pts.length - 1; i++) {
      const p0 = pts[i === 0 ? 0 : i - 1];
      const p1 = pts[i];
      const p2 = pts[i + 1];
      const p3 = pts[i + 2] || p2;

      const cp1x = p1.x + (p2.x - p0.x) / 5.5;
      const cp1y = p1.y + (p2.y - p0.y) / 5.5;
      const cp2x = p2.x - (p3.x - p1.x) / 5.5;
      const cp2y = p2.y - (p3.y - p1.y) / 5.5;

      curvePath += ` C ${cp1x.toFixed(1)},${cp1y.toFixed(1)} ${cp2x.toFixed(1)},${cp2y.toFixed(1)} ${p2.x.toFixed(1)},${p2.y.toFixed(1)}`;
    }
  }

  const areaPath = pts.length === 1
    ? ''
    : `${curvePath} L ${pts[pts.length - 1].x.toFixed(1)},${height - bottom} L ${pts[0].x.toFixed(1)},${height - bottom} Z`;

  const grid = [0, 0.5, 1].map(ratio => {
    const lineY = Math.round(y(max * ratio));
    return `<line x1="${left}" x2="${width - right}" y1="${lineY}" y2="${lineY}" class="chart-grid-line"></line>`;
  }).join('');

  const step = Math.max(1, Math.ceil(points.length / 7));
  const labels = pts.map((p, i) => (i % step === 0 || i === pts.length - 1)
    ? `<text x="${p.x.toFixed(1)}" y="${height - 10}" class="chart-axis-label" text-anchor="middle">${escapeHtml(p.date)}</text>`
    : '').join('');

  const dots = pts.map(p => `
    <circle cx="${p.x.toFixed(1)}" cy="${p.y.toFixed(1)}" r="4.5" class="chart-point" tabindex="0" data-date="${escapeHtml(p.date)}" data-value="${p.value}" aria-label="${escapeHtml(p.date)}：${p.value}票">
      <title>${escapeHtml(p.date)}：${p.value} 票</title>
    </circle>
  `).join('');

  return `<svg class="chart-svg" viewBox="0 0 ${width} ${height}" shape-rendering="geometricPrecision" aria-hidden="true">
    <defs>
      <linearGradient id="trendFill" x1="0" x2="0" y1="0" y2="1">
        <stop offset="0%" stop-color="#2563eb" stop-opacity="0.25"></stop>
        <stop offset="85%" stop-color="#2563eb" stop-opacity="0.02"></stop>
        <stop offset="100%" stop-color="#2563eb" stop-opacity="0"></stop>
      </linearGradient>
      <filter id="lineGlow" x="-10%" y="-10%" width="120%" height="120%">
        <feDropShadow dx="0" dy="3" stdDeviation="3" flood-color="#2563eb" flood-opacity="0.28" />
      </filter>
    </defs>
    ${grid}
    ${areaPath ? `<path d="${areaPath}" class="chart-area-fill"></path>` : ''}
    <path d="${curvePath}" class="chart-line" filter="url(#lineGlow)"></path>
    ${dots}
    ${labels}
  </svg>`;
}

function initTrendChartTooltip() {
  const chart = $('#trendChart');
  const points = chart?.querySelectorAll('.chart-point');
  if (!chart || !points?.length) return;

  const tooltip = document.createElement('div');
  tooltip.className = 'trend-tooltip';
  tooltip.setAttribute('role', 'status');
  tooltip.setAttribute('aria-hidden', 'true');
  chart.appendChild(tooltip);

  const hide = () => {
    tooltip.classList.remove('visible');
    tooltip.setAttribute('aria-hidden', 'true');
  };

  const position = point => {
    const chartRect = chart.getBoundingClientRect();
    const pointRect = point.getBoundingClientRect();
    const gap = 10;
    const padding = 8;
    const above = pointRect.top - chartRect.top - tooltip.offsetHeight - gap;
    const below = pointRect.bottom - chartRect.top + gap;
    const top = above >= padding ? above : below;
    const left = Math.min(
      Math.max(
        pointRect.left - chartRect.left + pointRect.width / 2 - tooltip.offsetWidth / 2,
        padding,
      ),
      Math.max(padding, chartRect.width - tooltip.offsetWidth - padding),
    );
    tooltip.style.left = `${left}px`;
    tooltip.style.top = `${top}px`;
  };

  const show = point => {
    const date = point.dataset.date || '';
    const value = point.dataset.value || '0';
    tooltip.innerHTML = `<strong>${escapeHtml(date)}</strong><span>${escapeHtml(value)} 票</span>`;
    tooltip.classList.add('visible');
    tooltip.setAttribute('aria-hidden', 'false');
    position(point);
  };

  points.forEach(point => {
    point.addEventListener('pointerenter', () => show(point));
    point.addEventListener('pointermove', () => position(point));
    point.addEventListener('pointerleave', hide);
    point.addEventListener('focus', () => show(point));
    point.addEventListener('blur', hide);
  });
}

function renderCarrierChart(items) {
  const total = items.reduce((sum, item) => sum + Number(item.value || 0), 0);
  if (!total) return chartEmpty();
  const radius = 48, circumference = 2 * Math.PI * radius;
  let offset = 0;
  const segments = items.map((item, index) => {
    const length = circumference * item.value / total;
    const segment = `<circle cx="70" cy="70" r="${radius}" stroke="${CHART_COLORS[index % CHART_COLORS.length]}" stroke-dasharray="${length} ${circumference - length}" stroke-dashoffset="${-offset}" class="donut-segment"></circle>`;
    offset += length;
    return segment;
  }).join('');
  const legend = items.map((item, index) => `<li><i style="background:${CHART_COLORS[index % CHART_COLORS.length]}"></i><span>${escapeHtml(item.label)}</span><b>${item.value}</b></li>`).join('');
  return `<div class="donut-chart"><svg viewBox="0 0 140 140" aria-hidden="true"><circle cx="70" cy="70" r="${radius}" class="donut-base"></circle><g transform="rotate(-90 70 70)">${segments}</g><text x="70" y="67" text-anchor="middle" class="donut-total">${total}</text><text x="70" y="83" text-anchor="middle" class="donut-caption">运单</text></svg><ul class="chart-legend">${legend}</ul></div>`;
}

function renderMetricBars(items, emptyMessage = '当前周期暂无数据') {
  if (!items.length) return chartEmpty(emptyMessage);
  const max = Math.max(...items.map(item => Number(item.value || 0)), 1);
  return `<div class="metric-bars">${items.map((item, index) => `<div class="metric-bar-row"><span title="${escapeHtml(item.label)}">${escapeHtml(item.label)}</span><div><i style="width:${Math.max(4, Number(item.value || 0) * 100 / max)}%;background:${CHART_COLORS[index % CHART_COLORS.length]}"></i></div><b>${item.value}</b></div>`).join('')}</div>`;
}

function renderProductBars(items) {
  if (!items.length) return chartEmpty('当前周期暂无品名数据');
  return renderMetricBars(items);
}

function renderDashboard(snapshot) {
  state.dashboard = snapshot;
  startMexicoClock();
  const rates = snapshot.exchange_rates || {};
  $('#usdRate').textContent = Number(rates.usd_mxn || 0) > 0 ? (1 / Number(rates.usd_mxn)).toFixed(2) : '--';
  $('#cnyRate').textContent = Number(rates.cny_mxn || 0) > 0 ? (1 / Number(rates.cny_mxn)).toFixed(2) : '--';
  $('#rateUpdatedAt').textContent = rates.rate_updated_at ? `更新时间：${formatDisplayDateTime(rates.rate_updated_at)}` : '等待更新';
  const period = (snapshot.periods || []).find(item => item.key === state.dashboardPeriod) || snapshot.periods?.[0];
  if (!period) {
    $('#dashboardRange').textContent = '暂无可分析的路由数据';
    $('#trendChart').innerHTML = chartEmpty();
    $('#carrierChart').innerHTML = chartEmpty();
    $('#routeStatusChart').innerHTML = chartEmpty();
    $('#productChart').innerHTML = chartEmpty();
    return;
  }
  state.dashboardPeriod = period.key;
  document.querySelectorAll('.period-tab').forEach(button => button.classList.toggle('active', button.dataset.period === period.key));
  $('#dashboardRange').textContent = `${period.label} · ${period.start_date} 至 ${period.end_date} · 共 ${formatDashboardNumber(period.total)} 票`;
  $('#dashboardTotal').textContent = formatDashboardNumber(period.total);
  $('#dashboardUpdated').textContent = formatDashboardNumber(period.updated);
  $('#dashboardPending').textContent = formatDashboardNumber(period.pending);
  $('#dashboardFailed').textContent = formatDashboardNumber(period.failed);
  $('#trendRange').textContent = `${period.start_date} — ${period.end_date}`;
  $('#trendChart').innerHTML = renderTrendChart(period.daily_counts || []);
  initTrendChartTooltip();
  $('#carrierChart').innerHTML = renderCarrierChart(period.carrier_counts || []);
  $('#routeStatusChart').innerHTML = renderMetricBars(period.route_status_counts || []);
  $('#productChart').innerHTML = renderProductBars(period.top_products || []);
  $('#aiSummary').textContent = snapshot.ai_summary || '等待每日智能分析任务完成。';
  $('#aiUpdatedAt').textContent = snapshot.ai_generated_at ? `生成时间：${formatDisplayDateTime(snapshot.ai_generated_at)}` : '';
}

async function loadDashboard() {
  const snapshot = await api('/api/dashboard');
  renderDashboard(snapshot);
}

function switchPage(page, { refreshDashboard = true } = {}) {
  const allowedPages = state.role === 'admin' ? ['routes','settings','hs-code','mercado','mlm-watch'] : ['routes'];
  const nextPage = allowedPages.includes(page) ? page : 'home';
  state.view = nextPage;
  try {
    sessionStorage.setItem('first-leg-logistics.view', nextPage);
  } catch {
    // Ignore restricted storage environments.
  }
  const isHome = nextPage === 'home';
  const isRoutes = nextPage === 'routes';
  const isSettings = nextPage === 'settings';
  const isHsCode = nextPage === 'hs-code';
  const isMercado = nextPage === 'mercado';
  $('#dashboardPage').classList.toggle('hidden', !isHome);
  $('#routesPage').classList.toggle('hidden', !isRoutes);
  $('#settingsPage').classList.toggle('hidden', !isSettings);
  $('#hsCodePage').classList.toggle('hidden', !isHsCode);
  $('#mercadoPage').classList.toggle('hidden', !isMercado);
  $('#mlmWatchPage').classList.toggle('hidden', nextPage !== 'mlm-watch');
  $('#pageTitle').textContent = isHome ? '首页' : isRoutes ? '路由数据' : isSettings ? '系统设置' : isHsCode ? 'HS 编码' : isMercado ? 'ML 标题实验室' : 'MLM 盯盘';
  $('#pageEyebrow').textContent = isHome ? 'LOGISTICS BI OVERVIEW' : isRoutes ? 'ROUTE DATA CENTER' : isSettings ? 'SYSTEM SETTINGS' : isHsCode ? 'CUSTOMS CLASSIFICATION' : isMercado ? 'MERCADO LIBRE TITLE LAB' : 'MLM COMPETITOR WATCH';
  document.querySelectorAll('[data-page]').forEach(button => button.classList.toggle('active', button.dataset.page === nextPage));
  if (isHome && refreshDashboard) loadDashboard().catch(error => toast(error.message, true));
  if (nextPage === 'mlm-watch') loadMlmWatchTasks().catch(error => toast(error.message, true));
  if (innerWidth <= 760) $('.sidebar').classList.remove('open');
}


$('#routeStatusFilter').innerHTML = Object.entries(ROUTE_STATUS_LABELS)
  .map(([value, label]) => `<option value="${value}">${label}</option>`)
  .join('');

function showLogin() {
  document.dispatchEvent(new Event('sensitive:clear'));
  $('#loginView').classList.remove('hidden');
  $('#appView').classList.add('hidden');
  stopQueuePolling();
  stopMlmWatchTaskPolling();
  clearInterval(state.mexicoClockTimer);
  state.mexicoClockTimer = null;
}

function finishAuthBoot() {
  $('#authLoading').classList.add('hidden');
  document.body.classList.remove('auth-pending');
}

function showApp() {
  $('#loginView').classList.add('hidden');
  $('#appView').classList.remove('hidden');
}

function setCurrentUser(username, role = 'user') {
  if (state.username !== (username || '')) {
    settingsLoadSequence += 1;
    stopMlmWatchTaskPolling();
    clearTimeout(state.mlmWatch.expiryTimer);
    state.mlmWatch.tasks = [];
    clearMlmWatchResult();
    document.querySelectorAll('#settingsPage input').forEach(input => { input.value = ''; });
    document.querySelectorAll('#settingsPage, #settingsPage .settings-card').forEach(section => { delete section.dataset.draftOwner; });
    document.dispatchEvent(new Event('sensitive:clear'));
  }
  state.username = username || '';
  state.role = role === 'admin' ? 'admin' : 'user';
  $('#currentUsername').textContent = state.username || '用户';
  document.body.classList.toggle('is-admin', state.role === 'admin');
  const settingsButton = $('#settingsNav');
  settingsButton.classList.toggle('hidden', state.role !== 'admin');
  settingsButton.disabled = state.role !== 'admin';
  settingsButton.setAttribute('aria-hidden', state.role === 'admin' ? 'false' : 'true');
  if (state.role !== 'admin' && state.view === 'settings') switchPage('home', { refreshDashboard: false });
}

function busy(text, visible = true) {
  $('#busyText').textContent = text;
  $('#busy').classList.toggle('hidden', !visible);
}

let toastTimer;
function toast(message, error = false) {
  const node = $('#toast');
  if (!node) return;
  const icon = error ? '✕' : '✓';
  node.innerHTML = `<span class="toast-icon">${icon}</span><span class="toast-text">${escapeHtml(message)}</span>`;
  node.className = `toast show${error ? ' error' : ''}`;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => node.className = 'toast', 3500);
}


async function boot() {
  try {
    const me = await api('/api/me');
    setCurrentUser(me.username, me.role);
    showApp();
    switchPage(state.view, { refreshDashboard: false });
    if (me.role !== 'admin' && !me.logistics_read) {location.replace('/');return;}
    const initialLoads = [loadRows(), loadDashboard()];
    if (state.role === 'admin') initialLoads.push(loadSettings(), loadJobs(), loadMlmWatchTasks());
    else document.querySelectorAll('.workbench,#deleteSelectedButton,#deleteFilteredButton,#queryLatestButton,[data-page="hs-code"],[data-page="mercado"],[data-page="mlm-watch"]').forEach(el=>el.classList.add('hidden'));
    await Promise.all(initialLoads.map(task => task.catch(error => toast(`页面数据加载失败：${error.message}，请刷新重试`, true))));
    ensureQueuePolling();
  } catch {
    location.replace('/');
  } finally {
    finishAuthBoot();
  }
}

$('#logoutButton').addEventListener('click', async () => {
  try {await api('/api/logout',{method:'POST'});location.replace('/');} catch {toast('退出失败，请重试',true);}
});
$('#currentUsername').title='统一账号';
$('#refreshInsights').onclick=async()=>{
  try{renderDashboard(await api('/api/dashboard/refresh',{method:'POST'}));}catch(error){toast(error.message,true);}
};
async function confirmImport(preview){
  const summary='可新增 '+preview.ready+' 条，已存在 '+preview.existing+' 条，重复 '+preview.duplicates+' 条，无效 '+preview.invalid+' 条。';
  if(!preview.ready)throw Error(summary);
  if(!confirm(summary+'仅新增，不覆盖或抓取。确认导入？'))throw Error('已取消导入');
  const result=await api('/api/v2/logistics/import',json('POST',{token:preview.token}));
  return result.inserted;
}

async function loadRows(preserveSelection = false) {
  const data = await api('/api/shipments');
  state.rows = data.rows;
  if(state.role!=='admin'){
    const options=[...new Map(state.rows.map(r=>[r.carrier_code,r.carrier_name])).entries()].map(([code,name])=>new Option(name,code));
    $('#carrierFilter').replaceChildren(new Option('全部物流商','all'),...options);
  }
  if (preserveSelection) {
    const available = new Set(state.rows.map(row => row.id));
    state.selected = new Set([...state.selected].filter(id => available.has(id)));
  } else {
    state.selected.clear();
  }
  render();
}

function splitWaybillInput(value) {
  return [...new Set(String(value || '')
    .split(/[\s,，;；]+/)
    .map(token => token.trim().toUpperCase())
    .filter(Boolean))];
}

function isWaybillToken(token) {
  if (!/^[A-Z0-9]+$/.test(token)) return false;
  const prefixes = state.carriers.length
    ? state.carriers.flatMap(carrier => carrier.prefixes || [carrier.prefix]).map(prefix => String(prefix || '').trim().toUpperCase()).filter(Boolean)
    : ['S', 'A', 'FC', 'XHNT', 'YSQZ'];
  return prefixes.some(prefix => {
    const suffix = token.slice(prefix.length);
    return token.startsWith(prefix) && /^\d+$/.test(suffix);
  });
}
function filteredRows() {
  const waybillQueries = (state.waybillQueries.length
    ? state.waybillQueries
    : splitWaybillInput(state.waybillQuery)).map(query => query.toLowerCase());
  const product = state.productQuery.trim().toLowerCase();
  const queryRank = new Map();
  const rows = state.rows.filter(row => {
    if (waybillQueries.length) {
      const values = [row.waybill, row.inbound_number].map(value => String(value || '').toLowerCase());
      const rank = waybillQueries.findIndex(query => values.some(value => value.includes(query)));
      if (rank === -1) return false;
      queryRank.set(row.id, rank);
    }
    if (product && ![row.product_name, row.product_sku].some(value => String(value || '').toLowerCase().includes(product))) return false;
    if (state.carrierFilter !== 'all' && row.carrier_code !== state.carrierFilter) return false;
    const date = routeDate(row);
    if (state.routeDateFrom && (!date || date < state.routeDateFrom)) return false;
    if (state.routeDateTo && (!date || date > state.routeDateTo)) return false;
    if (state.routeStatusFilter !== 'all' && routeStatus(row) !== state.routeStatusFilter) return false;
    if (state.statusFilter === 'pending' && row.status !== '待更新') return false;
    if (state.statusFilter === 'queued' && row.status !== '排队中') return false;
    if (state.statusFilter === 'running' && row.status !== '更新中') return false;
    if (state.statusFilter === 'updated' && row.status !== '已更新') return false;
    if (state.statusFilter === 'failed' && row.status !== '更新失败') return false;
    return true;
  });
  return waybillQueries.length > 1 ? rows.sort((a, b) => queryRank.get(a.id) - queryRank.get(b.id)) : rows;
}


function pageRows() {
  const filtered = filteredRows();
  const totalPages = Math.max(1, Math.ceil(filtered.length / state.pageSize));
  state.page = Math.min(Math.max(1, state.page), totalPages);
  const start = (state.page - 1) * state.pageSize;
  return { filtered, rows: filtered.slice(start, start + state.pageSize), totalPages, start };
}

function paginationItems(totalPages, currentPage) {
  if (totalPages <= 7) return Array.from({ length: totalPages }, (_, index) => index + 1);
  if (currentPage <= 4) return [1, 2, 3, 4, 5, 'ellipsis', totalPages - 1, totalPages];
  if (currentPage >= totalPages - 3) return [1, 2, 'ellipsis', totalPages - 4, totalPages - 3, totalPages - 2, totalPages - 1, totalPages];
  return [1, 'ellipsis', currentPage - 1, currentPage, currentPage + 1, 'ellipsis', totalPages];
}

function renderPageNumbers(totalPages) {
  const items = paginationItems(totalPages, state.page);
  $('#pageNumbers').innerHTML = items.map(item => item === 'ellipsis'
    ? '<span class="page-ellipsis" aria-hidden="true">...</span>'
    : `<button type="button" class="page-number${item === state.page ? ' active' : ''}" data-page="${item}" aria-label="第 ${item} 页"${item === state.page ? ' aria-current="page"' : ''}>${item}</button>`).join('');
  document.querySelectorAll('.page-number').forEach(button => button.addEventListener('click', () => {
    state.page = Number(button.dataset.page);
    render();
  }));
}

function measurementCells(row) {
  let data;
  try { data = typeof row.measurements === 'string' ? JSON.parse(row.measurements) : row.measurements; } catch { data = null; }
  if (!data || !Array.isArray(data.cartons)) return '<td class="measured-size">—</td><td class="measured-weight">—</td>';
  const numeric = value => typeof value === 'string' && /^\d+(?:\.\d+)?$/.test(value) && Number(value) > 0;
  const dimensions = carton => Array.isArray(carton.dimensions_cm) && carton.dimensions_cm.length === 3 && carton.dimensions_cm.every(numeric) ? carton.dimensions_cm.join(' × ') : '—';
  const cartons = data.cartons.filter(c => c && typeof c === 'object');
  const sizes = [...new Set(cartons.map(dimensions).filter(s => s !== '—'))];
  const summary = !sizes.length ? '待实测' : sizes.length === 1 ? `${sizes[0]} cm` : `${sizes.length} 种箱规`;
  const time = formatDisplayDateTime(data.captured_at || '');
  const warning = Array.isArray(data.warnings) ? data.warnings.filter(w => typeof w === 'string').join('；') : '';
  const stale = row.status === '更新失败' ? '本次更新失败，显示上次实测' : '';
  const detail = cartons.map(c => `<tr><td>${escapeHtml(String(c.number || '—'))}</td><td>${escapeHtml(dimensions(c))}</td><td>${numeric(c.weight_kg) ? escapeHtml(c.weight_kg) : '—'}</td></tr>`).join('');
  const tooltip = [warning, stale].filter(Boolean).join('；');
  return `<td class="measured-size"><details class="measurement-details" data-measurement-id="${escapeHtml(String(row.id))}"><summary>${escapeHtml(summary)}${tooltip ? ' ⚠' : ''}</summary><div class="measurement-content"><small>物流商实测 · ${escapeHtml(time)}</small><table aria-label="逐箱实测"><thead><tr><th>箱号</th><th>箱规 cm</th><th>实重 kg</th></tr></thead><tbody>${detail}</tbody></table>${tooltip ? `<p>${escapeHtml(tooltip)}</p>` : ''}<small>未提供最终审核标记</small></div></details></td><td class="measured-weight" title="${escapeHtml(['整票实重', tooltip].filter(Boolean).join('；'))}">${numeric(data.total_weight_kg) ? escapeHtml(data.total_weight_kg) + ' kg' : '—'}</td>`;
}

function render() {
  const openMeasurements = new Set([...document.querySelectorAll('.measurement-details[open]')].map(el => el.dataset.measurementId));
  const { filtered, rows, totalPages, start } = pageRows();
  $('#shipmentRows').innerHTML = rows.map(row => {
    const statusClass = row.status === '已更新' ? 'updated' : row.status === '更新失败' ? 'failed' : row.status === '更新中' ? 'running' : 'pending';
    const product = String(row.product_name || '').trim();
    const sku = String(row.product_sku || '').trim();
    const boxCount = String(row.box_count || '').trim();
    const quantityPerBox = String(row.quantity_per_box || '').trim();
    const orderTime = String(row.order_time || '').trim();
    const inboundNumber = String(row.inbound_number || '').trim();
    const image = productImageCell(row);
    const route = latestRoute(row);
    return `<tr class="${state.selected.has(row.id) ? 'selected' : ''}">
      <td><input class="row-check" type="checkbox" aria-label="选择运单 ${escapeHtml(row.waybill)}" data-id="${row.id}" ${state.selected.has(row.id) ? 'checked' : ''}></td>
      <td><div class="carrier-cell"><span class="carrier-badge">${escapeHtml(row.carrier_name.slice(0, 1))}</span>${escapeHtml(row.carrier_name)}</div></td>
      <td><button class="waybill-button" type="button" data-id="${escapeHtml(row.id)}" aria-label="查看 ${escapeHtml(row.waybill)} 完整路由信息" title="查看完整路由信息"><div class="waybill"><span>${escapeHtml(row.waybill)}</span>${inboundNumber ? `<small class="inbound-number">${escapeHtml(inboundNumber)}</small>` : ''}</div></button></td>
      <td class="product-image-cell">${image}</td>
      <td class="product">${escapeHtml(product || '—')}</td>
      <td class="sku">${escapeHtml(sku || '—')}</td>
      <td class="order-time" title="物流轨迹中的下单时间">${escapeHtml(formatDisplayDateTime(orderTime))}</td>
      <td class="box-count">${escapeHtml(boxCount || '—')}</td>
      <td class="quantity-per-box" title="${escapeHtml(quantityPerBox || '暂无装箱单数据')}">${escapeHtml(quantityPerBox || '—')}</td>
      ${measurementCells(row)}
      <td class="route">${escapeHtml(route)}</td>
      <td><span class="status ${statusClass}">${escapeHtml(row.status)}</span>${row.last_error ? `<small class="error-note" title="${escapeHtml(row.last_error)}">${escapeHtml(row.last_error)}</small>` : ''}</td>
      <td class="updated-at" title="北京时间">${escapeHtml(formatDisplayDateTime(row.updated_at))}</td>
    </tr>`;
  }).join('');

  document.querySelectorAll('.measurement-details').forEach(el => { el.open = openMeasurements.has(el.dataset.measurementId); });
  document.querySelectorAll('.product-image').forEach(image => image.addEventListener('error', () => {
    image.closest('.product-image-link')?.replaceWith(Object.assign(document.createElement('span'), {
      className: 'image-placeholder',
      textContent: '—'
    }));
  }));
  document.querySelectorAll('.waybill-button').forEach(button => button.addEventListener('click', () => {
    openRouteHistory(Number(button.dataset.id));
  }));

  $('#emptyState').classList.toggle('hidden', rows.length > 0);
  $('#emptyState h3').textContent = state.rows.length ? '没有符合筛选条件的运单' : '还没有运单数据';
  $('#emptyState p').textContent = state.rows.length ? '请调整运单号、日期或状态条件，或点击“清空筛选”。' : '请导入表格、粘贴运单号，或等待每日自动发现。';
  $('table').classList.toggle('hidden', rows.length === 0);
  const updated = state.rows.filter(row => row.status === '已更新').length;
  const failed = state.rows.filter(row => row.status === '更新失败').length;
  $('#metricTotal').textContent = state.rows.length;
  $('#metricUpdated').textContent = updated;
  $('#metricFailed').textContent = failed;
  $('#metricPending').textContent = state.rows.length - updated - failed;
  $('#pageSummary').textContent = filtered.length ? `共 ${filtered.length} 条，显示 ${start + 1}-${Math.min(start + rows.length, filtered.length)}` : '共 0 条';
  updateShipmentActionState(filtered);
  renderPageNumbers(totalPages);
  renderFilterSummary();
  $('#prevPage').disabled = state.page <= 1;
  $('#nextPage').disabled = state.page >= totalPages;

  document.querySelectorAll('.row-check').forEach(input => input.addEventListener('change', event => {
    const id = Number(event.target.dataset.id);
    event.target.checked ? state.selected.add(id) : state.selected.delete(id);
    event.target.closest('tr')?.classList.toggle('selected', event.target.checked);
    renderSelection();
  }));
}

function updateShipmentActionState(filtered = filteredRows()) {
  const selectedCount = state.selected.size;
  const filterCount = filtered.length;
  const canDeleteFiltered = hasRouteFilters() && filterCount > 0;
  $('#selectAll').checked = filterCount > 0 && filtered.every(row => state.selected.has(row.id));
  const visibleSelected = filtered.filter(row => state.selected.has(row.id)).length;
  $('#selectAll').indeterminate = visibleSelected > 0 && visibleSelected < filterCount;
  $('#selectAll').disabled = filterCount === 0;
  $('#selectionText').textContent = `已选 ${selectedCount} 项（筛选外 ${selectedCount - visibleSelected} 项）· 当前筛选 ${filterCount} 条`;
  $('#deleteSelectedButton').disabled = selectedCount === 0;
  $('#deleteSelectedButton').textContent = selectedCount ? `删除选中（${selectedCount}）` : '删除选中';
  $('#deleteFilteredButton').disabled = !canDeleteFiltered;
  $('#deleteFilteredButton').textContent = canDeleteFiltered ? `删除筛选结果（${filterCount}）` : '删除筛选结果';
  $('#deleteFilteredButton').title = canDeleteFiltered ? `永久删除当前筛选出的 ${filterCount} 条运单` : '请先设置筛选条件';
}

function renderSelection() {
  updateShipmentActionState();
}

function resetPageAndRender() {
  state.page = 1;
  render();
}

$('#selectAll').addEventListener('change', event => {
  filteredRows().forEach(row => event.target.checked ? state.selected.add(row.id) : state.selected.delete(row.id));
  render();
});

document.querySelectorAll('[data-page]').forEach(button => button.addEventListener('click', async () => {
  const page = button.dataset.page;
  if (page === state.view) return;
  if (page === 'settings' && state.role !== 'admin') return;
  switchPage(page);
  if (page === 'settings' && $('#settingsPage').dataset.draftOwner !== state.username) {
    await loadSettings().catch(error => toast(error.message, true));
  }
}));
$('#currentUsername').addEventListener('click', () => {
  if (state.role === 'admin') $('#settingsNav').click();
  else location.assign('/');
});
document.querySelectorAll('.period-tab').forEach(button => button.addEventListener('click', () => {
  state.dashboardPeriod = button.dataset.period;
  if (state.dashboard) renderDashboard(state.dashboard);
}));
$('#waybillFilter').addEventListener('input', event => {
  state.waybillQuery = event.target.value;
  state.waybillQueries = splitWaybillInput(event.target.value);
  resetPageAndRender();
});
$('#productFilter').addEventListener('input', event => { state.productQuery = event.target.value; resetPageAndRender(); });
$('#productFilter').addEventListener('keydown', event => {
  if (event.key === 'Enter') {
    event.preventDefault();
    event.target.blur();
  }
});
$('#statusFilter').addEventListener('change', event => { state.statusFilter = event.target.value; resetPageAndRender(); });
$('#routeStatusFilter').addEventListener('change', event => { state.routeStatusFilter = event.target.value; resetPageAndRender(); });
$('#carrierFilter').addEventListener('change', event => { state.carrierFilter = event.target.value; resetPageAndRender(); });
$('#routeDateFrom').addEventListener('change', event => {
  state.routeDateFrom = event.target.value;
  syncRouteDateBounds();
  resetPageAndRender();
});
$('#routeDateTo').addEventListener('change', event => {
  state.routeDateTo = event.target.value;
  syncRouteDateBounds();
  resetPageAndRender();
});
$('#pageSize').addEventListener('change', event => { state.pageSize = Number(event.target.value); resetPageAndRender(); });
$('#prevPage').addEventListener('click', () => { if (state.page > 1) { state.page -= 1; render(); } });
$('#nextPage').addEventListener('click', () => { if (state.page < pageRows().totalPages) { state.page += 1; render(); } });
$('#clearFilters').addEventListener('click', () => {
  state.waybillQuery = '';
  state.waybillQueries = [];
  state.productQuery = '';
  state.statusFilter = 'all';
  state.routeStatusFilter = 'all';
  state.carrierFilter = 'all';
  state.routeDateFrom = '';
  state.routeDateTo = '';
  $('#waybillFilter').value = '';
  $('#productFilter').value = '';
  $('#statusFilter').value = 'all';
  $('#routeStatusFilter').value = 'all';
  $('#carrierFilter').value = 'all';
  $('#routeDateFrom').value = '';
  $('#routeDateTo').value = '';
  syncRouteDateBounds();
  resetPageAndRender();
});

$('#fileButton').addEventListener('click', () => $('#fileInput').click());
$('#fileInput').addEventListener('change', async event => {
  const file = event.target.files[0];
  if (!file) return;
  try {
    busy('正在导入表格');
    const count = await confirmImport(await api('/api/v2/logistics/preview', {method:'POST',body:file}));
    await Promise.all([loadRows(), loadJobs()]);
    ensureQueuePolling();
    toast('已新增 '+count+' 条运单，未抓取');
  } catch (error) {
    toast(error.message, true);
  } finally {
    event.target.value = '';
    busy('', false);
  }
});

$('#pasteButton').addEventListener('click', () => {
  $('#pastePanel').classList.remove('hidden');
  $('#pasteText').focus();
});
$('#pasteText').addEventListener('keydown', event => {
  if (event.key === 'Escape') {
    $('#pastePanel').classList.add('hidden');
  }
});
$('#cancelPaste').addEventListener('click', () => $('#pastePanel').classList.add('hidden'));
$('#submitPaste').addEventListener('click', async () => {
  const text = $('#pasteText').value.trim();
  if (!text) return toast('请先粘贴运单文本', true);
  try {
    busy('正在解析并导入');
    const count = await confirmImport(await api('/api/import/text', json('POST', { text })));
    $('#pasteText').value = '';
    $('#pastePanel').classList.add('hidden');
    await Promise.all([loadRows(), loadJobs()]);
    ensureQueuePolling();
    toast('已新增 '+count+' 条运单，未抓取');
  } catch (error) {
    toast(error.message, true);
  } finally {
    busy('', false);
  }
});

async function enqueueIds(ids, successMessage) {
  if(ids.length>200) throw Error('每次最多选择 200 票');
  const data = await api('/api/v2/logistics/updates', json('POST', { ids: ids.map(String) }));
  state.selected.clear();
  await Promise.all([loadRows(true), loadJobs()]);
  ensureQueuePolling();
  toast('新增暂停任务 '+data.added+' 条，跳过 '+data.skipped+' 条。不会自动抓取。');
  return data;
}


async function deleteShipmentIds(ids, description) {
  const uniqueIds = [...new Set(ids.map(Number).filter(id => Number.isInteger(id) && id > 0))];
  if (!uniqueIds.length) return toast('没有可删除的运单', true);
  if (!window.confirm('移除'+description+'？可从回收站恢复；含暂停任务的运单不能移除。')) return;
  try {
    busy('正在删除运单');
    const result = await api('/api/shipments', json('DELETE', { ids: uniqueIds }));
    state.selected = new Set([...state.selected].filter(id => !uniqueIds.includes(id)));
    await Promise.all([loadRows(true), loadDashboard()]);
    toast('已移入回收站 '+result.deleted+' 条运单');
  } catch (error) {
    toast(error.message, true);
  } finally {
    busy('', false);
  }
}

$('#deleteSelectedButton').addEventListener('click', () => {
  const ids = [...state.selected];
  deleteShipmentIds(ids, `选中的 ${ids.length} 条运单`);
});

$('#deleteFilteredButton').addEventListener('click', () => {
  const filtered = filteredRows();
  if (!hasRouteFilters()) return toast('请先设置筛选条件，再删除筛选结果', true);
  deleteShipmentIds(filtered.map(row => row.id), `当前筛选出的 ${filtered.length} 条运单`);
});

$('#updateButton').textContent = '↻ 加入更新队列';
$('#updateButton').addEventListener('click', async () => {
  const ids = [...state.selected];
  if (!ids.length) return toast('请先勾选需要更新的运单', true);
  try {
    await enqueueIds(ids);
  } catch (error) {
    toast(error.message, true);
  }
});

async function queryLatestWaybill() {
  const input = $('#waybillFilter').value;
  const tokens = splitWaybillInput(input);
  const candidates = tokens.filter(isWaybillToken);
  const invalidCount = tokens.length - candidates.length;
  if (!candidates.length) return toast('没有识别到合法运单号，请检查复制内容中的引号或其他符号', true);
  const button = $('#queryLatestButton');
  if (button.disabled) return;
  button.disabled = true;
  try {
    const existingIds = [];
    const newWaybills = [];
    for (const waybill of candidates) {
      const existing = state.rows.find(row => String(row.waybill || '').toUpperCase() === waybill);
      if (existing) {
        existingIds.push(existing.id);
      } else {
        newWaybills.push(waybill);
      }
    }
    const uniqueExistingIds = [...new Set(existingIds)];
    if (uniqueExistingIds.length) {
      await enqueueIds(uniqueExistingIds, `${uniqueExistingIds.length} 个已有运单已加入后台更新队列`);
    }
    let imported = 0;
    if(newWaybills.length) imported=await confirmImport(await api('/api/import/text',json('POST',{text:[...new Set(newWaybills)].join(' ')})));
    if (imported || newWaybills.length) {
      await Promise.all([loadRows(true), loadJobs()]);
      ensureQueuePolling();
    }
    const ignored = invalidCount ? `，忽略 ${invalidCount} 个非法项` : '';
    const parts = [];
    if(uniqueExistingIds.length) parts.push('已提交暂停队列，不会自动抓取');
    if (imported) parts.push(`新增 ${imported} 个`);
    toast(`${parts.join('，') || '没有新增或更新'}${ignored}`);
  } catch (error) {
    toast(error.message, true);
  } finally {
    button.disabled = false;
  }
}
$('#queryLatestButton').addEventListener('click', queryLatestWaybill);
$('#waybillFilter').addEventListener('keydown', event => {
  if (event.key === 'Enter') {
    event.preventDefault();
    queryLatestWaybill();
  }
});

function hasRouteFilters() {
  return Boolean(
    state.waybillQuery.trim()
      || state.productQuery.trim()
      || state.statusFilter !== 'all'
      || state.routeStatusFilter !== 'all'
      || state.carrierFilter !== 'all'
      || state.routeDateFrom
      || state.routeDateTo,
  );
}

$('#exportButton').addEventListener('click', async () => {
  const filtered = filteredRows();
  if (!filtered.length) return toast('当前没有可导出的记录', true);
  const ids = filtered.map(row => row.id);
  try {
    busy('正在生成 XLSX 表格');
    const response = await api('/api/export', json('POST', { ids }));
    const blob = await response.blob();
    const disposition = response.headers.get('content-disposition') || '';
    const match = disposition.match(/filename\*=UTF-8''([^;]+)/);
    const filename = match ? decodeURIComponent(match[1]) : '物流商-运单号-路由信息.xlsx';
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = filename;
    anchor.click();
    URL.revokeObjectURL(url);
    toast('已导出 '+ids.length+' 条记录');
  } catch (error) {
    toast(error.message, true);
  } finally {
    busy('', false);
  }
});

async function loadJobs() {
  const data = await api('/api/update/jobs');
  state.jobs = data.jobs;
  $('#jobArchive').textContent='原系统存档 '+data.archive.length+' 批（含未完成记录，不执行）';
  $('#jobArchiveList').replaceChildren(...data.archive.map(job => {
    const li = document.createElement('li');
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'ghost';
    button.textContent = formatDisplayDateTime(job.created_at) + ' · ' + (job.status === 'completed' ? '已完成' : '未完成（已停）') + ' · 查看明细';
    button.onclick = async () => {
      button.disabled = true;
      try {
        const rows = await api('/api/update/archive/' + encodeURIComponent(job.id));
        const labels = {succeeded:'成功', failed:'失败', pending:'未处理'};
        const panel = $('#archiveDetails');
        panel.hidden = false;
        const filter = $('#archiveStatus');
        const search = $('#archiveSearch');
        filter.value = search.value = '';
        let page = 0;
        function render() {
          const term = search.value.trim().toUpperCase();
          const matches = rows.filter(row => (!filter.value || row.status === filter.value) && (row.waybill || row.shipment).toUpperCase().includes(term));
          $('#archiveCount').textContent = formatDisplayDateTime(job.created_at) + ' · ' + matches.length + ' / ' + rows.length + ' 票 · 第 ' + (page+1) + ' 页';
          $('#archiveRows').replaceChildren(...matches.slice(page*50,page*50+50).map(row => {
            const line = document.createElement('li');
            line.textContent = (row.waybill || '原记录 #' + row.shipment) + ' · ' + (labels[row.status] || row.status);
            return line;
          }));
          $('#archivePrev').disabled = !page;
          $('#archiveNext').disabled = (page+1)*50 >= matches.length;
        }
        search.oninput = filter.onchange = () => {page=0;render()};
        $('#archivePrev').onclick = () => {page--;render()};
        $('#archiveNext').onclick = () => {page++;render()};
        render();
      } catch(error) {toast(error.message,true)} finally {button.disabled=false}
    };
    li.append(button);
    return li;
  }));
  renderJobs();
}

function renderJobs() {
  const activeJobs = state.jobs.filter(job => ['queued', 'running', 'paused'].includes(job.status));
  const latestFinished = state.jobs.find(job => job.status === 'completed' || job.status === 'failed');
  const jobs = [...activeJobs, ...(latestFinished ? [latestFinished] : [])].slice(0, 6);
  $('#jobPanel').classList.toggle('hidden', jobs.length === 0);
  const labels = { queued: '排队中', running: '更新中', paused: '已暂停', completed: '已完成', failed: '任务失败' };
  $('#jobList').innerHTML = jobs.map(job => {
    const detail = job.status === 'completed'
      ? `成功 ${job.succeeded}，失败 ${job.failed}`
      : job.status === 'failed' ? job.error : job.status === 'running'
        ? `已处理 ${job.succeeded + job.failed} / ${job.total} 条 · 成功 ${job.succeeded} · 失败 ${job.failed}`
        : job.status === 'paused' ? (job.error || '等待开启更新或恢复账号；未处理项已保留') : `共 ${job.total} 条运单，等待执行`;
    return `<div class="job-item ${escapeHtml(job.status)}"><span class="job-dot"></span><div><b>${labels[job.status] || job.status}</b><small>${escapeHtml(detail)}</small></div></div>`;
  }).join('');
}

function hasActiveJobs() {
  return state.jobs.some(job => job.status === 'queued' || job.status === 'running');
}

function ensureQueuePolling() {
  if (!hasActiveJobs() || state.pollTimer) return;
  state.pollTimer = setInterval(refreshQueueState, state.jobs.some(job => job.status === 'queued' || job.status === 'running') ? 2500 : 10000);
}

function stopQueuePolling() {
  clearInterval(state.pollTimer);
  state.pollTimer = null;
}

async function refreshQueueState() {
  if (state.polling) return;
  state.polling = true;
  try {
    await Promise.all([loadRows(true), loadJobs()]);
    if (!hasActiveJobs()) stopQueuePolling();
  } catch (error) {
    console.warn('刷新后台任务状态失败', error);
  } finally {
    state.polling = false;
  }
}

function carrierCredentialInputId(kind, code) {
  return `carrier${kind}-${code}`;
}

function collectCarrierCredentialUpdates() {
  return state.carrierCredentials
    .map(carrier => {
      const usernameInput = document.getElementById(carrierCredentialInputId('Username', carrier.code));
      const passwordInput = document.getElementById(carrierCredentialInputId('Password', carrier.code));
      if (!usernameInput || !passwordInput) return null;
      const username = usernameInput.value.trim();
      const password = passwordInput.value;
      return {
        code: carrier.code,
        username,
        password: password || null,
        changed: username !== carrier.username || Boolean(password),
      };
    })
    .filter(carrier => carrier && carrier.changed)
    .map(({ changed, ...carrier }) => carrier);
}

function updateCarrierCredentialSummary() {
  const total = state.carrierCredentials.length;
  const ready = state.carrierCredentials.filter(carrier => carrier.password_configured).length;
  const updates = collectCarrierCredentialUpdates();
  const pendingCodes = new Set(updates.map(carrier => carrier.code));
  $('#credentialReadyCount').textContent = `${ready}/${total}`;
  $('#credentialPendingCount').textContent = updates.length ? `${updates.length} 家待保存` : '无待保存更改';
  document.querySelectorAll('.credential-row').forEach(row => {
    const changed = pendingCodes.has(row.dataset.carrierRow);
    const state = row.querySelector('.credential-dirty');
    state.textContent = changed ? '待保存' : '未修改';
    state.classList.toggle('pending', changed);
  });
  $('#saveCarrierCredentials').disabled = !updates.length;
  return updates;
}

function renderCarrierCredentials(credentials) {
  state.carrierCredentials = Array.isArray(credentials) ? credentials : [];
  $('#carrierCredentialsList').innerHTML = state.carrierCredentials.map(carrier => {
    const code = String(carrier.code);
    const safeCode = escapeHtml(code);
    const configured = Boolean(carrier.password_configured);
    const status = configured ? '已配置' : '待配置';
    return `<article class="credential-row" data-carrier-row="${safeCode}">
      <div class="credential-row-head">
        <div class="credential-brand"><span class="credential-mark">${escapeHtml(carrier.prefix)}</span><div><strong>${escapeHtml(carrier.name)}</strong><span>前缀 ${escapeHtml(carrier.prefix)} · ${safeCode}</span></div></div>
        <div class="credential-row-status"><em class="credential-status ${configured ? 'ready' : 'missing'}"><i></i>${status}</em><span class="credential-dirty">未修改</span></div>
      </div>
      <div class="credential-fields">
        <label class="settings-field"><span>登录账号</span><div class="credential-input-wrap"><input id="${carrierCredentialInputId('Username', safeCode)}" data-carrier-input value="${escapeHtml(carrier.username)}" autocomplete="username"></div></label>
        <label class="settings-field"><span>新密码 <small>留空表示保持原密码</small></span><div class="credential-input-wrap"><input id="${carrierCredentialInputId('Password', safeCode)}" data-carrier-input type="password" placeholder="${configured ? '输入新密码以替换' : '请输入密码'}" autocomplete="new-password"><button type="button" class="credential-visibility" data-toggle-password="${carrierCredentialInputId('Password', safeCode)}" aria-label="显示新密码">显示</button></div></label>
      </div>
    </article>`;
  }).join('');
  updateCarrierCredentialSummary();
}

function renderModelOptions(models, selected = '') {
  const options = Array.isArray(models) ? models.filter(model => model && model.id) : [];
  const unique = new Map(options.map(model => [String(model.id), model]));
  if (selected && !unique.has(selected)) unique.set(selected, { id: selected });
  $('#modelNameOptions').innerHTML = [...unique.values()].map(model => {
    const owner = model.owned_by ? ` · ${model.owned_by}` : '';
    return `<option value="${escapeHtml(String(model.id))}" label="${escapeHtml(`${String(model.id)}${owner}`)}"></option>`;
  }).join('');
  state.modelSettings.models = [...unique.values()];
}

function renderModelSettings(model = {}) {
  const settings = {
    model_url: String(model.model_url || ''),
    model_name: String(model.model_name || ''),
    api_key_configured: Boolean(model.api_key_configured),
  };
  state.modelSettings = { ...settings, models: [] };
  $('#modelUrl').value = settings.model_url;
  $('#modelName').value = settings.model_name;
  $('#modelApiKey').value = '';
  $('#modelKeyStatus').textContent = settings.api_key_configured
    ? '已配置（不会回显）；留空表示保持当前密钥'
    : '尚未配置；请输入 API Key 后保存';
  $('#modelListMeta').textContent = '尚未读取模型列表';
  renderModelOptions([], settings.model_name);
}

let settingsLoadSequence = 0;

function settingsDraftRevision(selector) {
  return Number($(selector).dataset.draftRevision || 0);
}

function clearSettingsDraft(selector, revision) {
  settingsLoadSequence += 1;
  if (settingsDraftRevision(selector) !== revision) return false;
  delete $(selector).dataset.draftOwner;
  return true;
}

async function loadSettings() {
  const owner = state.username;
  const sequence = ++settingsLoadSequence;
  const data = await api('/api/settings');
  if (owner !== state.username || sequence !== settingsLoadSequence || state.role !== 'admin') return;
  const clean = selector => $(selector).dataset.draftOwner !== owner;
  state.carriers = data.carriers;
  if (clean('#accountForm')) $('#newUsername').value = state.username;
  const time = data.settings.daily_update_time;
  if (clean('#automationSettings')) $('#dailyTime').value = time;
  $('#nextRun').textContent = '已保存 '+time+'（北京时间），未启用';
  $('#refreshInsights').hidden=!data.online;
  $('#carrierStrip').innerHTML = data.carriers.map(carrier => `<span class="carrier-pill"><i></i><b>${escapeHtml(carrier.name)}</b> 前缀 ${escapeHtml((carrier.prefixes || [carrier.prefix]).join(' / '))}</span>`).join('');
  $('#carrierSettings').innerHTML = data.carriers.map(carrier => `<div class="setting-row"><span>${escapeHtml(carrier.name)}</span><b>${escapeHtml((carrier.prefixes || [carrier.prefix]).join(' / '))}</b></div>`).join('');
  if (clean('#modelSettingsForm')) renderModelSettings(data.model);
  document.dispatchEvent(new CustomEvent('logistics-control:settings', { detail: { control: data.logistics_control, carriers: data.carriers } }));
  await loadUsers();
  if (owner !== state.username || sequence !== settingsLoadSequence) return;
  const current = state.carrierFilter;
  $('#carrierFilter').innerHTML = `<option value="all">全部物流商</option>${data.carriers.map(carrier => `<option value="${escapeHtml(carrier.code)}">${escapeHtml(carrier.name)}</option>`).join('')}`;
  $('#carrierFilter').value = data.carriers.some(carrier => carrier.code === current) ? current : 'all';
}


function renderUsers(users) {
  const list = $('#userList');
  $('#userCount').textContent = users.length;
  if (!users.length) {
    list.innerHTML = '<p class="user-list-empty">暂无用户</p>';
    return;
  }
  list.innerHTML = users.map(user => {
    const isAdmin = user.role === 'admin';
    const role = isAdmin ? '管理员' : '普通用户';
    return `<div class="user-list-row"><div><strong>${escapeHtml(user.username)}</strong><span>创建于 ${escapeHtml(formatDisplayDateTime(user.created_at))}</span></div><em class="user-role ${isAdmin ? 'admin' : 'user'}"><i></i>${role}</em></div>`;
  }).join('');
}

async function loadUsers() {
  const owner = state.username;
  const data = {users:await api('/api/users')};
  if (state.username !== owner || state.role !== 'admin') return;
  state.users = Array.isArray(data.users) ? data.users : [];
  renderUsers(state.users);
}

$('#saveSettings').addEventListener('click', async () => {
  $('#settingsError').textContent = '';
  const button = $('#saveSettings');
  const revision = settingsDraftRevision('#automationSettings');
  const owner = state.username;
  if (!$('#dailyTime').value) {
    $('#settingsError').textContent = '请选择每日更新时间';
    return;
  }
  button.disabled = true;
  try {
    await api('/api/settings', json('PUT', { daily_update_time: $('#dailyTime').value }));
    if (state.username !== owner) return;
    clearSettingsDraft('#automationSettings', revision);
    await loadSettings();
    toast('每日更新时间已保存');
  } catch (error) {
    $('#settingsError').textContent = error.message;
  } finally {
    button.disabled = false;
  }
});

$('#accountForm').addEventListener('submit', async event => {
  event.preventDefault();
  $('#accountError').textContent = '';
  const username = $('#newUsername').value.trim();
  try {
    const result = await api('/api/credentials', json('PUT', {
      username,
      current_password: $('#currentPassword').value,
      new_password: $('#newPassword').value || null,
    }));
    setCurrentUser(result.username, state.role);
    $('#currentPassword').value = '';
    $('#newPassword').value = '';
    toast('账号与密码已更新');
  } catch (error) {
    $('#accountError').textContent = error.message;
  }
});


async function loadModelList() {
  $('#modelSettingsError').textContent = '';
  const button = $('#loadModelList');
  button.disabled = true;
  $('#modelListMeta').textContent = '正在读取模型列表…';
  try {
    const data = await api('/api/model-settings/models', json('POST', {
      model_url: $('#modelUrl').value.trim(),
      api_key: $('#modelApiKey').value || null,
    }));
    const models = Array.isArray(data.models) ? data.models : [];
    state.modelSettings.models = models;
    renderModelOptions(models, $('#modelName').value.trim());
    $('#modelListMeta').textContent = models.length ? `已读取 ${models.length} 个模型，可直接选择或保留手动输入的模型 ID。` : '接口未返回可用模型。';
  } catch (error) {
    $('#modelListMeta').textContent = '模型列表读取失败';
    $('#modelSettingsError').textContent = error.message;
  } finally {
    button.disabled = false;
  }
}

$('#loadModelList').addEventListener('click', loadModelList);

$('#modelSettingsForm').addEventListener('submit', async event => {
  event.preventDefault();
  $('#modelSettingsError').textContent = '';
  if (!event.currentTarget.reportValidity()) return;
  const button = $('#saveModelSettings');
  const revision = settingsDraftRevision('#modelSettingsForm');
  const owner = state.username;
  button.disabled = true;
  try {
    const data = await api('/api/model-settings', json('PUT', {
      model_url: $('#modelUrl').value.trim(),
      model_name: $('#modelName').value.trim(),
      api_key: $('#modelApiKey').value || null,
    }));
    if (state.username !== owner) return;
    if (clearSettingsDraft('#modelSettingsForm', revision)) renderModelSettings(data.model);
    toast('大模型设置已保存并热更新');
  } catch (error) {
    $('#modelSettingsError').textContent = error.message;
  } finally {
    button.disabled = false;
  }
});

$('#createUserForm').addEventListener('submit', async event => {
  event.preventDefault();
  $('#userManagementError').textContent = '';
  const button = $('#createUserButton');
  button.disabled = true;
  const form = new FormData(event.currentTarget);
  try {
    await api('/api/users', json('POST', {username:form.get('username'),password:form.get('password')}));
    await loadUsers(); $('#createUserForm').reset(); toast('已创建普通用户');
  } catch (error) {
    $('#userManagementError').textContent = error.message;
  } finally {
    button.disabled = false;
  }
});

$('#refreshUsers').addEventListener('click', async () => {
  $('#userManagementError').textContent = '';
  try {
    await loadUsers();
    toast('用户列表已刷新');
  } catch (error) {
    $('#userManagementError').textContent = error.message;
  }
});

$('#carrierCredentialsForm').addEventListener('submit', async event => {
  event.preventDefault();
  $('#carrierCredentialsError').textContent = '';
  const updates = collectCarrierCredentialUpdates();
  if (!updates.length) {
    $('#carrierCredentialsError').textContent = '没有检测到需要更新的物流商账号或密码';
    updateCarrierCredentialSummary();
    return;
  }
  const invalid = updates.find(update => !update.username || (!update.password && !state.carrierCredentials.find(carrier => carrier.code === update.code)?.password_configured));
  if (invalid) {
    $('#carrierCredentialsError').textContent = '修改的物流商必须填写账号；首次配置还必须填写密码';
    return;
  }
  const button = $('#saveCarrierCredentials');
  const revision = settingsDraftRevision('#carrierCredentialsForm');
  const owner = state.username;
  button.disabled = true;
  try {
    await api('/api/carrier-credentials', json('PUT', {
      carriers: updates,
    }));
    if (state.username !== owner) return;
    clearSettingsDraft('#carrierCredentialsForm', revision);
    await loadSettings();
    toast('物流商凭证已保存并热更新');
  } catch (error) {
    $('#carrierCredentialsError').textContent = error.message;
  } finally {
    updateCarrierCredentialSummary();
  }
});

document.addEventListener('input', event => {
  if (event.target.matches('[data-carrier-input]')) updateCarrierCredentialSummary();
});

document.addEventListener('click', event => {
  const button = event.target.closest('[data-toggle-password]');
  if (!button) return;
  const input = document.getElementById(button.dataset.togglePassword);
  if (!input) return;
  const isVisible = input.type === 'text';
  input.type = isVisible ? 'password' : 'text';
  button.textContent = isVisible ? '显示' : '隐藏';
  button.setAttribute('aria-label', `${isVisible ? '显示' : '隐藏'}密码`);
});

$('#menuButton').addEventListener('click', () => $('.sidebar').classList.toggle('open'));
document.addEventListener('click', event => {
  if (innerWidth <= 760 && !event.target.closest('.sidebar') && !event.target.closest('#menuButton')) $('.sidebar').classList.remove('open');
});

function hsText(value, fallback = '—') {
  const text = String(value ?? '').trim();
  return text || fallback;
}

function hsBatchPayload() {
  return { text: $('#hsProductInput').value.trim() };
}

function hsBatchAttr(item, key, fallback = '—') {
  return hsText(item?.attributes?.[key], fallback);
}

function renderHsBatchSummary(data) {
  const total = Number(data?.total || 0);
  const verified = Number(data?.verified_count || 0);
  const qualified = Number(data?.qualified_count || 0);
  const allVerified = Boolean(data?.all_verified);
  const aiCount = Array.isArray(state.hsCode.items) && state.hsCode.items.length ? state.hsCode.items.filter(item => item.attributes).length : total;
  $('#hsBatchSummaryPanel').classList.remove('hidden');
  const badge = $('#hsBatchSummaryBadge');
  badge.textContent = allVerified ? '全部已核验' : `${verified}/${total} 已核验`;
  badge.className = `hs-risk-badge ${allVerified ? 'clear' : 'review'}`;
  $('#hsBatchSummary').innerHTML = [
    ['批量商品', `${total} 条`],
    ['AI 属性提取', `${aiCount}/${total}`],
    ['HSCIQ 详情', `${verified}/${total}`],
    ['普货条件', `${qualified}/${total}`],
  ].map(([label, value]) => `<div><span>${escapeHtml(label)}</span><strong>${escapeHtml(value)}</strong></div>`).join('');
}

function renderHsBatchResults(items) {
  const list = $('#hsBatchResults');
  const values = Array.isArray(items) ? items : [];
  $('#hsBatchResultMeta').textContent = values.length ? `${values.length} 条商品 · 已按输入顺序返回` : '暂无结果';
  list.innerHTML = values.map((item, index) => {
    const attributes = item.attributes || {};
    const analysis = item.analysis || {};
    const detail = item.detail || {};
    const declaration = item.declaration || {};
    const verified = item.verified === true;
    const qualified = item.qualified_for_common_goods === true;
    const matches = Array.isArray(analysis.sensitive_matches) ? analysis.sensitive_matches : [];
    const candidates = Array.isArray(item.candidates) ? item.candidates : [];
    const statusClass = verified ? (qualified ? 'qualified' : 'review') : 'failed';
    const statusText = verified ? (qualified ? 'HSCIQ 已核验 · 普货条件通过' : 'HSCIQ 已核验 · 需要复核') : '查询未完成';
    const candidateText = candidates.slice(0, 6).map(candidate => `${hsText(candidate.code)} ${hsText(candidate.name, '未返回名称')}`).join('；');
    return `<article class="hs-batch-item ${statusClass}">
      <header class="hs-batch-item-header"><div class="hs-batch-index">${String(index + 1).padStart(2, '0')}</div><div class="hs-batch-title"><strong>${escapeHtml(hsText(item.sku, '无 SKU'))}</strong><span>${escapeHtml(hsText(item.raw_input, hsBatchAttr(item, 'product_name_cn')))}</span></div><span class="hs-batch-status ${statusClass}">${escapeHtml(statusText)}</span></header>
      <div class="hs-batch-attributes">
        <div><span>申报中文品名</span><strong>${escapeHtml(hsText(declaration.declaration_name_cn, hsBatchAttr(item, 'declaration_name_cn', '未生成')))}</strong></div>
        <div><span>English Product Name</span><strong>${escapeHtml(hsText(declaration.declaration_name_en, hsBatchAttr(item, 'product_name_en', '未生成')))}</strong></div>
        <div><span>主产品关键词</span><strong>${escapeHtml(hsBatchAttr(item, 'main_product_keyword_cn', hsText(item.query_keyword, '未生成')))}</strong></div>
        <div><span>Use</span><strong>${escapeHtml(hsText(declaration.purpose, hsBatchAttr(item, 'purpose', '未生成')))}</strong></div>
        <div><span>预测材质 / Material</span><strong>${escapeHtml(hsText(declaration.material_cn, hsBatchAttr(item, 'material_cn', '未知')))} / ${escapeHtml(hsText(declaration.material, hsBatchAttr(item, 'material', 'Unknown')))}</strong></div>
        <div><span>颜色 / AI 置信度</span><strong>${escapeHtml(hsText(attributes.color, '—'))} · ${escapeHtml(hsText(attributes.confidence, 'low'))}</strong></div>
      </div>
      <div class="hs-batch-code"><span>HS Code</span><strong>${escapeHtml(hsText(declaration.hs_code, '未核验'))}</strong><small>${escapeHtml(hsText(item.query_keyword, '未生成查询关键词'))}</small></div>
      <div class="hs-batch-risk ${matches.length ? 'review' : 'clear'}"><strong>${matches.length ? '潜在敏感项：' : '合规风控：'}</strong><span>${escapeHtml(matches.length ? matches.join('、') : '未命中预设敏感词；仍须按实物复核')}</span></div>
      ${item.error ? `<p class="hs-batch-error">${escapeHtml(item.error)}</p>` : ''}
      ${candidateText ? `<details class="hs-batch-candidates"><summary>查看 HSCIQ 候选（${candidates.length}）</summary><p>${escapeHtml(candidateText)}</p></details>` : ''}
      ${verified ? `<div class="hs-batch-verification"><span>监管条件：${escapeHtml(hsText(detail.regulatory_status, '未返回'))}</span><span>检验检疫：${escapeHtml(hsText(detail.inspection_status, '未返回'))}</span><span>申报要素：${escapeHtml(String(Array.isArray(detail.reporting) ? detail.reporting.length : 0))} 项</span></div>` : ''}
    </article>`;
  }).join('');
}

$('#hsCodeForm').addEventListener('submit', async event => {
  event.preventDefault();
  $('#hsCodeError').textContent = '';
  if (!event.currentTarget.reportValidity()) return;
  const payload = hsBatchPayload();
  if (!payload.text) {
    $('#hsCodeError').textContent = '请至少输入一行商品主品名';
    return;
  }
  state.hsCode = { input: payload, analysis: null, candidates: [], instances: [], detail: null, declaration: null, items: [], copyText: '' };
  $('#hsBatchSummaryPanel').classList.add('hidden');
  $('#hsBatchResultsPanel').classList.add('hidden');
  $('#hsDeclarationPanel').classList.add('hidden');
  const button = $('#hsQueryButton');
  button.disabled = true;
  try {
    busy('AI 正在提取属性并批量核验 HSCIQ');
    const data = await api('/api/hs-code/batch-query', json('POST', payload));
    state.hsCode.items = Array.isArray(data.items) ? data.items : [];
    state.hsCode.copyText = data.copy_text || '';
    renderHsBatchSummary(data);
    renderHsBatchResults(state.hsCode.items);
    $('#hsBatchResultsPanel').classList.remove('hidden');
    $('#hsDeclarationText').textContent = state.hsCode.copyText;
    $('#hsDeclarationPanel').classList.remove('hidden');
    toast(data.all_verified ? `已完成 ${data.total} 条商品的 HSCIQ 详情核验` : `已返回 ${data.total} 条结果，部分商品需要复核`, !data.all_verified);
  } catch (error) {
    $('#hsCodeError').textContent = error.status === 429 ? '当前 AI 请求较多，请稍后重试。' : error.message;
  } finally {
    busy('', false);
    button.disabled = false;
  }
});

$('#copyHsDeclaration').addEventListener('click', async event => {
  const text = state.hsCode.copyText || $('#hsDeclarationText').textContent;
  if (!text.trim()) return toast('暂无可复制的批量报关资料', true);
  await copyTextValue(text, '批量报关资料已复制', event.currentTarget);
});
function mercadoValue(value, fallback = '—') {
  if (value === null || value === undefined) return fallback;
  const text = String(value).trim();
  return text || fallback;
}

function mercadoRiskState(value) {
  const risk = String(value || '').toLowerCase();
  return ['clear', 'review', 'blocked'].includes(risk) ? risk : 'review';
}

async function copyTextValue(text, successMessage, buttonElement = null) {
  if (!text) return false;
  let ok = false;
  try {
    await navigator.clipboard.writeText(text);
    ok = true;
  } catch {
    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.style.position = 'fixed';
    textarea.style.opacity = '0';
    document.body.appendChild(textarea);
    textarea.select();
    ok = document.execCommand('copy');
    textarea.remove();
  }
  if (ok) {
    toast(successMessage);
    if (buttonElement) {
      const origHtml = buttonElement.innerHTML;
      buttonElement.classList.add('copy-success');
      buttonElement.innerHTML = '已复制 ✓';
      setTimeout(() => {
        buttonElement.classList.remove('copy-success');
        buttonElement.innerHTML = origHtml;
      }, 1600);
    }
    return true;
  } else {
    toast('复制失败，请手动复制', true);
    return false;
  }
}

function renderMercado(result) {
  const inputs = Array.isArray(result.normalized_inputs) ? result.normalized_inputs : [];
  const keywords = Array.isArray(result.extracted_keywords) ? result.extracted_keywords : [];
  const titles = Array.isArray(result.titles) ? result.titles : [];
  const ficha = Array.isArray(result.ficha_tecnica) ? result.ficha_tecnica : [];
  const compliance = result.compliance || {};
  const customs = result.customs || {};
  const risk = mercadoRiskState(compliance.risk_level);
  const riskLabels = { clear: '规则检查通过', review: '需要人工复核', blocked: '存在阻断风险' };
  const inputCount = inputs.length;
  const flaggedTerms = Array.isArray(compliance.flagged_terms) ? compliance.flagged_terms : [];
  const removedTerms = Array.isArray(compliance.removed_terms) ? compliance.removed_terms : [];
  const warnings = Array.isArray(result.warnings) ? result.warnings : [];
  const complianceWarnings = Array.isArray(compliance.warnings) ? compliance.warnings : [];

  $('#mercadoRiskBadge').className = `mercado-risk-badge ${risk}`;
  $('#mercadoRiskBadge').textContent = riskLabels[risk];
  $('#mercadoInputList').innerHTML = inputs.length ? inputs.map((input, index) => `
    <div class="mercado-input-row"><span>${String(index + 1).padStart(2, '0')}</span><div><strong>${escapeHtml(mercadoValue(input.title))}</strong><small>${escapeHtml(mercadoValue(input.input_type, 'text'))} · ${escapeHtml(mercadoValue(input.source, '直接输入'))}</small></div></div>
  `).join('') : '<p class="mercado-empty">没有可展示的有效输入。</p>';
  $('#mercadoCompliance').innerHTML = [
    `<div class="mercado-compliance-line ${flaggedTerms.length ? 'warning' : 'safe'}"><span>${flaggedTerms.length ? '高风险词' : '风险词检查'}</span><strong>${escapeHtml(flaggedTerms.length ? flaggedTerms.join('、') : '未命中预设风险词')}</strong></div>`,
    `<div class="mercado-compliance-line"><span>已剔除噪声</span><strong>${escapeHtml(removedTerms.length ? removedTerms.join('、') : '品牌 / 型号噪声较少')}</strong></div>`,
    ...[...complianceWarnings, ...warnings].map(message => `<div class="mercado-compliance-line warning"><span>提示</span><strong>${escapeHtml(message)}</strong></div>`),
  ].join('');

  $('#mercadoKeywordMeta').textContent = `${keywords.length} 个共有词 · ${inputCount} 条输入`;
  $('#mercadoKeywordTable').innerHTML = keywords.length ? keywords.map(keyword => `
    <tr><td><strong>${escapeHtml(mercadoValue(keyword.term))}</strong></td><td>${escapeHtml(mercadoValue(keyword.term_cn, '待补充'))}</td><td><span class="mercado-keyword-type">${escapeHtml(mercadoValue(keyword.type, 'ATTRIBUTE'))}</span></td><td><b>${escapeHtml(String(keyword.count || 0))}/${escapeHtml(String(inputCount))}</b></td></tr>
  `).join('') : '<tr><td colspan="4" class="mercado-empty">未提取到跨输入共有词，请补充更多竞品标题或规格。</td></tr>';

  $('#mercadoTitles').innerHTML = titles.length ? titles.map(title => {
    const titleClass = title.valid ? 'valid' : 'review';
    const status = title.valid ? (title.target_met ? '目标区间' : '可发布') : '需复核';
    return `<article class="mercado-title-option ${titleClass}">
      <div class="mercado-title-option-head"><span>${escapeHtml(mercadoValue(title.plan, '方案'))}</span><strong>${escapeHtml(status)}</strong></div>
      <p>${escapeHtml(mercadoValue(title.title_es, '未生成标题'))}</p>
      <div class="mercado-title-option-foot"><span>${escapeHtml(mercadoValue(title.title_cn, '中文翻译待补充'))}</span><small>${escapeHtml(String(title.char_count || 0))} / 60 字符</small><button type="button" class="ghost mercado-copy-title" data-title="${escapeHtml(mercadoValue(title.title_es, ''))}">复制标题</button></div>
    </article>`;
  }).join('') : '<p class="mercado-empty">暂无标题方案。</p>';
  document.querySelectorAll('.mercado-copy-title').forEach(button => button.addEventListener('click', event => copyTextValue(button.dataset.title, '标题已复制', event.currentTarget)));

  $('#mercadoEan').textContent = mercadoValue(result.ean13);
  $('#mercadoFicha').innerHTML = ficha.length ? ficha.map(attribute => `
    <div class="mercado-ficha-row"><span>${escapeHtml(mercadoValue(attribute.key_es))}<small>${escapeHtml(mercadoValue(attribute.key_cn))}</small></span><strong>${escapeHtml(mercadoValue(attribute.value_es))}<small>${escapeHtml(mercadoValue(attribute.value_cn))}</small></strong></div>
  `).join('') : '<p class="mercado-empty">暂无技术属性。</p>';
  $('#mercadoDescriptionEs').textContent = mercadoValue(result.description_es, '暂无墨式西语描述');
  $('#mercadoDescriptionCn').textContent = mercadoValue(result.description_cn, '暂无中文描述');
  $('#mercadoCustomsSource').textContent = customs.verified ? (customs.qualified_for_common_goods ? 'HSCIQ · 普货条件通过' : 'HSCIQ · 需复核') : mercadoValue(customs.source, '未核验');
  $('#mercadoCustoms').innerHTML = [
    ['HS Code', customs.hs_code],
    ['中文品名', customs.name_cn],
    ['English Name', customs.name_en],
    ['Use / 用途', customs.purpose],
    ['Material / 材质', `${mercadoValue(customs.material_cn, '未知')} / ${mercadoValue(customs.material, 'Unknown')}`],
    ['监管条件', customs.regulatory],
    ['检验检疫', customs.inspection],
  ].map(([label, value]) => `<div class="mercado-customs-row"><span>${escapeHtml(label)}</span><strong>${escapeHtml(mercadoValue(value))}</strong></div>`).join('');
  $('#mercadoWarnings').innerHTML = warnings.length ? warnings.map(message => `<li>${escapeHtml(message)}</li>`).join('') : '<li class="safe">基础规则检查未发现阻断项，发布前仍需人工核对。</li>';

  ['#mercadoOverviewPanel', '#mercadoKeywordsPanel', '#mercadoTitlesPanel', '#mercadoAssetsPanel'].forEach(selector => $(selector).classList.remove('hidden'));
}

function mergeMercadoInputLines(lines) {
  const values = [];
  let currentUrl = '';
  const compact = value => value.trim().replace(/\s+/g, '');
  const flushUrl = () => {
    if (currentUrl) values.push(currentUrl);
    currentUrl = '';
  };
  lines.map(value => value.trim()).filter(Boolean).forEach(value => {
    const compactValue = compact(value);
    if (/^https?:\/\//i.test(compactValue)) {
      flushUrl();
      currentUrl = compactValue;
      return;
    }
    if (currentUrl) {
      const isFragment = /^[?#&=]/.test(compactValue)
        || /[&=%]/.test(compactValue)
        || (currentUrl.includes('?') && /[?&][^=]+=$/.test(currentUrl) && /^[a-z0-9]+$/i.test(compactValue));
      if (isFragment) {
        currentUrl += compactValue;
        return;
      }
      flushUrl();
    }
    values.push(value);
  });
  flushUrl();
  return values;
}

function mercadoPayload() {
  return {
    inputs: mergeMercadoInputLines($('#mercadoInputs').value.split(/\r?\n/)),
    custom_specs: {
      capacity: $('#mercadoCapacity').value.trim(),
      material: $('#mercadoMaterial').value.trim(),
      color: $('#mercadoColor').value.trim(),
    },
  };
}

$('#mercadoForm').addEventListener('submit', async event => {
  event.preventDefault();
  $('#mercadoError').textContent = '';
  if (!event.currentTarget.reportValidity()) return;
  const payload = mercadoPayload();
  if (!payload.inputs.length) {
    $('#mercadoError').textContent = '请至少输入一条竞品 URL 或标题';
    return;
  }
  ['#mercadoOverviewPanel', '#mercadoKeywordsPanel', '#mercadoTitlesPanel', '#mercadoAssetsPanel'].forEach(selector => $(selector).classList.add('hidden'));
  const button = $('#mercadoAnalyzeButton');
  button.disabled = true;
  try {
    busy('正在清洗竞品资料、提取共有关键词并生成标题资产');
    const data = await api('/api/mercado/analyze', json('POST', payload));
    state.mercado.result = data;
    state.mercado.copyText = data.copy_text || '';
    renderMercado(data);
    toast(data.compliance?.risk_level === 'clear' ? '标题与资产已生成' : '结果已生成，请先完成合规复核', data.compliance?.risk_level !== 'clear');
  } catch (error) {
    $('#mercadoError').textContent = error.status === 429 ? '当前 AI 请求较多，请稍后重试。' : error.message;
  } finally {
    busy('', false);
    button.disabled = false;
  }
});

$('#copyMercadoResult').addEventListener('click', async event => {
  const text = state.mercado.copyText;
  if (!text) return toast('暂无可复制的 Mercado Libre 结果', true);
  await copyTextValue(text, 'Mercado Libre 结果已复制', event.currentTarget);
});

function mlmWatchValue(value, fallback = '—') {
  if (value === null || value === undefined || String(value).trim() === '') return fallback;
  return String(value).trim();
}

function mlmWatchNumber(value, fallback = '—') {
  if (value === null || value === undefined || value === '') return fallback;
  const number = Number(value);
  return Number.isFinite(number) ? new Intl.NumberFormat('zh-CN').format(number) : fallback;
}

function mlmWatchPrice(value, fallback = '—') {
  if (value === null || value === undefined || value === '') return fallback;
  const number = Number(value);
  return Number.isFinite(number) ? new Intl.NumberFormat('es-MX', { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(number) : fallback;
}

function mlmWatchTrendState(value) {
  const trend = String(value || '').trim();
  if (trend === '上升') return 'up';
  if (trend === '下降') return 'down';
  return 'steady';
}

function mlmWatchTrendLabel(value) {
  const trend = String(value || '').trim();
  return ['上升', '下降', '平稳'].includes(trend) ? trend : '待判断';
}

function mlmWatchMetric(label, previous, current, type) {
  const format = value => type === 'price' ? mlmWatchPrice(value) : mlmWatchNumber(value);
  return `<div class="mlm-watch-metric"><span>${escapeHtml(label)}<small>前期 → 现期</small></span><div><strong>${escapeHtml(format(previous))}</strong><b>→</b><strong>${escapeHtml(format(current))}</strong></div><small>${type === 'price' ? 'MXN 折后价' : '单'}</small></div>`;
}

function renderMlmWatch(result) {
  const links = Array.isArray(result.links) ? result.links : [];
  const benchmark = Number.isInteger(result.benchmark_link_number) ? result.benchmark_link_number : null;
  const trend = mlmWatchTrendLabel(result.overall_trend);
  const trendState = mlmWatchTrendState(result.overall_trend);
  const queue = result.queue || {};
  const warnings = Array.isArray(result.warnings) ? result.warnings : [];
  const sourceIssues = Array.isArray(result.source_issues) ? result.source_issues : [];

  $('#mlmWatchTrendBadge').className = `mlm-watch-trend-badge ${trendState}`;
  $('#mlmWatchTrendBadge').textContent = `整体${trend}`;
  $('#mlmWatchSummary').innerHTML = [
    `<div><span>最值得跟看的标杆</span><strong>${benchmark ? `第 ${benchmark} 条` : '待确立'}</strong><small>${benchmark ? '按当前销量规模与有效前后数据排序' : '缺少当前销量数据'}</small></div>`,
    `<div><span>有效链接</span><strong>${escapeHtml(String(links.length))} 条</strong><small>${escapeHtml(String(links.filter(item => item.status === 'paired').length))} 条完成前后期配对</small></div>`,
    `<div><span>截图并发</span><strong>${escapeHtml(String(queue.concurrency || '—'))} 路</strong><small>${escapeHtml(String(queue.queued_tasks || 0))} 张进入队列</small></div>`,
    `<div><span>分析时间</span><strong>${escapeHtml(mlmWatchValue(result.report_date))}</strong><small>北京时间 · 仅作当前快照</small></div>`,
  ].join('');

  $('#mlmWatchSourceIssues').innerHTML = sourceIssues.length
    ? `<div class="mlm-watch-issue-box"><strong>部分来源未完成解析</strong>${sourceIssues.map(issue => `<span>${escapeHtml(mlmWatchValue(issue.source))}：${escapeHtml(mlmWatchValue(issue.error))}</span>`).join('')}</div>`
    : '';

  $('#mlmWatchResults').innerHTML = links.length ? links.map(item => {
    const previous = item.previous || {};
    const current = item.current || {};
    const stateClass = mlmWatchTrendState(item.trend);
    const status = item.status === 'paired' ? '已配对' : '单期数据';
    const benchmarkClass = benchmark === item.link_number ? ' benchmark' : '';
    const warningItems = Array.isArray(item.warnings) ? item.warnings : [];
    return `<article class="mlm-watch-result-card${benchmarkClass}">
      <header class="mlm-watch-result-head">
        <div class="mlm-watch-result-title"><span>LINK ${String(item.link_number).padStart(2, '0')}</span><h4>第 ${escapeHtml(String(item.link_number))} 条链接</h4><small>${escapeHtml(mlmWatchValue(item.mlm_id, 'MLM 编号未识别'))}</small></div>
        <div class="mlm-watch-result-badges">${benchmark === item.link_number ? '<b class="mlm-watch-benchmark">表现最佳</b>' : ''}<b class="mlm-watch-status">${escapeHtml(status)}</b><b class="mlm-watch-trend ${stateClass}">${escapeHtml(mlmWatchTrendLabel(item.trend))}</b></div>
      </header>
      <div class="mlm-watch-metrics">
        ${mlmWatchMetric('7 天销量', previous.sales_7d, current.sales_7d, 'sales')}
        ${mlmWatchMetric('30 天销量', previous.sales_30d, current.sales_30d, 'sales')}
        ${mlmWatchMetric('折后价格', previous.price_mxn, current.price_mxn, 'price')}
      </div>
      <div class="mlm-watch-result-foot"><span>${escapeHtml(mlmWatchValue(item.pair_note))}</span><strong>${item.data_complete ? '数据完整' : '数据待补充'}</strong></div>
      ${warningItems.length ? `<ul class="mlm-watch-inline-warnings">${warningItems.map(message => `<li>${escapeHtml(message)}</li>`).join('')}</ul>` : ''}
    </article>`;
  }).join('') : '<p class="mlm-watch-empty">没有可展示的有效 MLM 数据，请补充截图中的编号和插件指标。</p>';

  $('#mlmWatchReportText').textContent = mlmWatchValue(result.report, '暂无标准化盯盘报告');
  $('#mlmWatchWarnings').innerHTML = warnings.length
    ? `<h4>复核提示</h4><ul>${warnings.map(message => `<li>${escapeHtml(message)}</li>`).join('')}</ul>`
    : '<p class="mlm-watch-safe">基础结构化检查完成；发布或跟卖前请复核原始截图、价格币种和账号权限。</p>';
  $('#mlmWatchOverviewPanel').classList.remove('hidden');
  $('#mlmWatchReportPanel').classList.remove('hidden');
}

const MLM_WATCH_TASK_STATUS_LABELS = {
  queued: '排队中',
  running: '分析中',
  completed: '已完成',
  failed: '分析失败',
};

function renderMlmWatchTaskList() {
  const tasks = Array.isArray(state.mlmWatch.tasks) ? state.mlmWatch.tasks : [];
  const activeCount = tasks.filter(task => ['queued', 'running'].includes(task.status)).length;
  $('#mlmWatchTasksMeta').textContent = tasks.length
    ? `${activeCount ? `${activeCount} 个任务处理中 · ` : ''}共 ${tasks.length} 个任务`
    : '自动刷新任务状态';
  if (!tasks.length) {
    $('#mlmWatchTaskList').innerHTML = '<p class="empty-state">暂无盯盘任务，提交截图后任务会出现在这里。</p>';
    return;
  }
  const shown = filterWatchTasks(tasks, $('#watchTaskSearch')?.value || '', $('#watchTaskStatus')?.value || 'all');
  $('#mlmWatchTasksMeta').textContent += ` · 筛选 ${shown.length} 个`;
  $('#mlmWatchTaskList').innerHTML = shown.length ? shown.map(task => {
    const status = MLM_WATCH_TASK_STATUS_LABELS[task.status] || task.status || '未知状态';
    const selected = task.id === state.mlmWatch.selectedTaskId;
    const detail = task.status === 'failed'
      ? mlmWatchValue(task.error, '后台分析失败')
      : `${task.screenshot_count || 0} 张截图 · ${formatDisplayDateTime(task.created_at)}`;
    return `<button type="button" class="mlm-watch-task-item ${escapeHtml(task.status || '')}${selected ? ' selected' : ''}" data-mlm-task-id="${escapeHtml(task.id)}" role="listitem" aria-pressed="${selected ? 'true' : 'false'}">
      <span class="mlm-watch-task-status"><i></i>${escapeHtml(status)}</span>
      <strong>${escapeHtml(String(task.id || '').slice(0, 8))}</strong>
      <small>${escapeHtml(detail)}</small>
      ${task.result_available ? '<em>点击查看结果</em>' : ''}
    </button>`;
  }).join('') : '<p class="empty-state">没有匹配任务，请调整关键词或状态；原有任务和报告仍保留。</p>';
}

function clearMlmWatchResult() {
  state.mlmWatch.selectedTaskId = '';
  state.mlmWatch.result = null;
  state.mlmWatch.copyText = '';
  for (const id of ['mlmWatchTaskDetail', 'mlmWatchSummary', 'mlmWatchSourceIssues', 'mlmWatchResults', 'mlmWatchReportText', 'mlmWatchWarnings', 'mlmWatchTrendBadge']) {
    $(`#${id}`).textContent = '';
  }
  $('#mlmWatchOverviewPanel').classList.add('hidden');
  $('#mlmWatchReportPanel').classList.add('hidden');
}

function clearExpiredMlmWatchTasks(now = Date.now()) {
  const expired = state.mlmWatch.tasks.filter(task => ['completed', 'failed'].includes(task.status) && Date.parse(task.expires_at) <= now);
  if (!expired.length) return;
  const ids = new Set(expired.map(task => task.id));
  state.mlmWatch.tasks = state.mlmWatch.tasks.filter(task => !ids.has(task.id));
  if (ids.has(state.mlmWatch.selectedTaskId)) clearMlmWatchResult();
  renderMlmWatchTaskList();
}

function scheduleMlmWatchExpiry() {
  clearTimeout(state.mlmWatch.expiryTimer);
  clearExpiredMlmWatchTasks();
  const deadlines = state.mlmWatch.tasks.filter(task => ['completed', 'failed'].includes(task.status)).map(task => Date.parse(task.expires_at)).filter(Number.isFinite);
  if (!deadlines.length) return;
  state.mlmWatch.expiryTimer = setTimeout(() => {
    clearExpiredMlmWatchTasks(); scheduleMlmWatchExpiry();
  }, Math.min(2147483647, Math.max(0, Math.min(...deadlines) - Date.now()) + 20));
}

document.addEventListener('visibilitychange', () => {
  if (!document.hidden) scheduleMlmWatchExpiry();
});

function stopMlmWatchTaskPolling() {
  clearInterval(state.mlmWatch.taskPollTimer);
  state.mlmWatch.taskPollTimer = null;
}

function ensureMlmWatchTaskPolling() {
  const hasActiveTask = state.mlmWatch.tasks.some(task => ['queued', 'running'].includes(task.status));
  if (!hasActiveTask || state.mlmWatch.taskPollTimer) return;
  state.mlmWatch.taskPollTimer = setInterval(() => {
    loadMlmWatchTasks().catch(error => console.warn('刷新 MLM 盯盘任务失败', error));
  }, 2500);
}

async function loadMlmWatchTasks() {
  if (state.mlmWatch.taskPolling) return;
  state.mlmWatch.taskPolling = true;
  try {
    const owner = state.username;
    const data = await api('/api/mlm-watch/tasks');
    if (owner !== state.username) return;
    clearExpiredMlmWatchTasks();
    state.mlmWatch.tasks = Array.isArray(data.tasks) ? data.tasks : [];
    if (state.mlmWatch.result && !state.mlmWatch.tasks.some(task => task.id === state.mlmWatch.selectedTaskId)) clearMlmWatchResult();
    scheduleMlmWatchExpiry();
    renderMlmWatchTaskList();
    if (state.mlmWatch.tasks.some(task => ['queued', 'running'].includes(task.status))) {
      ensureMlmWatchTaskPolling();
    } else {
      stopMlmWatchTaskPolling();
    }
  } finally {
    state.mlmWatch.taskPolling = false;
  }
}

function renderMlmWatchTaskDetail(task) {
  const node = $('#mlmWatchTaskDetail');
  if (!task) {
    node.innerHTML = '';
    return;
  }
  const status = MLM_WATCH_TASK_STATUS_LABELS[task.status] || task.status || '未知状态';
  const timing = task.finished_at || task.started_at || task.created_at;
  if (task.status === 'failed') {
    node.innerHTML = `<div class="mlm-watch-task-detail-card failed"><strong>${escapeHtml(status)}</strong><span>${escapeHtml(mlmWatchValue(task.error, '后台分析失败，请稍后重试。'))}</span></div>`;
    return;
  }
  if (task.status !== 'completed' || !task.result) {
    node.innerHTML = `<div class="mlm-watch-task-detail-card"><strong>${escapeHtml(status)}</strong><span>${escapeHtml(task.status === 'queued' ? '任务已进入后台队列，页面可以继续提交下一批截图。' : '正在提取截图指标，请稍候。')}</span><small>${escapeHtml(formatDisplayDateTime(timing))}</small></div>`;
    return;
  }
  node.innerHTML = `<div class="mlm-watch-task-detail-card completed"><strong>已完成</strong><span>结果已载入下方指标和报告面板。</span><small>${escapeHtml(formatDisplayDateTime(timing))}</small></div>`;
}

async function openMlmWatchTask(taskId) {
  clearMlmWatchResult();
  state.mlmWatch.selectedTaskId = taskId;
  renderMlmWatchTaskList();
  $('#mlmWatchTaskDetail').innerHTML = '<div class="mlm-watch-task-detail-card"><strong>正在读取任务结果</strong><span>请稍候…</span></div>';
  $('#mlmWatchOverviewPanel').classList.add('hidden');
  $('#mlmWatchReportPanel').classList.add('hidden');
  try {
    const data = await api(`/api/mlm-watch/tasks/${encodeURIComponent(taskId)}`);
    if (state.mlmWatch.selectedTaskId !== taskId) return;
    const task = data.task || {};
    state.mlmWatch.tasks = state.mlmWatch.tasks.map(item => item.id === taskId ? { ...item, expires_at: task.expires_at, status: task.status } : item);
    scheduleMlmWatchExpiry();
    if (state.mlmWatch.selectedTaskId !== taskId) return;
    renderMlmWatchTaskDetail(task);
    if (task.status === 'completed' && task.result) {
      state.mlmWatch.result = task.result;
      state.mlmWatch.copyText = task.result.report || '';
      renderMlmWatch(task.result);
    } else {
      state.mlmWatch.result = null;
      state.mlmWatch.copyText = '';
      $('#mlmWatchOverviewPanel').classList.add('hidden');
      $('#mlmWatchReportPanel').classList.add('hidden');
    }
  } catch (error) {
    if (state.mlmWatch.selectedTaskId === taskId) $('#mlmWatchTaskDetail').innerHTML = `<div class="mlm-watch-task-detail-card failed"><strong>读取失败</strong><span>${escapeHtml(error.message)}</span></div>`;
  }
}


const MLM_WATCH_MAX_FILES = 10;
const MLM_WATCH_MAX_FILE_BYTES = 8 * 1024 * 1024;
const MLM_WATCH_IMAGE_TYPES = new Set(['image/png', 'image/jpeg', 'image/webp']);

function mlmWatchFileKey(file) {
  return [file.name, file.size, file.lastModified, file.type].join('|');
}

function isMlmWatchImage(file) {
  return MLM_WATCH_IMAGE_TYPES.has(String(file.type || '').toLowerCase()) || /\.(png|jpe?g|webp)$/i.test(file.name || '');
}

function setMlmWatchFileInput(files) {
  try {
    if (typeof DataTransfer !== 'function') return;
    const transfer = new DataTransfer();
    files.forEach(file => transfer.items.add(file));
    $('#mlmWatchFiles').files = transfer.files;
  } catch {
    // The application still submits state.mlmWatch.files when DataTransfer is unavailable.
  }
}

function setMlmWatchPasteStatus(message = '', isError = false) {
  const status = $('#mlmWatchPasteStatus');
  status.textContent = message;
  status.classList.toggle('error', isError);
}

let mlmWatchPreviewUrls = [];
let mlmWatchClipboardReading = false;

function setMlmWatchUploadLocked(locked) {
  $('#mlmWatchFiles').disabled = locked;
  $('#mlmWatchPasteZone').disabled = locked;
  renderMlmWatchFiles();
}

function changeMlmWatchFile(index, direction = 0) {
  if ($('#mlmWatchAnalyzeButton').disabled) return;
  const files = [...state.mlmWatch.files];
  if (!Number.isInteger(index) || index < 0 || index >= files.length) return;
  if (direction) {
    const next = index + direction;
    if (next < 0 || next >= files.length) return;
    [files[index], files[next]] = [files[next], files[index]];
  } else {
    const [removed] = files.splice(index, 1);
    state.mlmWatch.pastedFiles = state.mlmWatch.pastedFiles.filter(file => mlmWatchFileKey(file) !== mlmWatchFileKey(removed));
  }
  state.mlmWatch.files = files;
  setMlmWatchFileInput(files);
  renderMlmWatchFiles();
  setMlmWatchPasteStatus(`${direction ? '已调整' : '已移除'} · ${files.length} 张`);
  const focusIndex = Math.min(direction ? index + direction : index, files.length - 1);
  document.querySelector(`#mlmWatchFileList [data-file-index="${focusIndex}"][data-file-move="${direction}"]`)?.focus();
}

function renderMlmWatchFiles() {
  mlmWatchPreviewUrls.forEach(url => URL.revokeObjectURL(url));
  mlmWatchPreviewUrls = [];
  const pastedKeys = new Set(state.mlmWatch.pastedFiles.map(mlmWatchFileKey));
  const files = state.mlmWatch.files;
  const locked = $('#mlmWatchAnalyzeButton').disabled;
  $('#mlmWatchFileList').innerHTML = files.length
    ? files.map((file, index) => {
      const url = URL.createObjectURL(file);
      mlmWatchPreviewUrls.push(url);
      const pasted = pastedKeys.has(mlmWatchFileKey(file));
      return `<div class="mlm-screenshot-card"><img src="${escapeHtml(url)}" alt="第 ${index + 1} 张截图预览"><div class="mlm-screenshot-info"><strong title="${escapeHtml(file.name)}">${index + 1}. ${escapeHtml(file.name || 'screenshot.png')}</strong><small>第 ${Math.floor(index / 2) + 1} 组 · ${index % 2 ? '新版' : '旧版'} · ${pasted ? '粘贴' : '文件'} · ${(file.size / 1048576).toFixed(2)} MB</small><div class="mlm-screenshot-actions"><button type="button" class="ghost" data-file-index="${index}" data-file-move="-1" aria-label="前移第 ${index + 1} 张截图" ${locked || index === 0 ? 'disabled' : ''}>前移</button><button type="button" class="ghost" data-file-index="${index}" data-file-move="1" aria-label="后移第 ${index + 1} 张截图" ${locked || index === files.length - 1 ? 'disabled' : ''}>后移</button><button type="button" class="danger" data-file-index="${index}" data-file-move="0" aria-label="移除第 ${index + 1} 张截图" ${locked ? 'disabled' : ''}>移除</button></div></div></div>`;
    }).join('')
    : '<span class="empty">尚未选择或粘贴截图；选择文件和粘贴均会追加，可逐张移除或调整顺序。</span>';
  $('#mlmWatchFileList').querySelectorAll('[data-file-index]').forEach(button => button.addEventListener('click', () => {
    changeMlmWatchFile(Number(button.dataset.fileIndex), Number(button.dataset.fileMove));
  }));
}

function addMlmWatchFiles(rawFiles, source = 'select') {
  if ($('#mlmWatchAnalyzeButton').disabled) { setMlmWatchPasteStatus('正在提交当前截图，请等待提交完成后再添加。', true); return; }
  const files = [...rawFiles].filter(Boolean);
  const pastedFiles = [...state.mlmWatch.pastedFiles];
  const nextFiles = [...state.mlmWatch.files];
  const seen = new Set(nextFiles.map(mlmWatchFileKey));
  const issues = [];
  let added = 0;

  for (const file of files) {
    if (!isMlmWatchImage(file)) {
      issues.push(`${file.name || '文件'}不是支持的图片格式`);
      continue;
    }
    if (file.size > MLM_WATCH_MAX_FILE_BYTES) {
      issues.push(`${file.name || '图片'}超过 8 MB`);
      continue;
    }
    if (seen.has(mlmWatchFileKey(file))) continue;
    if (nextFiles.length >= MLM_WATCH_MAX_FILES) {
      issues.push(`最多提交 ${MLM_WATCH_MAX_FILES} 张截图`);
      break;
    }
    nextFiles.push(file);
    seen.add(mlmWatchFileKey(file));
    if (source === 'paste') pastedFiles.push(file);
    added += 1;
  }

  state.mlmWatch.pastedFiles = source === 'paste' ? pastedFiles : state.mlmWatch.pastedFiles;
  state.mlmWatch.files = nextFiles;
  setMlmWatchFileInput(nextFiles);
  renderMlmWatchFiles();
  if (issues.length) {
    setMlmWatchPasteStatus(issues.join('；'), true);
  } else if (added) {
    setMlmWatchPasteStatus(`已追加 ${added} 张截图，当前共 ${nextFiles.length} 张；可逐张移除或调整顺序。`);
  } else {
    setMlmWatchPasteStatus('没有新增截图，重复文件已跳过。');
  }
}

function handleMlmWatchPaste(event) {
  const imageFiles = [...(event.clipboardData?.items || [])]
    .filter(item => item.kind === 'file' && String(item.type || '').startsWith('image/'))
    .map(item => item.getAsFile())
    .filter(Boolean)
    .map((file, index) => {
      if (file.name) return file;
      const extension = String(file.type || 'image/png').split('/')[1] || 'png';
      return new File([file], `pasted-image-${Date.now()}-${index}.${extension}`, {
        type: file.type || 'image/png',
        lastModified: Date.now(),
      });
    });
  if (!imageFiles.length) return;
  event.preventDefault();
  addMlmWatchFiles(imageFiles, 'paste');
}

$('#mlmWatchFiles').addEventListener('change', event => addMlmWatchFiles(event.target.files, 'select'));
$('#mlmWatchForm').addEventListener('paste', handleMlmWatchPaste);
$('#mlmWatchPasteZone').addEventListener('click', async event => {
  const button = event.currentTarget;
  if (!navigator.clipboard?.read) {
    setMlmWatchPasteStatus('请在此处按 Ctrl+V 或 ⌘+V 粘贴截图。');
    return;
  }
  button.disabled = true;
  mlmWatchClipboardReading = true;
  setMlmWatchPasteStatus('正在读取剪贴板图片…');
  try {
    const items = await navigator.clipboard.read();
    const files = [];
    for (const item of items) {
      const type = item.types.find(value => MLM_WATCH_IMAGE_TYPES.has(value));
      if (!type) continue;
      const blob = await item.getType(type);
      files.push(new File([blob], `clipboard-${Date.now()}-${files.length}.${type.split('/')[1]}`, { type }));
    }
    if (files.length) addMlmWatchFiles(files, 'paste');
    else setMlmWatchPasteStatus('剪贴板没有支持的图片，请先复制截图再粘贴。', true);
  } catch {
    setMlmWatchPasteStatus('浏览器未允许直接读取，请在此处按 Ctrl+V 或 ⌘+V。');
  } finally {
    mlmWatchClipboardReading = false;
    button.disabled = $('#mlmWatchAnalyzeButton').disabled;
    if (!button.disabled) button.focus();
  }
});
renderMlmWatchFiles();

$('#mlmWatchForm').addEventListener('submit', async event => {
  event.preventDefault();
  $('#mlmWatchError').textContent = '';
  if (!event.currentTarget.reportValidity()) return;
  if (mlmWatchClipboardReading) { setMlmWatchPasteStatus('请等待剪贴板图片读取完成再提交。', true); return; }
  const files = state.mlmWatch.files;
  if ($('#mlmWatchAnalyzeButton').disabled) return;
  if (!files.length) {
    $('#mlmWatchError').textContent = '请至少选择或粘贴一张竞品截图';
    return;
  }
  const formData = new FormData();
  files.forEach(file => formData.append('screenshots', file, file.name || 'screenshot.png'));
  const button = $('#mlmWatchAnalyzeButton');
  button.disabled = true;
  setMlmWatchUploadLocked(true);
  $('#mlmWatchOverviewPanel').classList.add('hidden');
  $('#mlmWatchReportPanel').classList.add('hidden');
  try {
    setMlmWatchPasteStatus('正在上传截图并提交后台任务…');
    const data = await api('/api/mlm-watch/tasks', { method: 'POST', body: formData });
    const task = data.task || {};
    state.mlmWatch.selectedTaskId = task.id || '';
    state.mlmWatch.result = null;
    state.mlmWatch.copyText = '';
    state.mlmWatch.files = [];
    state.mlmWatch.pastedFiles = [];
    $('#mlmWatchFiles').value = '';
    setMlmWatchFileInput([]);
    renderMlmWatchFiles();
    renderMlmWatchTaskList();
    await loadMlmWatchTasks();
    ensureMlmWatchTaskPolling();
    setMlmWatchPasteStatus('任务已提交，可继续选择下一批截图；当前分析会在后台运行。');
    toast('盯盘任务已提交，可继续提交下一批截图');
  } catch (error) {
    $('#mlmWatchError').textContent = error.status === 429 ? '后台盯盘任务较多，请稍后重试。' : error.message;
  } finally {
    button.disabled = false;
    setMlmWatchUploadLocked(false);
  }
});

$('#mlmWatchTaskList').addEventListener('click', event => {
  const button = event.target.closest('[data-mlm-task-id]');
  if (button) openMlmWatchTask(button.dataset.mlmTaskId);
});

$('#copyMlmWatchReport').addEventListener('click', async event => {
  clearExpiredMlmWatchTasks();
  const text = state.mlmWatch.copyText || $('#mlmWatchReportText').textContent;
  if (!text.trim()) return toast('暂无可复制的盯盘报告', true);
  await copyTextValue(text, '盯盘报告已复制', event.currentTarget);
});

function initRouteHistoryEnhancements() {
  const modal = $('#routeHistoryModal');
  modal?.addEventListener('click', event => {
    if (event.target === modal) {
      modal.close();
    }
  });

  $('#copyRouteHistoryBtn')?.addEventListener('click', async event => {
    const meta = $('#routeHistoryMeta')?.textContent || '';
    const items = Array.from(document.querySelectorAll('#routeHistoryList li')).map(li => {
      const time = li.querySelector('time')?.textContent || '';
      const strong = li.querySelector('strong')?.textContent || '';
      const small = li.querySelector('small')?.textContent || '';
      return `[${time}] ${strong} ${small}`.trim();
    });
    if (!items.length) {
      toast('暂无轨迹可复制', true);
      return;
    }
    const text = `${meta}\n\n物流轨迹：\n` + items.join('\n');
    await copyTextValue(text, '路由轨迹已复制', event.currentTarget);
  });
}

initImageHoverPreview();
initRouteHistoryEnhancements();
function filterWatchTasks(tasks, query, status) {
  const needle = query.trim().toLowerCase();
  return tasks.filter(task => (status === 'all' || task.status === status) && (!needle ||
    [task.id, task.error, formatDisplayDateTime(task.created_at)].some(value => String(value || '').toLowerCase().includes(needle))));
}

function recentRouteRange(days, now = new Date()) {
  const end = new Date(now.getTime() + 8 * 3600000).toISOString().slice(0, 10);
  return [new Date(Date.parse(`${end}T00:00:00Z`) - (days - 1) * 86400000).toISOString().slice(0, 10), end];
}

function renderFilterSummary() {
  const bar = $('#activeRouteFilters');
  if (!bar) return;
  bar.replaceChildren();
  const labels = { waybillFilter: '运单 / 入仓号', productFilter: '品名 / SKU', statusFilter: '抓取状态', routeStatusFilter: '路由状态', carrierFilter: '物流商' };
  for (const [id, label] of Object.entries(labels)) {
    const input = $(`#${id}`);
    if (!input.value || input.value === 'all') continue;
    const value = input.tagName === 'SELECT' ? input.selectedOptions[0].textContent : input.value;
    const button = document.createElement('button');
    button.type = 'button'; button.className = 'ghost filter-chip';
    button.textContent = `${label}：${value} ×`; button.title = `移除此条件：${value}`;
    button.addEventListener('click', () => {
      input.value = input.tagName === 'SELECT' ? 'all' : '';
      input.dispatchEvent(new Event(input.tagName === 'SELECT' || input.type === 'date' ? 'change' : 'input', { bubbles: true }));
      input.focus();
    });
    bar.append(button);
  }
  if (state.routeDateFrom || state.routeDateTo) {
    const button = document.createElement('button');
    button.type = 'button'; button.className = 'ghost filter-chip';
    const from = state.routeDateFrom, to = state.routeDateTo;
    button.textContent = `路由日期：${from === to ? from : `${from} 至 ${to}`} ×`;
    button.title = '清空日期筛选';
    button.addEventListener('click', () => {
      state.routeDateFrom = ''; state.routeDateTo = '';
      syncRouteDateBounds(); resetPageAndRender(); $('#routeDateButton').focus();
    });
    bar.append(button);
  }
  if (!bar.childElementCount) bar.textContent = '未限制条件 · 输入即筛选，不会触发抓取';
  $('#clearFilters').disabled = !hasRouteFilters();
}

function initConvenienceControls() {
  $('#settingsPage').addEventListener('input', event => {
    $('#settingsPage').dataset.draftOwner = state.username;
    const section = event.target.closest('.settings-card');
    if (section) { section.dataset.draftOwner = state.username; section.dataset.draftRevision = String(Number(section.dataset.draftRevision || 0) + 1); }
  });
  const settingsTools = document.createElement('div');
  settingsTools.className = 'convenience-tools';
  settingsTools.innerHTML = '<small>切页保留 · 刷新丢弃</small><button type="button" class="ghost">重新读取设置</button>';
  $('#settingsPage').prepend(settingsTools);
  settingsTools.querySelector('button').addEventListener('click', async event => {
    if ($('#settingsPage').dataset.draftOwner === state.username && !confirm('重新读取会覆盖当前未保存的设置输入，是否继续？')) return;
    const button = event.currentTarget; button.disabled = true;
    document.querySelectorAll('#settingsPage [data-draft-owner]').forEach(el => { delete el.dataset.draftOwner; });
    delete $('#settingsPage').dataset.draftOwner;
    try { await loadSettings(); toast('设置已重新读取'); }
    catch (error) { toast(error.message, true); }
    finally { button.disabled = false; }
  });
  const homeTools = document.createElement('div');
  homeTools.className = 'convenience-tools';
  homeTools.innerHTML = '<button type="button" class="secondary" data-route-status="all">查看全部运单</button><button type="button" class="ghost" data-route-status="failed">查看抓取失败</button>';
  $('#dashboardPage').prepend(homeTools);
  homeTools.querySelectorAll('button').forEach(button => {
    button.title = '重置其他筛选，进入路由明细；不会发起抓取';
    button.addEventListener('click', () => {
      $('#clearFilters').click(); $('#statusFilter').value = button.dataset.routeStatus;
      $('#statusFilter').dispatchEvent(new Event('change', { bubbles: true })); switchPage('routes');
    });
  });
  const feedback = document.createElement('small');
  feedback.id = 'requestFeedback'; feedback.className = 'request-feedback';
  $('#pageTitle').after(feedback);
  const tools = document.createElement('div');
  tools.className = 'convenience-tools';
  tools.innerHTML = '<span>路由日期：</span><button type="button" class="ghost" data-recent="1">今天</button><button type="button" class="ghost" data-recent="7">近7天</button><button type="button" class="ghost" data-recent="30">近30天</button><button type="button" class="ghost" id="selectVisiblePage">选择本页</button><button type="button" class="ghost" id="clearSelection">取消全部选择</button><button type="button" class="secondary" id="copySelectedWaybills">复制选中运单</button>';
  $('.filter-bar').after(tools);
  const summary = document.createElement('div');
  summary.id = 'activeRouteFilters'; summary.className = 'convenience-tools active-filter-summary'; tools.after(summary);
  $('#pageSummary').setAttribute('role', 'status');
  tools.querySelectorAll('[data-recent]').forEach(button => button.addEventListener('click', () => {
    [state.routeDateFrom, state.routeDateTo] = recentRouteRange(Number(button.dataset.recent));
    $('#routeDateFrom').value = state.routeDateFrom; $('#routeDateTo').value = state.routeDateTo;
    syncRouteDateBounds(); resetPageAndRender();
  }));
  $('#selectVisiblePage').addEventListener('click', () => { pageRows().rows.forEach(row => state.selected.add(row.id)); render(); });
  $('#clearSelection').addEventListener('click', () => { state.selected.clear(); render(); });
  $('#copySelectedWaybills').addEventListener('click', event => {
    const values = state.rows.filter(row => state.selected.has(row.id)).map(row => row.waybill);
    if (!values.length) { toast('请先选择运单', true); return; }
    copyTextValue(values.join('\n'), `已复制 ${values.length} 个运单号`, event.currentTarget);
  });
  const taskFilters = document.createElement('div');
  taskFilters.className = 'convenience-tools';
  taskFilters.innerHTML = '<label>查找任务<input id="watchTaskSearch" type="search" placeholder="任务编号 / 日期 / 错误关键词"></label><label>任务状态<select id="watchTaskStatus"><option value="all">全部</option><option value="queued">排队中</option><option value="running">分析中</option><option value="completed">已完成</option><option value="failed">失败</option></select></label><button type="button" class="ghost" id="clearWatchFilters">清空任务筛选</button>';
  $('#mlmWatchTaskList').before(taskFilters);
  $('#watchTaskSearch').addEventListener('input', renderMlmWatchTaskList);
  $('#watchTaskStatus').addEventListener('change', renderMlmWatchTaskList);
  $('#clearWatchFilters').addEventListener('click', () => { $('#watchTaskSearch').value = ''; $('#watchTaskStatus').value = 'all'; renderMlmWatchTaskList(); });
  for (const id of ['hsProductInput', 'mercadoInputs', 'pasteText']) {
    const input = $(`#${id}`), counter = document.createElement('small');
    counter.className = 'input-count';
    const refresh = () => { counter.textContent = `${input.value.split(/\r?\n/).filter(line => line.trim()).length} 个非空行 · ${input.value.length}${input.maxLength > 0 ? ` / ${input.maxLength}` : ''} 字符`; };
    input.after(counter); input.addEventListener('input', refresh); refresh();
  }
  const shortcuts = {
    hsCodePage: [['hsCodeForm', '输入'], ['hsBatchSummaryPanel', '摘要'], ['hsBatchResultsPanel', '编码详情'], ['hsDeclarationPanel', '申报文本']],
    mercadoPage: [['mercadoForm', '输入'], ['mercadoKeywordsPanel', '关键词'], ['mercadoTitlesPanel', '标题'], ['mercadoAssetsPanel', '上架资料']],
    mlmWatchPage: [['mlmWatchForm', '截图输入'], ['mlmWatchTasksPanel', '任务'], ['mlmWatchOverviewPanel', '指标'], ['mlmWatchReportPanel', '报告']],
    settingsPage: [['automationSettings','计划'],['modelSettingsForm','模型'],['createUserForm','用户'],['logisticsControlSettings','物流账号']],
  };
  for (const [page, targets] of Object.entries(shortcuts)) {
    const nav = document.createElement('nav'); nav.className = 'convenience-tools section-shortcuts'; nav.setAttribute('aria-label', '本页快捷定位');
    for (const [id, label] of targets) {
      const target = $(`#${id}`), button = document.createElement('button');
      button.type = 'button'; button.className = 'ghost'; button.textContent = label;
      button.addEventListener('click', () => {
        target.setAttribute('tabindex', '-1'); target.focus({ preventScroll: true }); target.scrollIntoView({ block: 'start' });
      });
      const sync = () => { button.disabled = target.classList.contains('hidden'); };
      new MutationObserver(sync).observe(target, { attributes: true, attributeFilter: ['class'] }); sync(); nav.append(button);
    }
    $(`#${page}`).prepend(nav);
  }
  renderFilterSummary();
}

initRouteCalendar();
initConvenienceControls();
document.querySelectorAll('[data-close-history]').forEach(button=>button.onclick=()=>$('#routeHistoryModal').close());
$('#recycle').addEventListener('toggle',async()=>{
 if(!$('#recycle').open)return;
 try {
   const items=await api('/api/restore');
   $('#removedRows').replaceChildren(...items.map(item=>{
     const row=document.createElement('p'), button=document.createElement('button');
     button.textContent='恢复';button.type='button';button.className='ghost';
     button.onclick=async()=>{try{await api('/api/restore',json('POST',{ids:[item.id]})); row.remove(); await Promise.all([loadRows(),loadDashboard()]);}catch(err){toast(err.message,true)}};
     row.append(item.waybill+' ',button);return row;
   }));
   if(!items.length)$('#removedRows').textContent='暂无移除记录';
 }catch(err){toast(err.message,true)}
});
boot();
