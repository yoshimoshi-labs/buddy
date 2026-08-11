import { useSettings } from '../../hooks/useSettings'

function NumericRow({
  label,
  sub,
  value,
  min,
  max,
  onChange,
}: {
  label: string
  sub: string
  value: number
  min: number
  max: number
  onChange: (v: number) => void
}) {
  return (
    <div className="settings-card storage-row" style={{ marginTop: 1, alignItems: 'flex-start', paddingTop: 12, paddingBottom: 12 }}>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 2, flex: 1, minWidth: 0 }}>
        <span className="storage-label">{label}</span>
        <span className="ai-row-sub">{sub}</span>
      </div>
      <input
        style={{ font: 'inherit', fontSize: 13, padding: '6px 12px', borderRadius: 7, border: '1px solid var(--field-border)', background: 'var(--field)', color: 'var(--text)', width: 80, outline: 'none', flexShrink: 0 }}
        defaultValue={String(value)}
        onBlur={e => {
          const v = parseFloat(e.target.value)
          if (!isNaN(v) && v >= min && v <= max) {
            onChange(v)
          } else {
            e.target.value = String(value)
          }
        }}
        onKeyDown={e => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur() }}
      />
    </div>
  )
}

export default function AdvancedSection() {
  const { settings, update } = useSettings()

  const speechThreshold = settings?.speech_threshold ?? 0.5
  const silenceEndpointMs = settings?.silence_endpoint_ms ?? 500
  const noSpeechThold = settings?.no_speech_thold ?? 0.6
  const engine = settings?.transcription_engine ?? 'Whisper'

  // The Whisper knobs below feed its VAD pipeline (`PipelineConfig`); the Apple
  // engine does its own endpointing and instead exposes a confidence gate and a
  // recognition glossary (AnalysisContext.contextualStrings).
  if (engine !== 'Whisper') {
    return <AppleAdvanced />
  }

  return (
    <>
      <NumericRow
        label="Speech sensitivity"
        sub="VAD confidence cutoff — lower catches quieter speakers, higher reduces noise triggers. Range: 0.3 – 0.8"
        value={speechThreshold}
        min={0.3}
        max={0.8}
        onChange={v => { void update({ speech_threshold: v }) }}
      />

      <NumericRow
        label="Pause detection"
        sub="Trailing silence before audio is sent for transcription — shorter for fast speakers, longer if you pause mid-sentence. Range: 300 – 1200 ms"
        value={silenceEndpointMs}
        min={300}
        max={1200}
        onChange={v => { void update({ silence_endpoint_ms: v }) }}
      />

      <NumericRow
        label="No-speech threshold"
        sub="Suppress output when Whisper thinks audio is silence or noise — reduces hallucinations on near-silent segments. Range: 0.1 – 0.95"
        value={noSpeechThold}
        min={0.1}
        max={0.95}
        onChange={v => { void update({ no_speech_thold: v }) }}
      />
    </>
  )
}

/// Apple-engine advanced tuning: a confidence gate and a recognition glossary.
/// Both are ignored by Whisper (see `AppleLiveTranscriber`).
function AppleAdvanced() {
  const { settings, update } = useSettings()
  const minConfidence = settings?.apple_min_confidence ?? 0
  const glossary = settings?.transcription_glossary ?? []

  return (
    <>
      <NumericRow
        label="Confidence threshold"
        sub="Drop transcriptions Apple reports below this mean confidence — higher trims more uncertain speech. 0 keeps everything. Range: 0 – 1"
        value={minConfidence}
        min={0}
        max={1}
        onChange={v => { void update({ apple_min_confidence: v }) }}
      />

      <div className="settings-card storage-row" style={{ marginTop: 1, alignItems: 'flex-start', paddingTop: 12, paddingBottom: 12 }}>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 2, flex: 1, minWidth: 0 }}>
          <span className="storage-label">Glossary</span>
          <span className="ai-row-sub">Names or jargon to recognize even when out of vocabulary — one term per line.</span>
        </div>
        <textarea
          style={{ font: 'inherit', fontSize: 13, padding: '6px 12px', borderRadius: 7, border: '1px solid var(--field-border)', background: 'var(--field)', color: 'var(--text)', width: 200, minHeight: 72, resize: 'vertical', outline: 'none', flexShrink: 0 }}
          defaultValue={glossary.join('\n')}
          placeholder={'whisper-rs\nSilero\nTahoe'}
          onBlur={e => {
            const terms = e.target.value.split('\n').map(t => t.trim()).filter(Boolean)
            void update({ transcription_glossary: terms })
          }}
        />
      </div>
    </>
  )
}
