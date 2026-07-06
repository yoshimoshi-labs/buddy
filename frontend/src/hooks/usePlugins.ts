import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import type { ActiveThread, LineSelection, LLMThread, PluginConfig } from '../plugins/types'

const STREAM_INTERVAL_MS = 55

export function usePlugins() {
  const [selection, setSelection] = useState<LineSelection | null>(null)
  const [threads, setThreads] = useState<ActiveThread[]>([])
  const [plugins, setPlugins] = useState<PluginConfig[]>([])
  const [pluginRender, setPluginRender] = useState<'inline' | 'panel'>('inline')

  const fetchPlugins = () => {
    invoke<PluginConfig[]>('get_plugins').then(setPlugins).catch(() => {})
  }

  useEffect(() => {
    fetchPlugins()
    invoke<{ plugin_render: string }>('get_settings')
      .then(s => setPluginRender(s.plugin_render === 'panel' ? 'panel' : 'inline'))
      .catch(() => {})

    window.addEventListener('focus', fetchPlugins)
    return () => {
      window.removeEventListener('focus', fetchPlugins)
      intervalsRef.current.forEach(iv => clearInterval(iv))
      intervalsRef.current.clear()
    }
  }, [])

  const intervalsRef = useRef<Map<string, ReturnType<typeof setInterval>>>(new Map())

  function startStreaming(thread: LLMThread) {
    const words = thread.response.split(' ')
    let idx = 0

    setThreads(prev => {
      const exists = prev.some(t => t.id === thread.id)
      if (exists) {
        return prev.map(t => t.id === thread.id ? { ...t, response: '', streaming: true } : t)
      }
      return [...prev, { ...thread, response: '', streaming: true, visible: true }]
    })

    const iv = setInterval(() => {
      idx++
      setThreads(prev => prev.map(t =>
        t.id === thread.id
          ? { ...t, response: words.slice(0, idx).join(' '), streaming: idx < words.length }
          : t
      ))
      if (idx >= words.length) {
        clearInterval(iv)
        intervalsRef.current.delete(thread.id)
      }
    }, STREAM_INTERVAL_MS)

    // Cancel any previous stream for this thread id
    const prev = intervalsRef.current.get(thread.id)
    if (prev) clearInterval(prev)
    intervalsRef.current.set(thread.id, iv)
  }

  async function invokePlugin(pluginId: string, customPrompt?: string, onError?: (msg: string) => void) {
    if (!selection) return
    try {
      const thread = await invoke<LLMThread>('invoke_plugin', {
        pluginId,
        selection,
        customPrompt: customPrompt ?? null,
      })
      startStreaming(thread)
      setSelection(null)
    } catch (e) {
      console.error('invoke_plugin failed:', e)
      onError?.(String(e))
    }
  }

  function dismissThread(threadId: string) {
    setThreads(prev => prev.map(t => t.id === threadId ? { ...t, visible: false } : t))
  }

  async function rerunThread(threadId: string, onError?: (msg: string) => void) {
    try {
      const updated = await invoke<LLMThread>('rerun_plugin', { threadId })
      startStreaming(updated)
    } catch (e) {
      console.error('rerun_plugin failed:', e)
      onError?.(String(e))
    }
  }

  return { selection, setSelection, threads, plugins, pluginRender, invokePlugin, rerunThread, dismissThread }
}
