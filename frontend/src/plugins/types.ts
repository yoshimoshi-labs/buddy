export interface PluginConfig {
  id: string
  name: string
  provider: string
  model: string
  template: string
}

export interface LineSelection {
  start: number
  end: number
  override_text?: string
}

export interface LLMThread {
  id: string
  plugin_id: string
  plugin_name: string
  selection: LineSelection
  anchor: number
  prompt: string
  response: string
  provider: string
  model: string
  timestamp_ms: number
}

export interface ActiveThread extends LLMThread {
  streaming: boolean
  visible: boolean
}
