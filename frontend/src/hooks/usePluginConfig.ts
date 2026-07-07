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
    fetchPlugins()
    invoke<{ plugin_render: string }>('get_settings')
      .then(s => setPluginRender(s.plugin_render === 'panel' ? 'panel' : 'inline'))
      .catch(() => {})

    window.addEventListener('focus', fetchPlugins)
    return () => window.removeEventListener('focus', fetchPlugins)
  }, [])

  return { plugins, pluginRender }
}
