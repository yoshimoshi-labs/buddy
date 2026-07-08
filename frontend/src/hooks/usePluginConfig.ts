import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import type { PluginConfig } from '../plugins/types'

/** Plugin list + render preference. Refetches plugins on window focus so
 *  hand-edits to plugins.json show up without a restart. */
export function usePluginConfig() {
  const [plugins, setPlugins] = useState<PluginConfig[]>([])
  const [pluginRender, setPluginRender] = useState<'inline' | 'panel'>('inline')

  useEffect(() => {
    const fetchPlugins = () => {
      invoke<PluginConfig[]>('get_plugins').then(setPlugins).catch(() => {})
    }
    const fetchRender = () => {
      invoke<{ plugin_render: string }>('get_settings')
        .then(s => setPluginRender(s.plugin_render === 'panel' ? 'panel' : 'inline'))
        .catch(() => {})
    }
    fetchPlugins()
    fetchRender()

    const onRenderChange = (e: Event) => {
      const value = (e as CustomEvent<string>).detail
      setPluginRender(value === 'panel' ? 'panel' : 'inline')
    }

    window.addEventListener('focus', fetchPlugins)
    window.addEventListener('focus', fetchRender)
    window.addEventListener('plugin-render-change', onRenderChange)
    return () => {
      window.removeEventListener('focus', fetchPlugins)
      window.removeEventListener('focus', fetchRender)
      window.removeEventListener('plugin-render-change', onRenderChange)
    }
  }, [])

  return { plugins, pluginRender }
}
