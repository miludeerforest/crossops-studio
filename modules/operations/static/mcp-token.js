(() => {
  'use strict';
  const form = document.getElementById('mcpTokenForm');
  if (!form) return;
  const password = document.getElementById('mcpTokenPassword');
  const output = document.getElementById('mcpTokenValue');
  const status = document.getElementById('mcpTokenStatus');
  const reveal = document.getElementById('mcpTokenReveal');
  const copy = document.getElementById('mcpTokenCopy');
  let request = null;
  let expiry = null;
  let revision = 0;

  function hideOutput(hidden) {
    const label = output.closest('label');
    label.hidden = hidden;
    label.classList.toggle('hidden', hidden);
  }
  function clear() {
    revision += 1;
    request?.abort();
    request = null;
    clearTimeout(expiry);
    password.value = '';
    output.value = '';
    output.type = 'password';
    hideOutput(true);
    // Derive the endpoint at runtime so no deployment domain lives in the bundle.
    document.getElementById('mcpTokenUrl').value = location.origin + '/api/v2/mcp/v1';
    status.textContent = '';
    copy.disabled = reveal.disabled = false;
  }

  async function retrieve(shouldCopy) {
    if (request || !form.reportValidity()) return;
    const owner = ++revision;
    const controller = new AbortController();
    clearTimeout(expiry);
    output.value = '';
    hideOutput(true);
    request = controller;
    copy.disabled = reveal.disabled = true;
    status.textContent = '正在验证身份…';
    try {
      const body = JSON.stringify({ current_password: password.value });
      password.value = '';
      const response = await fetch('/api/v2/admin/mcp/reveal', {
        method: 'POST', credentials: 'same-origin', cache: 'no-store',
        headers: { 'X-CrossOps':'1', 'Content-Type': 'application/json' }, body, signal: controller.signal,
      });
      let data = await response.json().catch(()=>({error:response.status===503?'MCP 尚未配置。':'请核对当前密码或稍后重试。'}));
      if (owner !== revision || controller.signal.aborted) return;
      if (!response.ok) throw new Error(data.error || '验证失败，请重新输入密码');
      if (typeof data.token !== 'string' || !data.token) throw new Error('服务未返回有效 Token');
      let token = data.token;
      data = null;
      if (shouldCopy && window.isSecureContext && navigator.clipboard?.writeText) {
        try {
          await navigator.clipboard.writeText(token);
          if (owner !== revision) return;
          token = '';
          output.value = '';
          hideOutput(true);
          status.textContent = 'Token 已复制，请仅粘贴到受信 Agent 配置中。';
          return;
        } catch {
          if (owner !== revision) return;
        }
      }
      if (owner !== revision) return;
      output.value = token;
      token = '';
      output.type = 'text';
      hideOutput(false);
      status.textContent = shouldCopy ? '浏览器未允许自动复制，请手动复制；30 秒后自动隐藏。' : '已验证身份；Token 将在 30 秒后自动隐藏。';
      output.focus();
      output.select();
      clearTimeout(expiry);
      expiry = setTimeout(clear, 30000);
    } catch (error) {
      if (owner === revision && error.name !== 'AbortError') status.textContent = error.message;
    } finally {
      if (owner === revision) {
        request = null;
        copy.disabled = reveal.disabled = false;
      }
    }
  }

  form.addEventListener('submit', event => { event.preventDefault(); retrieve(true); });
  reveal.addEventListener('click', () => retrieve(false));
  document.getElementById('mcpTokenHide').addEventListener('click', clear);
  document.addEventListener('sensitive:clear', clear);
  window.addEventListener('pagehide', clear);
  document.addEventListener('visibilitychange', () => { if (document.hidden) clear(); });
  const observer = new MutationObserver(() => {
    if (document.getElementById('settingsPage').classList.contains('hidden') || document.getElementById('appView').classList.contains('hidden') || !document.body.classList.contains('is-admin')) clear();
  });
  for (const node of [document.getElementById('settingsPage'), document.getElementById('appView'), document.body]) {
    observer.observe(node, { attributes: true, attributeFilter: ['class'] });
  }
  clear();
})();
