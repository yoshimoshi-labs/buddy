//! Owns the full lifecycle of a single plugin run: config lookup, prompt
//! expansion, provider construction, streaming, event emission, and mutation
//! application. Command handlers become thin adapters that parse wire types
//! and call into here.

use std::sync::Arc;

use uuid::Uuid;

use crate::plugins::{CompletionRequest, ProviderKind};
use crate::session::{Anchor, LLMThread, Mutation, Selection, SessionEvent, ThreadDto, Turn};

use super::{PluginService, SessionService};

pub struct RunRequest {
    pub plugin_id: String,
    pub selection: Selection,
    pub anchor: Anchor,
    pub custom_prompt: Option<String>,
}

pub struct PluginRunner {
    plugins: Arc<PluginService>,
    session: Arc<SessionService>,
}

impl PluginRunner {
    pub fn new(plugins: Arc<PluginService>, session: Arc<SessionService>) -> Self {
        Self { plugins, session }
    }

    /// Fresh invocation: resolve → placeholder → stream → AddThread.
    pub async fn run(&self, req: RunRequest) -> Result<(), String> {
        let resolved = self.plugins.resolve_invocation(
            &req.plugin_id,
            &req.selection.text,
            req.custom_prompt,
        )?;

        let thread_id = Uuid::new_v4();

        let placeholder = LLMThread {
            id: thread_id,
            plugin_id: req.plugin_id.clone(),
            plugin_name: resolved.plugin_name.clone(),
            anchor: req.anchor.clone(),
            selection: req.selection.clone(),
            turns: vec![Turn::user(&resolved.prompt)],
            provider: resolved.provider.as_str().to_string(),
            model: resolved.model.clone(),
        };
        self.session
            .emit_raw(&SessionEvent::ThreadStarted { thread: ThreadDto::from(&placeholder) });

        let completion_req = CompletionRequest {
            model: resolved.model.clone(),
            turns: vec![Turn::user(resolved.prompt.clone())],
        };

        match self.stream(completion_req, resolved.provider, thread_id).await {
            Ok(response) => {
                let thread = LLMThread {
                    id: thread_id,
                    plugin_id: req.plugin_id,
                    plugin_name: resolved.plugin_name,
                    anchor: req.anchor,
                    selection: req.selection,
                    turns: vec![Turn::user(resolved.prompt), Turn::assistant(response)],
                    provider: resolved.provider.as_str().to_string(),
                    model: resolved.model,
                };
                self.session.apply(Mutation::AddThread(thread));
                Ok(())
            }
            Err(e) => {
                log::error!("invoke_plugin LLM call failed: {e}");
                self.session.emit_raw(&SessionEvent::ThreadError {
                    thread_id: thread_id.to_string(),
                    error: e.clone(),
                });
                Err(e)
            }
        }
    }

    /// Rerun an existing thread: resolve_rerun → placeholder → stream → AppendTurns.
    pub async fn rerun(&self, thread_id: Uuid) -> Result<(), String> {
        let thread = self
            .session
            .with_session(|s| s.threads.iter().find(|t| t.id == thread_id).cloned())
            .ok_or_else(|| format!("Thread not found: {thread_id}"))?;

        let (prompt, model, provider) = self.plugins.resolve_rerun(&thread);

        self.session
            .emit_raw(&SessionEvent::ThreadStarted { thread: ThreadDto::from(&thread) });

        let mut turns = thread.turns.clone();
        turns.push(Turn::user(&prompt));
        let req = CompletionRequest { model, turns };

        match self.stream(req, provider, thread_id).await {
            Ok(response) => {
                self.session.apply(Mutation::AppendTurns {
                    thread_id,
                    turns: vec![Turn::user(prompt), Turn::assistant(response)],
                });
                Ok(())
            }
            Err(e) => {
                log::error!("rerun_plugin LLM call failed: {e}");
                self.session.emit_raw(&SessionEvent::ThreadError {
                    thread_id: thread_id.to_string(),
                    error: e.clone(),
                });
                Err(e)
            }
        }
    }

    /// Run the blocking streaming loop, emitting `ThreadDelta` events as chunks arrive.
    async fn stream(
        &self,
        req: CompletionRequest,
        provider: ProviderKind,
        thread_id: Uuid,
    ) -> Result<String, String> {
        let session = Arc::clone(&self.session);
        let thread_id_str = thread_id.to_string();
        tokio::task::spawn_blocking(move || {
            let provider = provider.build();
            let mut full = String::new();
            provider
                .stream_complete(&req, &mut |delta| {
                    full.push_str(delta);
                    session.emit_raw(&SessionEvent::ThreadDelta {
                        thread_id: thread_id_str.clone(),
                        delta: delta.to_string(),
                    });
                })
                .map_err(|e| e.to_string())?;
            Ok(full)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use crate::plugins::LLMProvider;
    use crate::session::SessionEvent;
    use crate::services::EventSink;
    use crate::store::SessionStore;

    // ── fake provider ──────────────────────────────────────────────────────

    struct FakeProvider {
        chunks: Vec<String>,
    }

    impl LLMProvider for FakeProvider {
        fn name(&self) -> &str {
            "fake"
        }

        fn stream_complete(
            &self,
            _req: &CompletionRequest,
            on_delta: &mut dyn FnMut(&str),
        ) -> anyhow::Result<String> {
            let mut full = String::new();
            for chunk in &self.chunks {
                on_delta(chunk);
                full.push_str(chunk);
            }
            Ok(full)
        }
    }

    struct ErrorProvider;

    impl LLMProvider for ErrorProvider {
        fn name(&self) -> &str {
            "error"
        }

        fn stream_complete(
            &self,
            _req: &CompletionRequest,
            _on_delta: &mut dyn FnMut(&str),
        ) -> anyhow::Result<String> {
            Err(anyhow::anyhow!("provider error"))
        }
    }

    // ── fake sink ──────────────────────────────────────────────────────────

    #[derive(Default)]
    struct FakeSink {
        events: Mutex<Vec<serde_json::Value>>,
    }

    impl EventSink for FakeSink {
        fn emit_json(&self, _event: &str, payload: serde_json::Value) {
            self.events.lock().unwrap().push(payload);
        }
    }

    // ── injectable PluginRunner ────────────────────────────────────────────

    /// A thin runner variant that accepts a boxed provider instead of building
    /// one from `ProviderKind`. Only available in tests.
    struct InjectableRunner {
        plugins: Arc<PluginService>,
        session: Arc<SessionService>,
        provider: Arc<dyn LLMProvider>,
    }

    impl InjectableRunner {
        async fn run_with_provider(
            &self,
            req: RunRequest,
        ) -> Result<(), String> {
            let resolved = self.plugins.resolve_invocation(
                &req.plugin_id,
                &req.selection.text,
                req.custom_prompt,
            )?;

            let thread_id = Uuid::new_v4();
            let placeholder = LLMThread {
                id: thread_id,
                plugin_id: req.plugin_id.clone(),
                plugin_name: resolved.plugin_name.clone(),
                anchor: req.anchor.clone(),
                selection: req.selection.clone(),
                turns: vec![Turn::user(&resolved.prompt)],
                provider: "fake".to_string(),
                model: resolved.model.clone(),
            };
            self.session.emit_raw(&SessionEvent::ThreadStarted {
                thread: ThreadDto::from(&placeholder),
            });

            let completion_req = CompletionRequest {
                model: resolved.model.clone(),
                turns: vec![Turn::user(resolved.prompt.clone())],
            };

            let session = Arc::clone(&self.session);
            let provider = Arc::clone(&self.provider);
            let thread_id_str = thread_id.to_string();
            let result = tokio::task::spawn_blocking(move || {
                let mut full = String::new();
                provider
                    .stream_complete(&completion_req, &mut |delta| {
                        full.push_str(delta);
                        session.emit_raw(&SessionEvent::ThreadDelta {
                            thread_id: thread_id_str.clone(),
                            delta: delta.to_string(),
                        });
                    })
                    .map_err(|e| e.to_string())?;
                Ok(full)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);

            match result {
                Ok(response) => {
                    let thread = LLMThread {
                        id: thread_id,
                        plugin_id: req.plugin_id,
                        plugin_name: resolved.plugin_name,
                        anchor: req.anchor,
                        selection: req.selection,
                        turns: vec![Turn::user(resolved.prompt), Turn::assistant(response)],
                        provider: "fake".to_string(),
                        model: resolved.model,
                    };
                    self.session.apply(Mutation::AddThread(thread));
                    Ok(())
                }
                Err(e) => {
                    self.session.emit_raw(&SessionEvent::ThreadError {
                        thread_id: thread_id.to_string(),
                        error: e.clone(),
                    });
                    Err(e)
                }
            }
        }
    }

    fn make_session(sink: Arc<FakeSink>) -> Arc<SessionService> {
        let store = Arc::new(SessionStore::new());
        Arc::new(SessionService::new(sink, store))
    }

    fn make_plugins() -> Arc<PluginService> {
        use crate::services::SettingsService;
        Arc::new(PluginService::new(Arc::new(SettingsService::new())))
    }

    fn custom_req() -> RunRequest {
        RunRequest {
            plugin_id: "custom".to_string(),
            selection: Selection { item_ids: vec![], text: String::new() },
            anchor: Anchor::Top,
            custom_prompt: Some("hello".to_string()),
        }
    }

    #[tokio::test]
    async fn run_emits_started_deltas_then_adds_thread() {
        let sink = Arc::new(FakeSink::default());
        let session = make_session(Arc::clone(&sink));
        let plugins = make_plugins();

        let runner = InjectableRunner {
            plugins,
            session: Arc::clone(&session),
            provider: Arc::new(FakeProvider {
                chunks: vec!["Hello".to_string(), " world".to_string()],
            }),
        };

        runner.run_with_provider(custom_req()).await.unwrap();

        let events = sink.events.lock().unwrap();
        let kinds: Vec<&str> = events
            .iter()
            .filter_map(|e| e.get("kind").and_then(|k| k.as_str()))
            .collect();

        assert!(kinds.contains(&"thread-started"), "missing thread-started: {kinds:?}");
        assert!(kinds.iter().filter(|&&k| k == "thread-delta").count() == 2);
        assert!(kinds.contains(&"thread-upserted"), "missing thread-upserted: {kinds:?}");
        assert!(!kinds.contains(&"thread-error"), "unexpected thread-error: {kinds:?}");
    }

    #[tokio::test]
    async fn run_emits_thread_error_on_provider_failure() {
        let sink = Arc::new(FakeSink::default());
        let session = make_session(Arc::clone(&sink));
        let plugins = make_plugins();

        let runner = InjectableRunner {
            plugins,
            session: Arc::clone(&session),
            provider: Arc::new(ErrorProvider),
        };

        let result = runner.run_with_provider(custom_req()).await;
        assert!(result.is_err());

        let events = sink.events.lock().unwrap();
        let kinds: Vec<&str> = events
            .iter()
            .filter_map(|e| e.get("kind").and_then(|k| k.as_str()))
            .collect();

        assert!(kinds.contains(&"thread-started"));
        assert!(kinds.contains(&"thread-error"), "missing thread-error: {kinds:?}");
        assert!(!kinds.contains(&"thread-upserted"), "unexpected thread-upserted on error: {kinds:?}");
    }
}
