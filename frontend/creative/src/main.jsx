import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './index.css'
import './theme.css'
import './interactions.css'
import App from './App.jsx'

// Keep legacy API calls inside this standalone page, never send old JWTs.
const request = window.fetch.bind(window)
const prefix = '/api/v2/studio'
window.fetch = async (input, init = {}) => {
  const url = new URL(input instanceof Request ? input.url : input, location.href)
  if (url.origin !== location.origin || !/^\/(api\/v1|uploads)\//.test(url.pathname)) return request(input, init)
  const headers = new Headers(init.headers)
  headers.delete('authorization')
  headers.set('X-CrossOps', '1')
  const result = await request(prefix + url.pathname + url.search, { ...init, headers, credentials: 'same-origin' })
  if (result.status === 401) location.replace('/')
  if (result.headers.get('content-type')?.includes('application/json')) {
    const json = result.json.bind(result)
    result.json = async () => JSON.parse(JSON.stringify(await json()), (key, value) =>
      typeof value === 'string' && value.startsWith('/uploads/') ? prefix + value : value)
  }
  return result
}

const root = createRoot(document.getElementById('root'))
async function boot() {
  const response = await fetch('/api/v1/user/profile')
  if (!response.ok) throw Error('暂时无法加载创作账号')
  window.studioProfile = await response.json()
  root.render(<StrictMode><App profile={window.studioProfile} /></StrictMode>)
}
boot().catch(() => root.render(<p role="alert">创作账号暂不可用。<a href="/">返回统一工作台</a></p>))
