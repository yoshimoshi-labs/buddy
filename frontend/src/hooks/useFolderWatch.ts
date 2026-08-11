import { useCallback, useEffect, useState } from 'react'
import * as backend from '../lib/backend'
import type { WatchRuleDto } from '../session/types'

export interface FolderWatch {
  /** All configured watch rules, each with its own activity log. */
  rules: WatchRuleDto[]
  /** Create a rule for input → output. Rejects on invalid folders. */
  addRule: (input: string, output: string, format: 'txt' | 'md') => Promise<WatchRuleDto>
  /** Rename a rule (folder/format edits are rejected while it's enabled). */
  updateRule: (
    id: string,
    patch: { name?: string; input?: string; output?: string; format?: 'txt' | 'md' },
  ) => Promise<void>
  /** Pause or resume a rule. */
  toggleRule: (id: string, enabled: boolean) => Promise<void>
  /** Delete a rule and its activity log. */
  deleteRule: (id: string) => Promise<void>
}

/**
 * Owns the watched-folder state. Hydrates from `get_folder_watch` on mount and
 * stays live off the shared `session-event` stream (`watch-entry-update`) — the
 * frontend never polls. Each activity entry carries its `rule_id`, so a live
 * update is routed into the log of its owning rule.
 *
 * Instantiated once at the app root so the Files screen sees one source of truth.
 */
export function useFolderWatch(): FolderWatch {
  const [rules, setRules] = useState<WatchRuleDto[]>([])

  useEffect(() => {
    backend.getFolderWatch()
      .then(w => setRules(w.rules))
      .catch(e => console.error('get_folder_watch failed:', e))

    const unlisten = backend.onSessionEvent(ev => {
      if (ev.kind === 'watch-entry-update') {
        const entry = ev.entry
        setRules(prev =>
          prev.map(rule => {
            if (rule.id !== entry.rule_id) return rule
            const rest = rule.entries.filter(e => e.path !== entry.path)
            return { ...rule, entries: [entry, ...rest] }
          }),
        )
      }
    })

    return () => {
      unlisten.then(u => u())
    }
  }, [])

  const addRule = useCallback(
    async (input: string, output: string, format: 'txt' | 'md') => {
      const rule = await backend.addWatchRule(input, output, format)
      setRules(prev => [rule, ...prev])
      return rule
    },
    [],
  )

  // Merge a rule returned by a command into state, preserving the live activity
  // log we already hold (the command's DTO carries the same entries, but the
  // event stream is the authority on the log).
  const mergeRule = useCallback((updated: WatchRuleDto) => {
    setRules(prev =>
      prev.map(r => (r.id === updated.id ? { ...updated, entries: r.entries } : r)),
    )
  }, [])

  const updateRule = useCallback(
    async (
      id: string,
      patch: { name?: string; input?: string; output?: string; format?: 'txt' | 'md' },
    ) => {
      const updated = await backend.updateWatchRule(id, patch)
      mergeRule(updated)
    },
    [mergeRule],
  )

  const toggleRule = useCallback(
    async (id: string, enabled: boolean) => {
      const updated = await backend.setWatchRuleEnabled(id, enabled)
      mergeRule(updated)
    },
    [mergeRule],
  )

  const deleteRule = useCallback(async (id: string) => {
    await backend.deleteWatchRule(id)
    setRules(prev => prev.filter(r => r.id !== id))
  }, [])

  return { rules, addRule, updateRule, toggleRule, deleteRule }
}
