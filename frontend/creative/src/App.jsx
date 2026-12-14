import { useState, useEffect, useCallback, lazy, Suspense } from 'react'
import PublicGallery from './PublicGallery'
import { useWebSocket } from './hooks/useWebSocket';
import './App.css';

// Lazy load heavy feature modules - only downloaded when user navigates to them
const ImageGenerator = lazy(() => import('./ImageGenerator'));
const VideoGenerator = lazy(() => import('./VideoGenerator'));
const SimpleBatchGenerator = lazy(() => import('./SimpleBatchGenerator'));
const Settings = lazy(() => import('./Settings'));
const StoryGenerator = lazy(() => import('./StoryGenerator'));
const FloatingGallery = lazy(() => import('./FloatingGallery'));
const AdminDashboard = lazy(() => import('./AdminDashboard'));
const ProfileSettings = lazy(() => import('./ProfileSettings'));
const MexicoBeautyStation = lazy(() => import('./MexicoBeautyStation'));
const VoiceClone = lazy(() => import('./VoiceClone'));
const ApiWorkbench = lazy(() => import('./ApiWorkbench'));

const BACKEND_URL = ''

function App({ profile }) {
  const token = 'session'
  const {role: userRole, username} = profile
  const userProfile = profile
  const [activeTab, setActiveTab] = useState(() => {
    const tab = location.hash.slice(1)
    const tabs = ['simple-batch','batch','video','story','mexico-beauty','voice-clone','profile','public']
    if (userRole === 'admin') tabs.push('settings','monitor','api-workbench')
    return tabs.includes(tab) ? tab : 'simple-batch'
  })

  // Floating Gallery state
  const [isGalleryOpen, setIsGalleryOpen] = useState(location.hash === '#gallery')

  // Sidebar collapsed state
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false)

  // Mobile menu state
  const [mobileMenuOpen, setMobileMenuOpen] = useState(false)

  // Theme state: 'light' (default) or 'dark'
  const [theme, setTheme] = useState(() => {
    return localStorage.getItem('theme') || 'light'
  })

  // Apply theme to document
  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme)
    localStorage.setItem('theme', theme)
  }, [theme])

  const toggleTheme = () => {
    setTheme(prev => prev === 'dark' ? 'light' : 'dark')
  }

  // Shared State
  const [config, setConfig] = useState({})

  // Image Generation Results
  const [generatedImages, setGeneratedImages] = useState([])
  // Video Generation Transfer
  const [selectedImage, setSelectedImage] = useState(null)
  const [selectedVideoPrompt, setSelectedVideoPrompt] = useState('')
  const [selectedCategory, setSelectedCategory] = useState('daily')
  const [selectionTimestamp, setSelectionTimestamp] = useState(0)

  // WebSocket connection for real-time updates
  const { isConnected, lastMessage, updateActivity } = useWebSocket(token, {
    onMessage: (data) => {
      // Handle real-time updates
      if (data.type === 'queue_update') {
        // Could trigger a refresh of queue data
        console.log('Queue update received:', data);
      }
    }
  });

  // Update browser tab title when config changes
  useEffect(() => {
    if (config.site_title) {
      document.title = config.site_title;
    }
  }, [config.site_title]);

  useEffect(() => { fetchConfig(token) }, [])
  const handleLogout = async () => {
    const response = await fetch('/api/v2/auth/logout', { method:'POST', headers:{'X-CrossOps':'1'} })
    if (response.ok || response.status === 401) location.replace('/')
    else window.alert('退出失败，请重试')
  }

  const fetchConfig = async (t) => {
    try {
      const res = await fetch(`${BACKEND_URL}/api/v1/config`, {
        headers: { 'Authorization': `Bearer ${t}` }
      })
      if (res.ok) {
        const data = await res.json()
        setConfig(data)
      }
    } catch (e) {
      console.error("Failed to fetch config", e)
    }
  }

  const handleConfigChange = async (newConfig) => {
    const response = await fetch('/api/v1/config', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(newConfig)
    })
    if (!response.ok) throw new Error('配置未保存，请核对权限和配置后重试。')
    await fetchConfig(token)
  }

  const handleImageResult = (results) => {
    setGeneratedImages(results)
  }

  const handleSelectForVideo = useCallback((imgUrl, prompt, category) => {
    setSelectedImage(imgUrl)
    setSelectedVideoPrompt(prompt || '')
    setSelectedCategory(category || 'daily')
    setSelectionTimestamp(Date.now())
    setActiveTab('video')
  }, [])

  const closeGallery = useCallback(() => setIsGalleryOpen(false), [])

  if (activeTab === 'public') return <PublicGallery onLoginClick={() => setActiveTab('simple-batch')} siteConfig={config} />

  return (
    <div className={`app-container ${sidebarCollapsed ? 'sidebar-collapsed' : ''}`}>
      {/* Mobile hamburger button */}
      <button 
        className="hamburger-btn"
        onClick={() => setMobileMenuOpen(!mobileMenuOpen)}
        aria-label={mobileMenuOpen ? "关闭菜单" : "打开菜单"}
        aria-expanded={mobileMenuOpen}
      >
        <span className={`hamburger-line ${mobileMenuOpen ? 'open' : ''}`}></span>
        <span className={`hamburger-line ${mobileMenuOpen ? 'open' : ''}`}></span>
        <span className={`hamburger-line ${mobileMenuOpen ? 'open' : ''}`}></span>
      </button>

      {/* Mobile overlay */}
      <div 
        className={`mobile-overlay ${mobileMenuOpen ? 'visible' : 'hidden'}`}
        onClick={() => setMobileMenuOpen(false)}
      />

      {/* Sidebar Navigation */}
      <aside className={`sidebar-nav ${mobileMenuOpen ? 'mobile-open' : ''}`}>
        <div className="sidebar-header">
          <div className="nav-brand">
            <div className="brand-icon">🍌</div>
            {!sidebarCollapsed && (
              <div className="brand-text">
                <span className="brand-name">{config.site_title || 'Banana Product'}</span>
                <span className="brand-user">{config.site_subtitle || `${username} (${userRole})`}</span>
              </div>
            )}
          </div>
          <button
            className="sidebar-toggle"
            onClick={() => setSidebarCollapsed(!sidebarCollapsed)}
            title={sidebarCollapsed ? '展开菜单' : '收起菜单'}
            aria-label={sidebarCollapsed ? '展开侧边栏' : '收起侧边栏'}
            aria-expanded={!sidebarCollapsed}
          >
            {sidebarCollapsed ? '›' : '‹'}
          </button>
        </div>

        <div className="sidebar-menu">
          <a className="sidebar-item" href="/" aria-label="返回统一工作台"><span className="icon">←</span>{!sidebarCollapsed && <span className="label">返回 CrossOps</span>}</a>
          <button className="sidebar-item" onClick={() => setIsGalleryOpen(true)} aria-label="素材库"><span className="icon">▧</span>{!sidebarCollapsed && <span className="label">素材库与历史</span>}</button>
          <button
            className={`sidebar-item ${activeTab === 'simple-batch' ? 'active' : ''}`}
            onClick={() => { setActiveTab('simple-batch'); setMobileMenuOpen(false); }}
            title="单图批量"
            aria-label="单图批量"
            aria-current={activeTab === 'simple-batch' ? 'page' : undefined}
          >
            <span className="icon">📦</span>
            {!sidebarCollapsed && <span className="label">单图批量</span>}
          </button>
          <button
            className={`sidebar-item ${activeTab === 'batch' ? 'active' : ''}`}
            onClick={() => { setActiveTab('batch'); setMobileMenuOpen(false); }}
            title="批量场景"
            aria-label="批量场景"
            aria-current={activeTab === 'batch' ? 'page' : undefined}
          >
            <span className="icon">🎨</span>
            {!sidebarCollapsed && <span className="label">批量场景</span>}
          </button>
          <button
            className={`sidebar-item ${activeTab === 'video' ? 'active' : ''}`}
            onClick={() => { setActiveTab('video'); setMobileMenuOpen(false); }}
            title="视频生成"
            aria-label="视频生成"
            aria-current={activeTab === 'video' ? 'page' : undefined}
          >
            <span className="icon">📹</span>
            {!sidebarCollapsed && <span className="label">视频生成</span>}
          </button>
          <button
            className={`sidebar-item ${activeTab === 'story' ? 'active' : ''}`}
            onClick={() => { setActiveTab('story'); setMobileMenuOpen(false); }}
            title="故事模式"
            aria-label="故事模式"
            aria-current={activeTab === 'story' ? 'page' : undefined}
          >
            <span className="icon">🎬</span>
            {!sidebarCollapsed && <span className="label">故事模式</span>}
          </button>
          <button
            className={`sidebar-item ${activeTab === 'mexico-beauty' ? 'active' : ''}`}
            onClick={() => { setActiveTab('mexico-beauty'); setMobileMenuOpen(false); }}
            title="营销助手"
            aria-label="营销助手"
            aria-current={activeTab === 'mexico-beauty' ? 'page' : undefined}
          >
            <span className="icon">🎯</span>
            {!sidebarCollapsed && <span className="label">营销助手</span>}
          </button>

          <button
            className={`sidebar-item ${activeTab === 'voice-clone' ? 'active' : ''}`}
            onClick={() => { setActiveTab('voice-clone'); setMobileMenuOpen(false); }}
            title="音色模仿"
            aria-label="音色模仿"
            aria-current={activeTab === 'voice-clone' ? 'page' : undefined}
          >
            <span className="icon">🎙️</span>
            {!sidebarCollapsed && <span className="label">音色模仿</span>}
          </button>

          {/* Profile - All Users */}
          <button
            className={`sidebar-item ${activeTab === 'profile' ? 'active' : ''}`}
            onClick={() => { setActiveTab('profile'); setMobileMenuOpen(false); }}
            title="个人设置"
            aria-label="个人设置"
            aria-current={activeTab === 'profile' ? 'page' : undefined}
          >
            <span className="icon">👤</span>
            {!sidebarCollapsed && <span className="label">个人设置</span>}
          </button>

          {/* Admin Only */}
          {userRole === 'admin' && (
            <>
              <div className="sidebar-divider"></div>
              <button
                className={`sidebar-item ${activeTab === 'monitor' ? 'active' : ''}`}
                onClick={() => { setActiveTab('monitor'); setMobileMenuOpen(false); }}
                title="实时监控"
                aria-label="实时监控"
                aria-current={activeTab === 'monitor' ? 'page' : undefined}
              >
                <span className="icon">📊</span>
                {!sidebarCollapsed && <span className="label">实时监控</span>}
              </button>
              <button
                className={`sidebar-item ${activeTab === 'settings' ? 'active' : ''}`}
                onClick={() => { setActiveTab('settings'); setMobileMenuOpen(false); }}
                title="系统设置"
                aria-label="系统设置"
                aria-current={activeTab === 'settings' ? 'page' : undefined}
              >
                <span className="icon">⚙️</span>
                {!sidebarCollapsed && <span className="label">系统设置</span>}
              </button>
              <button
                className={`sidebar-item ${activeTab === 'users' ? 'active' : ''}`}
                onClick={() => location.assign('/#users')}
                title="用户管理"
                aria-label="用户管理"
                aria-current={activeTab === 'users' ? 'page' : undefined}
              >
                <span className="icon">👥</span>
                {!sidebarCollapsed && <span className="label">用户管理</span>}
              </button>
              <button
                className={`sidebar-item ${activeTab === 'api-workbench' ? 'active' : ''}`}
                onClick={() => { setActiveTab('api-workbench'); setMobileMenuOpen(false); }}
                title="API 工作台"
                aria-label="API 工作台"
                aria-current={activeTab === 'api-workbench' ? 'page' : undefined}
              >
                <span className="icon">🧪</span>
                {!sidebarCollapsed && <span className="label">API 工作台</span>}
              </button>
            </>
          )}
        </div>

        <div className="sidebar-footer">
          <div className="theme-toggle-row">
            <button
              className="theme-toggle"
              onClick={toggleTheme}
              title={theme === 'dark' ? '切换到白天模式' : '切换到夜间模式'}
              aria-label={theme === 'dark' ? '切换到白天模式' : '切换到夜间模式'}
            >
              {theme === 'dark' ? '☀️' : '🌙'}
            </button>
            {!sidebarCollapsed && (
              <span className="theme-label">
                {theme === 'dark' ? '夜间模式' : '白天模式'}
              </span>
            )}
          </div>
          <div className="connection-status" title={isConnected ? '实时连接' : '离线'}>
            <div className={`status-dot ${isConnected ? 'online' : 'offline'}`}></div>
            {!sidebarCollapsed && <span>{isConnected ? '实时连接' : '离线'}</span>}
          </div>
          <button
            className="logout-btn"
            onClick={handleLogout}
            title="登出"
            aria-label="退出登录"
          >
            {sidebarCollapsed ? '🚪' : '登出 🚪'}
          </button>
        </div>
      </aside>

      <main className="main-content" id="main-content" tabIndex={-1}>
        <Suspense fallback={<div style={{display:'flex',justifyContent:'center',alignItems:'center',height:'60vh',fontSize:'1.2rem',color:'var(--text-secondary, #888)'}}>加载中...</div>}>
        <div className={`tab-panel with-height ${activeTab === 'batch' ? 'active' : ''}`}>
          <ImageGenerator
            token={token}
            config={config}
            results={generatedImages}
            onResultsChange={setGeneratedImages}
            onSelectForVideo={handleSelectForVideo}
            onTabChange={setActiveTab}
            onOpenGallery={() => setIsGalleryOpen(true)}
          />
        </div>

        <div className={`tab-panel ${activeTab === 'story' ? 'active' : ''}`}>
          <StoryGenerator
            token={token}
            config={config}
            onSelectForVideo={handleSelectForVideo}
          />
        </div>

        <div className={`tab-panel ${activeTab === 'simple-batch' ? 'active' : ''}`}>
          <SimpleBatchGenerator
            token={token}
            config={config}
            onTabChange={setActiveTab}
          />
        </div>

        <div className={`tab-panel with-height ${activeTab === 'mexico-beauty' ? 'active' : ''}`}>
          <MexicoBeautyStation
            token={token}
            config={config}
          />
        </div>

        <div className={`tab-panel with-height ${activeTab === 'voice-clone' ? 'active' : ''}`}>
          <VoiceClone
            token={token}
          />
        </div>


        <div className={`tab-panel ${activeTab === 'video' ? 'active' : ''}`}>
          <VideoGenerator
            token={token}
            initialImage={selectedImage}
            initialPrompt={selectedVideoPrompt}
            initialCategory={selectedCategory}
            requestTimestamp={selectionTimestamp}
            config={config}
            onConfigChange={handleConfigChange}
            isActive={activeTab === 'video'}
          />
        </div>

        {/* FloatingGallery is rendered at root level, not here */}

        <div className={`tab-panel with-height with-overflow ${activeTab === 'profile' ? 'active' : ''}`}>
          <ProfileSettings token={token} onProfileUpdate={() => { }} />
        </div>

        {/* Admin Tabs */}
        {userRole === 'admin' && (
          <>
            <div className={`tab-panel with-height ${activeTab === 'monitor' ? 'active' : ''}`}>
              <AdminDashboard token={token} isConnected={isConnected} lastMessage={lastMessage} />
            </div>
            <div className={`tab-panel ${activeTab === 'settings' ? 'active' : ''}`}>
              <Settings
                token={token}
                config={config}
                onConfigChange={handleConfigChange}
              />
            </div>
            <div className={`tab-panel with-height with-overflow ${activeTab === 'api-workbench' ? 'active' : ''}`}>
              <ApiWorkbench token={token} />
            </div>
          </>
        )}
        </Suspense>
      </main>

      {/* Floating Gallery Trigger Button - Right Side */}
      <button
        className={`gallery-trigger-btn ${isGalleryOpen ? 'active' : ''}`}
        onClick={() => setIsGalleryOpen(!isGalleryOpen)}
        title="打开画廊"
      >
        <span className="gallery-trigger-icon">🖼️</span>
        <span className="gallery-trigger-arrow">{isGalleryOpen ? '›' : '‹'}</span>
      </button>

      {/* Floating Gallery Drawer */}
      <FloatingGallery
        isOpen={isGalleryOpen}
        onClose={closeGallery}
        onSelectForVideo={handleSelectForVideo}
      />
    </div>
  )
}

export default App
