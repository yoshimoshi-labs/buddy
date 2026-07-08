import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, act, waitFor } from '@testing-library/react'
import { SettingsProvider, useSettings, type SettingsData } from '../SettingsContext'
import React, { useEffect, useRef } from 'react'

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
}

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}))

import { invoke } from '@tauri-apps/api/core'
const mockInvoke = vi.mocked(invoke)

beforeEach(() => {
  vi.clearAllMocks()
  mockInvoke.mockImplementation(async (cmd) => {
    if (cmd === 'get_settings') return { ...BASE_SETTINGS }
    if (cmd === 'save_settings') return undefined
  })
})

function useSettingsCapture() {
  const ref = useRef<ReturnType<typeof useSettings> | null>(null)
  const ctx = useSettings()
  useEffect(() => { ref.current = ctx })
  return ref
}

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
    mockInvoke.mockImplementation(async (cmd) => {
      if (cmd === 'get_settings') return { ...BASE_SETTINGS }
      if (cmd === 'save_settings') { await savePromise; return undefined }
    })

    const ref = renderContext()
    await waitFor(() => expect(ref.current?.settings).not.toBeNull())

    act(() => { void ref.current!.update({ auto_export: true }) })
    expect(ref.current!.settings?.auto_export).toBe(true)

    resolveSave()
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('save_settings', expect.anything())
    )
  })

  it('merge, don\'t clobber: sibling fields are preserved in saved object', async () => {
    const ref = renderContext()
    await waitFor(() => expect(ref.current?.settings).not.toBeNull())

    await act(async () => { await ref.current!.update({ auto_export: true }) })

    const saveCall = mockInvoke.mock.calls.find(c => c[0] === 'save_settings')
    const saved = (saveCall![1] as { newSettings: SettingsData }).newSettings
    expect(saved.auto_export).toBe(true)
    expect(saved.selected_apps).toEqual(BASE_SETTINGS.selected_apps)
    expect(saved.confirmed_model).toBe(BASE_SETTINGS.confirmed_model)
  })

  it('no lost update: two rapid updates both land in the optimistic state', async () => {
    // saves never resolve so refresh() is not triggered — we verify purely optimistic state
    mockInvoke.mockImplementation(async (cmd) => {
      if (cmd === 'get_settings') return { ...BASE_SETTINGS }
      if (cmd === 'save_settings') return new Promise(() => {})
    })

    const ref = renderContext()
    await waitFor(() => expect(ref.current?.settings).not.toBeNull())

    act(() => {
      void ref.current!.update({ auto_export: true })
      void ref.current!.update({ allow_editing: true })
    })

    expect(ref.current!.settings?.auto_export).toBe(true)
    expect(ref.current!.settings?.allow_editing).toBe(true)
  })

  it('failure re-syncs: refresh is called when save_settings rejects', async () => {
    mockInvoke.mockImplementation(async (cmd) => {
      if (cmd === 'get_settings') return { ...BASE_SETTINGS }
      if (cmd === 'save_settings') throw new Error('disk full')
    })

    const ref = renderContext()
    await waitFor(() => expect(ref.current?.settings).not.toBeNull())

    const getCallsBefore = mockInvoke.mock.calls.filter(c => c[0] === 'get_settings').length

    await act(async () => {
      await ref.current!.update({ auto_export: true }).catch(() => {})
      // allow microtasks to flush
      await new Promise(r => setTimeout(r, 0))
    })

    const getCallsAfter = mockInvoke.mock.calls.filter(c => c[0] === 'get_settings').length
    expect(getCallsAfter).toBeGreaterThan(getCallsBefore)
  })
})
