import { useState } from 'react'
import './styles/tokens.css'

type Screen = 'transcript' | 'settings' | 'onboarding'

export default function App() {
  const [screen, setScreen] = useState<Screen>('transcript')
  const [dark, setDark] = useState(false)

  return (
    <div data-theme={dark ? 'dark' : undefined}>
      <p>screen: {screen}</p>
      <button onClick={() => setDark(d => !d)}>toggle dark</button>
      <button onClick={() => setScreen('transcript')}>transcript</button>
      <button onClick={() => setScreen('settings')}>settings</button>
    </div>
  )
}
