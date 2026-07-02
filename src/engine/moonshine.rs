use anyhow::{Context, Result};
use hf_hub::api::sync::Api;
use ndarray::IxDyn;
use ort::session::Session;
use ort::value::{DynValue, Tensor};
use std::path::{Path, PathBuf};
use tokenizers::Tokenizer;

use super::TranscriptionEngine;

const MOONSHINE_REPO: &str = "UsefulSensors/moonshine";
// hf-hub 0.3 cannot download non-LFS (git-tracked) files; fetch the tokenizer directly.
const TOKENIZER_URL_BASE: &str =
    "https://huggingface.co/UsefulSensors/moonshine/resolve/main/ctranslate2";
// BOS=<|startoftranscript|>, EOS=<|endoftext|> — hardcoded from moonshine Python source.
const BOS_TOKEN: i64 = 1;
const EOS_TOKEN: i64 = 2;
const MAX_DECODE_TOKENS: usize = 100;

pub struct MoonshineModels {
    pub preprocess: PathBuf,
    pub encode: PathBuf,
    pub decoder_init: PathBuf,
    pub decoder_step: PathBuf,
    pub tokenizer: PathBuf,
}

/// Resolve Moonshine ONNX model files from HuggingFace Hub.
/// Files are cached locally by hf-hub on first access.
///
/// Repo layout (UsefulSensors/moonshine):
///   onnx/{size}/preprocess.onnx
///   onnx/{size}/encode.onnx
///   onnx/{size}/uncached_decode.onnx   ← first-token decoder (no KV cache)
///   onnx/{size}/cached_decode.onnx     ← autoregressive decoder (with KV cache)
///
/// The tokenizer.json is a non-LFS git-tracked file; hf-hub 0.3 cannot download those,
/// so we fetch it directly with ureq and cache it alongside the ONNX files.
pub fn resolve_moonshine_models(size: &str) -> Result<MoonshineModels> {
    let api = Api::new().context("Failed to init HuggingFace API")?;
    let repo = api.model(MOONSHINE_REPO.to_string());

    let preprocess = repo
        .get(&format!("onnx/{size}/preprocess.onnx"))
        .with_context(|| format!("Failed to download onnx/{size}/preprocess.onnx"))?;
    let encode = repo
        .get(&format!("onnx/{size}/encode.onnx"))
        .with_context(|| format!("Failed to download onnx/{size}/encode.onnx"))?;
    let decoder_init = repo
        .get(&format!("onnx/{size}/uncached_decode.onnx"))
        .with_context(|| format!("Failed to download onnx/{size}/uncached_decode.onnx"))?;
    let decoder_step = repo
        .get(&format!("onnx/{size}/cached_decode.onnx"))
        .with_context(|| format!("Failed to download onnx/{size}/cached_decode.onnx"))?;

    // Cache tokenizer beside the ONNX files (all land in the same snapshot dir).
    let tokenizer = preprocess
        .parent()
        .context("ONNX path has no parent")?
        .join("tokenizer.json");
    if !tokenizer.exists() {
        download_to_file(
            &format!("{TOKENIZER_URL_BASE}/{size}/tokenizer.json"),
            &tokenizer,
        )
        .context("Failed to download moonshine tokenizer.json")?;
    }

    Ok(MoonshineModels {
        preprocess,
        encode,
        decoder_init,
        decoder_step,
        tokenizer,
    })
}

fn download_to_file(url: &str, dest: &Path) -> Result<()> {
    use std::io::Read;
    let response = ureq::get(url)
        .call()
        .with_context(|| format!("GET {url}"))?;
    // Read the full body before creating the file, so a failed download can't
    // leave a truncated file behind for the exists() cache check to pick up.
    let mut body = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut body)
        .context("Failed to read response body")?;
    std::fs::write(dest, &body)?;
    Ok(())
}

pub struct MoonshineEngine {
    preprocess: Session,
    encode: Session,
    decoder_init: Session,
    decoder_step: Session,
    tokenizer: Tokenizer,
    model_label: String,
}

impl MoonshineEngine {
    pub fn load(models: &MoonshineModels, model_label: impl Into<String>) -> Result<Self> {
        let preprocess = Session::builder()
            .context("session builder")?
            .commit_from_file(&models.preprocess)
            .context("load preprocess.onnx")?;
        let encode = Session::builder()
            .context("session builder")?
            .commit_from_file(&models.encode)
            .context("load encode.onnx")?;
        let decoder_init = Session::builder()
            .context("session builder")?
            .commit_from_file(&models.decoder_init)
            .context("load uncached_decode.onnx")?;
        let decoder_step = Session::builder()
            .context("session builder")?
            .commit_from_file(&models.decoder_step)
            .context("load cached_decode.onnx")?;

        let tokenizer = Tokenizer::from_file(&models.tokenizer)
            .map_err(|e| anyhow::anyhow!("Failed to load moonshine tokenizer: {e}"))?;

        Ok(Self {
            preprocess,
            encode,
            decoder_init,
            decoder_step,
            tokenizer,
            model_label: model_label.into(),
        })
    }
}

// ─── helpers ──────────────────────────────────────────────────────────────────

fn f32_tensor(data: Vec<f32>, shape: Vec<i64>) -> Result<DynValue> {
    Ok(Tensor::<f32>::from_array((shape, data))
        .context("build f32 tensor")?
        .into_dyn())
}

fn i32_tensor(data: Vec<i32>, shape: Vec<i64>) -> Result<DynValue> {
    Ok(Tensor::<i32>::from_array((shape, data))
        .context("build i32 tensor")?
        .into_dyn())
}

fn argmax(logits: &[f32]) -> i64 {
    logits
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Less))
        .map(|(i, _)| i as i64)
        .unwrap_or(0)
}

// ─── TranscriptionEngine impl ─────────────────────────────────────────────────
//
// Session interface (all inputs/outputs use positional `args_N` names):
//
//   preprocess:       args_0=[1,samples]          → sequential=[1,T,C]
//   encode:           args_0=[1,T,C], args_1=[1]  → layer_normalization_12=[1,T,H]
//   uncached_decode:  args_0=enc, args_1=[1,1], args_2=[1]
//                     → reversible_embedding (logits) + 24 KV tensors
//   cached_decode:    args_0=enc, args_1=[1,1], args_2=[1], args_3..args_26=KV
//                     → reversible_embedding (logits) + 24 new KV tensors

impl TranscriptionEngine for MoonshineEngine {
    fn transcribe(&mut self, audio: &[f32], _sample_rate: u32) -> Result<String> {
        // 1. Preprocess: raw audio → mel features
        let audio_tensor =
            f32_tensor(audio.to_vec(), vec![1, audio.len() as i64]).context("preprocess input")?;
        let (mel_data, mel_shape, seq_len) = {
            let pre_out = self
                .preprocess
                .run(vec![("args_0".to_string(), audio_tensor)])
                .context("preprocess run")?;
            let mel = pre_out["sequential"]
                .try_extract_array::<f32>()
                .context("extract mel features")?;
            let shape: Vec<i64> = mel.shape().iter().map(|&s| s as i64).collect();
            // seq_len = number of time frames in the mel spectrogram (axis 1 of [1, T, C]).
            // encode args_1 and decoder args_2 both expect int32.
            let seq_len = mel.shape()[1] as i32;
            (mel.iter().copied().collect::<Vec<f32>>(), shape, seq_len)
        };

        // 2. Encode: mel features + seq_len → encoder hidden states
        let encoder_arr: ndarray::ArrayD<f32> = {
            let mel_tensor = f32_tensor(mel_data, mel_shape).context("encode input")?;
            let seq_len_tensor = i32_tensor(vec![seq_len], vec![1]).context("seq_len tensor")?;

            let enc_out = self
                .encode
                .run(vec![
                    ("args_0".to_string(), mel_tensor),
                    ("args_1".to_string(), seq_len_tensor),
                ])
                .context("encode run")?;
            enc_out["layer_normalization_12"]
                .try_extract_array::<f32>()
                .context("extract encoder output")?
                .to_owned()
        };

        // Rebuild encoder DynValue for each decode call (cheap for tiny: ~[1, T, 288]).
        let make_enc = || -> Result<DynValue> {
            let shape: Vec<i64> = encoder_arr.shape().iter().map(|&s| s as i64).collect();
            f32_tensor(encoder_arr.iter().copied().collect(), shape)
        };
        let make_seq_len = || i32_tensor(vec![seq_len], vec![1]);

        // 3. Uncached decode (first token from BOS).
        // Input order: args_0=token_ids(int32), args_1=encoder(float), args_2=seq_len(int32)
        let (first_token, mut kv_cache) = {
            let init_out = self
                .decoder_init
                .run(vec![
                    ("args_0".to_string(), i32_tensor(vec![BOS_TOKEN as i32], vec![1, 1])?),
                    ("args_1".to_string(), make_enc()?),
                    ("args_2".to_string(), make_seq_len()?),
                ])
                .context("uncached_decode run")?;

            let first = {
                let lv = init_out["reversible_embedding"]
                    .try_extract_array::<f32>()
                    .context("extract init logits")?;
                let flat = lv
                    .view()
                    .into_shape_with_order(IxDyn(&[lv.len()]))
                    .context("flatten init logits")?;
                argmax(flat.as_slice().context("init logits not contiguous")?)
            };

            // Collect the KV cache (all outputs except logits), preserving output order.
            let kv: Vec<DynValue> = init_out
                .into_iter()
                .filter(|(k, _)| *k != "reversible_embedding")
                .map(|(_, v)| v)
                .collect();

            (first, kv)
        };

        if first_token == EOS_TOKEN {
            return Ok(String::new());
        }
        let mut tokens: Vec<i64> = vec![first_token];

        // 4. Cached decode loop: args_0=last_token, args_1=enc, args_2=seq_len,
        //    args_3.. = prior KV cache tensors.
        for _ in 1..MAX_DECODE_TOKENS {
            let last = *tokens.last().unwrap();

            // Input order matches uncached_decode: token_ids, encoder, seq_len, KV...
            let mut step_inputs: Vec<(String, DynValue)> = vec![
                ("args_0".to_string(), i32_tensor(vec![last as i32], vec![1, 1])?),
                ("args_1".to_string(), make_enc()?),
                ("args_2".to_string(), make_seq_len()?),
            ];
            for (i, v) in kv_cache.into_iter().enumerate() {
                step_inputs.push((format!("args_{}", i + 3), v));
            }

            let (next_token, new_kv) = {
                let step_out = self
                    .decoder_step
                    .run(step_inputs)
                    .context("cached_decode run")?;

                let tok = {
                    let lv = step_out["reversible_embedding"]
                        .try_extract_array::<f32>()
                        .context("extract step logits")?;
                    let flat = lv
                        .view()
                        .into_shape_with_order(IxDyn(&[lv.len()]))
                        .context("flatten step logits")?;
                    argmax(flat.as_slice().context("step logits not contiguous")?)
                };

                let kv: Vec<DynValue> = step_out
                    .into_iter()
                    .filter(|(k, _)| *k != "reversible_embedding")
                    .map(|(_, v)| v)
                    .collect();

                (tok, kv)
            };

            kv_cache = new_kv;

            if next_token == EOS_TOKEN {
                break;
            }
            tokens.push(next_token);
        }

        // 5. Decode token IDs to text.
        let ids: Vec<u32> = tokens.iter().map(|&t| t as u32).collect();
        self.tokenizer
            .decode(&ids, true)
            .map_err(|e| anyhow::anyhow!("tokenizer decode: {e}"))
    }

    fn name(&self) -> &str {
        "moonshine"
    }

    fn model_label(&self) -> &str {
        &self.model_label
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn _assert_trait_object(_: Box<dyn TranscriptionEngine>) {}

    #[allow(dead_code)]
    fn _moonshine_is_trait_object(e: MoonshineEngine) {
        _assert_trait_object(Box::new(e));
    }
}
