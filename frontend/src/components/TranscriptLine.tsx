import './TranscriptLine.css'
import type { TranscriptEntry } from '../hooks/useTranscript'

interface Props {
  entry: TranscriptEntry
  variant: 'toolbar' | 'minimal'
}

const SPEAKER_COLORS: Record<string, string> = {
  Mic: '#0a84ff',
  System: '#30d158',
}

function speakerColor(speaker: string): string {
  return SPEAKER_COLORS[speaker] ?? '#86868b'
}

export default function TranscriptLine({ entry, variant }: Props) {
  const color = speakerColor(entry.speaker)
  const isProvisional = entry.state === 'provisional'
  const textStyle = {
    opacity: isProvisional ? 0.55 : 1,
    fontStyle: isProvisional ? 'italic' : 'normal',
  } as const

  if (variant === 'toolbar') {
    return (
      <div className="tl-toolbar">
        <span
          className="tl-pill"
          style={{ background: color + '22', color }}
        >
          {entry.speaker}
        </span>
        <span className="tl-text" style={textStyle}>{entry.text}</span>
      </div>
    )
  }

  return (
    <div className="tl-minimal">
      <div className="tl-speaker-label" style={{ color }}>{entry.speaker}</div>
      <div className="tl-text-minimal" style={textStyle}>{entry.text}</div>
    </div>
  )
}
