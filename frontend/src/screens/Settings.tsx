// Placeholder — full implementation in phase 3.6

interface Props {
  onToast: (msg: string) => void
}

export default function Settings({ onToast: _onToast }: Props) {
  return (
    <div style={{ flex: 1, display: 'flex', alignItems: 'center', justifyContent: 'center', color: 'var(--subtext)', fontSize: 14 }}>
      Settings screen — coming in phase 3.6
    </div>
  )
}
