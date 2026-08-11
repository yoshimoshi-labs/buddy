import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, act, waitFor } from '@testing-library/react'
import { SettingsProvider, useSettings, type SettingsData } from '../SettingsContext'
import React, { useEffect } from 'react'

const BASE_SETTINGS: SettingsData = {
  selected_apps: ['com.example.app'],
  confirmed_model: 'whisper-tiny',
  preview_model: 'moonshine-tiny',
  allow_preview: false,
  onboarding_complete: true,
  custom_models: [],
  plugin_render: 'inline',
  auto_export: false,
  default_plugin_id: null,
  allow_editing: false,
  transcript_variant: 'toolbar',
  disabled_plugins: [],
  use_keychain: false,
  mic_label: '',
  system_label: '',
  speech_threshold: 0.5,
  silence_endpoint_ms: 500,
  no_speech_thold: 0.6,
  transcription_language: 'en',
  transcription_engine: 'Whisper',
  fast_results: false,
  apple_min_confidence: 0,
  transcription_glossary: [],
}

vi.mock('../../lib/backend', () => ({
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
}))

import * as backend from '../../lib/backend'
const mockGetSettings = vi.mocked(backend.getSettings)
const mockSaveSettings = vi.mocked(backend.saveSettings)

beforeEach(() => {
  vi.clearAllMocks()
  mockGetSettings.mockResolvedValue({ ...BASE_SETTINGS })
  mockSaveSettings.mockResolvedValue(undefined)
})

function Harness({ captureRef }: { captureRef: React.MutableRefObject<ReturnType<typeof useSettings> | null> }) {
  const ctx = useSettings()
  useEffect(() => { captureRef.current = ctx })
  return null
}

function renderContext() {
  const ref = { current: null as ReturnType<typeof useSettings> | null }
  render(
    <SettingsProvider>
      <Harness captureRef={ref} />
    </SettingsProvider>
  )
  return ref
}

describe('SettingsContext.update', () => {
  it('optimistic-then-confirm: flips field before save resolves', async () => {
    let resolveSave!: () => void
    const savePromise = new Promise<void>(res => { resolveSave = res })
    mockSaveSettings.mockReturnValue(savePromise)

    const ref = renderContext()
    await waitFor(() => expect(ref.current?.settings).not.toBeNull())

    act(() => { void ref.current!.update({ auto_export: true }) })
    expect(ref.current!.settings?.auto_export).toBe(true)

    resolveSave()
    await waitFor(() => expect(mockSaveSettings).toHaveBeenCalled())
  })

  it("merge, don't clobber: sibling fields are preserved in saved object", async () => {
    const ref = renderContext()
    await waitFor(() => expect(ref.current?.settings).not.toBeNull())

    await act(async () => { await ref.current!.update({ auto_export: true }) })

    const saved = mockSaveSettings.mock.calls[0][0] as SettingsData
    expect(saved.auto_export).toBe(true)
    expect(saved.selected_apps).toEqual(BASE_SETTINGS.selected_apps)
    expect(saved.confirmed_model).toBe(BASE_SETTINGS.confirmed_model)
  })

  it('no lost update: two rapid updates both land in the optimistic state', async () => {
    mockSaveSettings.mockReturnValue(new Promise(() => {}))

    const ref = renderContext()
    await waitFor(() => expect(ref.current?.settings).not.toBeNull())

    act(() => {
      void ref.current!.update({ auto_export: true })
      void ref.current!.update({ allow_editing: true })
    })

    expect(ref.current!.settings?.auto_export).toBe(true)
    expect(ref.current!.settings?.allow_editing).toBe(true)
  })

  it('failure re-syncs: refresh is called when saveSettings rejects', async () => {
    mockSaveSettings.mockRejectedValue(new Error('disk full'))

    const ref = renderContext()
    await waitFor(() => expect(ref.current?.settings).not.toBeNull())

    const getCallsBefore = mockGetSettings.mock.calls.length

    await act(async () => {
      await ref.current!.update({ auto_export: true }).catch(() => {})
      await new Promise(r => setTimeout(r, 0))
    })

    expect(mockGetSettings.mock.calls.length).toBeGreaterThan(getCallsBefore)
  })
})
