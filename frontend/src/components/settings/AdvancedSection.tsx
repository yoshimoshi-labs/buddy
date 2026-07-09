import { useSettings } from '../../hooks/useSettings'

const LANGUAGES = [
  { value: 'auto', label: 'Auto-detect' },
  { value: 'en', label: 'English' },
  { value: 'es', label: 'Spanish' },
  { value: 'fr', label: 'French' },
  { value: 'de', label: 'German' },
  { value: 'it', label: 'Italian' },
  { value: 'pt', label: 'Portuguese' },
  { value: 'nl', label: 'Dutch' },
  { value: 'pl', label: 'Polish' },
  { value: 'ru', label: 'Russian' },
  { value: 'zh', label: 'Chinese' },
  { value: 'ja', label: 'Japanese' },
  { value: 'ko', label: 'Korean' },
  { value: 'ar', label: 'Arabic' },
  { value: 'hi', label: 'Hindi' },
]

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
  const language = settings?.transcription_language ?? 'en'

  return (
    <>
      <div className="settings-card storage-row">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="storage-label">Language</span>
          <span className="ai-row-sub">Transcription language</span>
        </div>
        <div className="settings-flex-gap" />
        <select
          className="storage-select"
          value={language}
          onChange={e => { void update({ transcription_language: e.target.value }) }}
        >
          {LANGUAGES.map(l => (
            <option key={l.value} value={l.value}>{l.label}</option>
          ))}
        </select>
      </div>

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
