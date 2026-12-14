export const domains = { commerce: '选品与上架', studio: 'AI 视觉工坊', logistics: '头程物流' };
export const statuses = { running: '进行中', queued: '排队中', failed: '失败', completed: '已完成' };

export function selectTasks(rows, domain, status, query) {
  const term = query.trim().toLowerCase();
  return rows.filter(row => (!domain || row.domain === domain)
    && (!status || row.status === status)
    && (!term || (row.title + ' #' + row.id).toLowerCase().includes(term)));
}
