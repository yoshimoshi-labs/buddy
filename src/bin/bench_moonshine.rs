/// Benchmark harness for MoonshineEngine (Task 2.3).
/// Downloads moonshine-tiny ONNX models on first run; cached by hf-hub.
///
/// Usage:
///   cargo run --bin bench_moonshine
///
/// Set ORT_DYLIB_PATH if libonnxruntime.dylib is not on the system library path.

use buddy::engine::moonshine::{resolve_moonshine_models, MoonshineEngine};
use buddy::engine::TranscriptionEngine;

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    log::info!("Resolving moonshine-tiny models (downloading on first run)…");
    let models = resolve_moonshine_models("tiny")?;

    log::info!("Loading sessions…");
    let mut engine = MoonshineEngine::load(&models, "moonshine-tiny")?;

    // 3-second silent fixture: exercises the full pipeline and gives a latency floor.
    let samples: Vec<f32> = vec![0.0f32; 16_000 * 3];

    log::info!("Warming up (1 dry run)…");
    let _ = engine.transcribe(&samples, 16_000)?;

    log::info!("Benchmarking (5 runs)…");
    let mut total_ms = 0u128;
    const RUNS: usize = 5;
    for i in 0..RUNS {
        let t0 = std::time::Instant::now();
        let text = engine.transcribe(&samples, 16_000)?;
        let ms = t0.elapsed().as_millis();
        total_ms += ms;
        log::info!("  run {}: {}ms  output: {:?}", i + 1, ms, text);
    }

    let avg_ms = total_ms / RUNS as u128;
    log::info!("Average latency: {}ms (target: <300ms on real speech)", avg_ms);
    if avg_ms < 300 {
        log::info!("✓ Within performance target");
    } else {
        log::warn!("✗ Exceeds 300ms — validate on real speech; silence may take longer");
    }

    Ok(())
}
