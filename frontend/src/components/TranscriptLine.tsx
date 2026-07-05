import './TranscriptLine.css'
import type { TranscriptEntry } from '../hooks/useTranscript'
import type { ActiveThread, PluginConfig } from '../plugins/types'
import FloatingActionBar from './FloatingActionBar'
import LLMThreadCard from './LLMThreadCard'

interface Props {
  entry: TranscriptEntry
  variant: 'toolbar' | 'minimal'
  index: number
  isSelected?: boolean
  showActionBar?: boolean
  plugins?: PluginConfig[]
  threads?: ActiveThread[]
  onLineClick?: (index: number, extend: boolean) => void
  onRunPlugin?: (pluginId: string) => void
  onRunCustom?: (prompt: string) => void
  onRerunThread?: (id: string) => void
  onDismissThread?: (id: string) => void
}

const SPEAKER_COLORS: Record<string, string> = {
  Mic: '#0a84ff',
  System: '#30d158',
}

function speakerColor(speaker: string): string {
  return SPEAKER_COLORS[speaker] ?? '#86868b'
}

export default function TranscriptLine({
  entry,
  variant,
  index,
  isSelected = false,
  showActionBar = false,
  plugins = [],
  threads = [],
  onLineClick,
  onRunPlugin,
  onRunCustom,
  onRerunThread,
  onDismissThread,
}: Props) {
  const color = speakerColor(entry.speaker)
  const isProvisional = entry.state === 'provisional'
  const textStyle = {
    opacity: isProvisional ? 0.55 : 1,
    fontStyle: isProvisional ? 'italic' : 'normal',
  } as const

  function handleClick(e: React.MouseEvent) {
    onLineClick?.(index, e.shiftKey)
  }

  const threadCards = threads.map(t => (
    <LLMThreadCard
      key={t.id}
      thread={t}
      onRerun={onRerunThread ?? (() => {})}
      onDismiss={onDismissThread ?? (() => {})}
    />
  ))

  if (variant === 'toolbar') {
    return (
      <div className="tl-toolbar-wrapper" style={{ position: 'relative' }}>
        {showActionBar && onRunPlugin && onRunCustom && (
          <FloatingActionBar
            plugins={plugins}
            onRunPlugin={onRunPlugin}
            onRunCustom={onRunCustom}
          />
        )}
        <div
          className="tl-toolbar"
          style={{ background: isSelected ? 'color-mix(in srgb, var(--accent) 10%, transparent)' : 'transparent', borderRadius: 6 }}
          onClick={handleClick}
        >
          <span
            className="tl-pill"
            style={{ background: color + '22', color }}
          >
            {entry.speaker}
          </span>
          <span className="tl-text" style={textStyle}>{entry.text}</span>
        </div>
        {threadCards}
      </div>
    )
  }

  return (
    <div className="tl-minimal-wrapper" style={{ position: 'relative' }}>
      {showActionBar && onRunPlugin && onRunCustom && (
        <FloatingActionBar
          plugins={plugins}
          onRunPlugin={onRunPlugin}
          onRunCustom={onRunCustom}
        />
      )}
      <div
        className="tl-minimal"
        style={{ background: isSelected ? 'color-mix(in srgb, var(--accent) 10%, transparent)' : 'transparent', borderRadius: 6 }}
        onClick={handleClick}
      >
        <div className="tl-speaker-label" style={{ color }}>{entry.speaker}</div>
        <div className="tl-text-minimal" style={textStyle}>{entry.text}</div>
      </div>
      {threadCards}
    </div>
  )
}
