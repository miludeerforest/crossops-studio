export const stages = {
  pending: '暂无路由', signed: '已签收', counting: '拆柜清点', to_book: '待约仓',
  booked: '可预约 / 已约仓', pickup: '提柜', departed: '已起运', port: '到港',
  warehouse: '到仓', other: '其他',
};

// Preserve the SOP precedence when a single event contains multiple milestones.
export function stage(info) {
  const text = info.replace(/\s+/g, '');
  if (!text || /等待更新路由信息|暂无路由|未获取/.test(text)) return 'pending';
  if (/签收|妥投|已收货/.test(text)) return 'signed';
  if (/等待拆柜清点|等待清点|待清点|拆柜清点/.test(text)) return 'counting';
  if (/待约仓|等待约仓/.test(text)) return 'to_book';
  if (/清点上架/.test(text)) return /可以预约|可预约|约仓时间|已约仓|已预约|约仓成功|已安排仓位/.test(text) ? 'booked' : 'to_book';
  if (/提柜/.test(text)) return 'pickup';
  if (/起运|开船|离港|已发运|运输中/.test(text)) return 'departed';
  if (/到港|港口/.test(text)) return 'port';
  if (/到仓|入仓|海外仓|仓库/.test(text)) return 'warehouse';
  return 'other';
}

export function routeDate(row) {
  const full = /^\s*(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})/;
  const date = row.route_time.match(full) || row.route_info.match(full);
  const short = row.route_info.match(/^\s*(\d{1,2})\s*[./月-]\s*(\d{1,2})/);
  if (!date && !short) return '';
  const year = date?.[1] || row.route_time.match(/^\d{4}/)?.[0] || row.updated_at.match(/^\d{4}/)?.[0];
  if (!year) return '';
  return [year, (date?.[2] || short[1]).padStart(2, '0'), (date?.[3] || short[2]).padStart(2, '0')].join('-');
}

export function filterShipments(rows, filters) {
  const tokens = [...new Set((filters.bills || '').toLowerCase().split(/[\s,，;；]+/).filter(Boolean))];
  const product = (filters.product || '').trim().toLowerCase();
  const groups = Array.from({ length: tokens.length || 1 }, () => []);
  for (const row of rows) {
    if (filters.carrier && row.carrier_code !== filters.carrier) continue;
    if (filters.status && row.status !== filters.status) continue;
    if (filters.stage && stage(row.route_info) !== filters.stage) continue;
    if (filters.from || filters.to) {
      const date = routeDate(row);
      if (!date || (filters.from && date < filters.from) || (filters.to && date > filters.to)) continue;
    }
    if (product && ![row.product_name, row.product_sku].some(v => v.toLowerCase().includes(product))) continue;
    const bill = row.waybill.toLowerCase();
    const inbound = row.inbound_number.toLowerCase();
    const rank = tokens.length ? tokens.findIndex(t => bill.includes(t) || inbound.includes(t)) : 0;
    if (rank >= 0) groups[rank].push(row);
  }
  return groups.flat();
}
