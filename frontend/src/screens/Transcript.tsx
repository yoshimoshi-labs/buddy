// Placeholder — full implementation in phase 3.4

interface Props {
  onToast: (msg: string) => void
}

export default function Transcript({ onToast: _onToast }: Props) {
  return (
    <div style={{ flex: 1, display: 'flex', alignItems: 'center', justifyContent: 'center', color: 'var(--subtext)', fontSize: 14 }}>
      Transcript screen — coming in phase 3.4
    </div>
  )
}
