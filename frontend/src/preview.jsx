// Standalone review build only. This file is not imported by the production entry.
import React from 'react';
import { createRoot } from 'react-dom/client';
import { Workspace } from './Workspace.jsx';

const now = Date.now();
const jobs = [
  ['studio', '保温杯 · 竖版商品短片', 'running'],
  ['logistics', '深圳 → 曼萨尼约 · 路由更新', 'completed'],
  ['commerce', 'MLM · 咖啡器具竞品对比', 'running'],
  ['studio', '旅行收纳包 · 白底主图', 'queued'],
  ['logistics', '入仓单 MX-1226 · 路由更新', 'failed'],
  ['commerce', 'ML · 便携榨汁杯西语标题', 'completed'],
  ['studio', '咖啡滤杯 · 场景图', 'completed'],
  ['commerce', '硅胶餐垫 · HS 编码核验', 'queued'],
  ['logistics', '上海 → 韦拉克鲁斯 · 路由更新', 'completed'],
].map(([domain, title, status], index) => ({
  id: String(1248 - index), updated: now - (index + 1) ** 2 * 60000, domain, title, status,
}));

createRoot(document.getElementById('root')).render(
  <Workspace user={{ username: '体验账号', role: 'user' }} demo
    load={async () => jobs} />,
);
