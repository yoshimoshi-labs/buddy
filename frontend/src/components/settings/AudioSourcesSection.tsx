interface RunningApp {
  bundle_id: string
  name: string
}

interface Props {
  runningApps: RunningApp[]
  selectedApps: string[]
  search: string
  refreshing: boolean
  onToggleApp: (bundleId: string) => void
  onSearch: (v: string) => void
  onRefresh: () => void
}

export default function AudioSourcesSection({
  runningApps,
  selectedApps,
  search,
  refreshing,
  onToggleApp,
  onSearch,
  onRefresh,
}: Props) {
  const filteredApps = runningApps
    .filter(
      app =>
        search === '' ||
        app.name.toLowerCase().includes(search.toLowerCase()) ||
        app.bundle_id.toLowerCase().includes(search.toLowerCase())
    )
    .sort((a, b) => {
      const aChecked = selectedApps.includes(a.bundle_id) ? 0 : 1
      const bChecked = selectedApps.includes(b.bundle_id) ? 0 : 1
      return aChecked - bChecked
    })

  return (
    <div className="capture-body anim">
      <div className="capture-toolbar">
        <div className="capture-search">
          <span className="capture-search-icon">⌕</span>
          <input
            className="capture-search-input"
            placeholder="Search apps…"
            value={search}
            onChange={e => onSearch(e.target.value)}
          />
          {search && (
            <button className="capture-search-clear" onClick={() => onSearch('')}>✕</button>
          )}
        </div>
        <button className="sa-btn capture-refresh" onClick={onRefresh}>
          {refreshing && <span className="capture-spin" />}
          Refresh
        </button>
      </div>
      <div className="settings-card capture-list">
        {filteredApps.length === 0 ? (
          <div className="capture-empty">
            {search ? `No apps match "${search}".` : 'No running apps found.'}
          </div>
        ) : (
          filteredApps.map((app, i) => {
            const checked = selectedApps.includes(app.bundle_id)
            return (
              <div
                key={app.bundle_id}
                className={`app-row${i > 0 ? ' app-row--divider' : ''}`}
                onClick={() => onToggleApp(app.bundle_id)}
              >
                <div className={`app-checkbox${checked ? ' checked' : ''}`}>{checked && '✓'}</div>
                <div className="app-info">
                  <span className="app-name">{app.name}</span>
                  <span className="app-bundle">{app.bundle_id}</span>
                </div>
              </div>
            )
          })
        )}
      </div>
    </div>
  )
}
