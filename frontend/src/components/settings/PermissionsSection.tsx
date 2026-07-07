interface PermissionStatus {
  microphone: boolean
  screen_recording: boolean
}

interface Props {
  perms: PermissionStatus | null
  onOpenSystemSettings: (section: string) => void
}

export default function PermissionsSection({ perms, onOpenSystemSettings }: Props) {
  const rows = [
    { key: 'microphone', label: 'Microphone Input', granted: perms?.microphone },
    { key: 'screen-recording', label: 'Screen Recording', granted: perms?.screen_recording },
  ] as const

  return (
    <div className="settings-card anim">
      {rows.map(({ key, label, granted }, i) => (
        <div key={key} className={`perm-row${i > 0 ? ' perm-row--divider' : ''}`}>
          <div className="perm-info">
            <span className="perm-name">{label}</span>
            <span className="perm-status">
              {perms === null ? 'Checking…' : granted ? 'Granted' : 'Not granted'}
            </span>
          </div>
          <div className={`perm-dot${granted ? ' perm-dot--granted' : perms === null ? ' perm-dot--loading' : ' perm-dot--denied'}`} />
          <div className="settings-flex-gap" />
          <button className="sa-btn" onClick={() => onOpenSystemSettings(key)}>Open Settings</button>
        </div>
      ))}
    </div>
  )
}
