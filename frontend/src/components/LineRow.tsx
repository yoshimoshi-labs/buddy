import type { PluginConfig } from '../plugins/types'
import FloatingActionBar from './FloatingActionBar'

interface LineRowProps {
  lineIndex: number
  isSelected: boolean
  showActionBar: boolean
  plugins: PluginConfig[]
  flipDown?: boolean
  onLineClick: (lineIndex: number, extend: boolean) => void
  onRunPlugin: (pluginId: string) => void
  onRunCustom: (prompt: string) => void
  onCopy?: () => void
  children: React.ReactNode
  className?: string
}

export default function LineRow({
  lineIndex,
  isSelected,
  showActionBar,
  plugins,
  flipDown = false,
  onLineClick,
  onRunPlugin,
  onRunCustom,
  onCopy,
  children,
  className = '',
}: LineRowProps) {
  const bg = isSelected ? 'color-mix(in srgb, var(--accent) 10%, transparent)' : 'transparent'

  return (
    <div className={`line-row${className ? ' ' + className : ''}`} style={{ position: 'relative' }} data-line-index={lineIndex}>
      {showActionBar && (
        <FloatingActionBar
          plugins={plugins}
          onRunPlugin={onRunPlugin}
          onRunCustom={onRunCustom}
          onCopy={onCopy}
          flipDown={flipDown}
        />
      )}
      <div
        style={{ background: bg, borderRadius: 6 }}
        onClick={e => onLineClick(lineIndex, e.shiftKey)}
      >
        {children}
      </div>
    </div>
  )
}
