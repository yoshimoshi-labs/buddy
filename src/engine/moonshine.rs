use anyhow::{Context, Result};
use hf_hub::api::sync::Api;
use ndarray::IxDyn;
use ort::session::Session;
use ort::value::{DynValue, Tensor};
use std::path::PathBuf;
use tokenizers::Tokenizer;

use super::TranscriptionEngine;

const MOONSHINE_REPO: &str = "UsefulSensors/moonshine";
// Hardcoded from the moonshine Python source; BOS=<|startoftranscript|>, EOS=<|endoftext|>.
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
pub fn resolve_moonshine_models(size: &str) -> Result<MoonshineModels> {
    let api = Api::new().context("Failed to init HuggingFace API")?;
    let repo = api.model(MOONSHINE_REPO.to_string());
    Ok(MoonshineModels {
        preprocess: repo
            .get(&format!("{size}/preprocess.onnx"))
            .with_context(|| format!("Failed to download {size}/preprocess.onnx"))?,
        encode: repo
            .get(&format!("{size}/encode.onnx"))
            .with_context(|| format!("Failed to download {size}/encode.onnx"))?,
        decoder_init: repo
            .get(&format!("{size}/decoder_init.onnx"))
            .with_context(|| format!("Failed to download {size}/decoder_init.onnx"))?,
        decoder_step: repo
            .get(&format!("{size}/decoder_step.onnx"))
            .with_context(|| format!("Failed to download {size}/decoder_step.onnx"))?,
        tokenizer: repo
            .get("tokenizer.json")
            .context("Failed to download moonshine tokenizer.json")?,
    })
}

pub struct MoonshineEngine {
    preprocess: Session,
    encode: Session,
    decoder_init: Session,
    decoder_step: Session,
    tokenizer: Tokenizer,
    // Pre-resolved input/output names (derived from session metadata at load time).
    preprocess_input_name: String,
    encode_input_name: String,
    encode_output_name: String,
    dec_enc_input: String,
    dec_ids_input: String,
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
            .context("load decoder_init.onnx")?;
        let decoder_step = Session::builder()
            .context("session builder")?
            .commit_from_file(&models.decoder_step)
            .context("load decoder_step.onnx")?;

        let tokenizer = Tokenizer::from_file(&models.tokenizer)
            .map_err(|e| anyhow::anyhow!("Failed to load moonshine tokenizer: {e}"))?;

        // Cache input/output names so transcribe() doesn't need to borrow sessions while
        // SessionOutputs<'_> (which extends the mutable borrow) is still alive.
        let preprocess_input_name = preprocess
            .inputs
            .first()
            .context("preprocess has no inputs")?
            .name
            .clone();
        let encode_input_name = encode
            .inputs
            .first()
            .context("encode has no inputs")?
            .name
            .clone();
        let encode_output_name = encode
            .outputs
            .first()
            .context("encode has no outputs")?
            .name
            .clone();

        // Identify encoder and token inputs by name hint, then positional fallback.
        let dec_enc_input = decoder_init
            .inputs
            .iter()
            .find(|i| i.name.contains("encoder"))
            .or_else(|| decoder_init.inputs.first())
            .context("decoder_init: cannot identify encoder input")?
            .name
            .clone();
        let dec_ids_input = decoder_init
            .inputs
            .iter()
            .find(|i| i.name.contains("input_id") || i.name.contains("tokens"))
            .or_else(|| decoder_init.inputs.get(1))
            .context("decoder_init: cannot identify input_ids input")?
            .name
            .clone();

        Ok(Self {
            preprocess,
            encode,
            decoder_init,
            decoder_step,
            tokenizer,
            preprocess_input_name,
            encode_input_name,
            encode_output_name,
            dec_enc_input,
            dec_ids_input,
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

fn i64_1x1(val: i64) -> Result<DynValue> {
    Ok(Tensor::<i64>::from_array(([1i64, 1i64], vec![val]))
        .context("build i64 [1,1] tensor")?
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

impl TranscriptionEngine for MoonshineEngine {
    fn transcribe(&mut self, audio: &[f32], _sample_rate: u32) -> Result<String> {
        // 1. Preprocess: raw audio → mel features
        let audio_dyn = f32_tensor(audio.to_vec(), vec![1, audio.len() as i64])?;
        let features_dyn: DynValue = {
            let pre_out = self
                .preprocess
                .run(vec![(self.preprocess_input_name.clone(), audio_dyn)])
                .context("preprocess run")?;
            pre_out
                .into_iter()
                .next()
                .map(|(_, v)| v)
                .context("preprocess produced no output")?
        }; // mutable borrow of self.preprocess released here

        // 2. Encode: mel features → encoder hidden states
        let encoder_arr: ndarray::ArrayD<f32> = {
            let enc_out = self
                .encode
                .run(vec![(self.encode_input_name.clone(), features_dyn)])
                .context("encode run")?;
            // Extract before enc_out is dropped (release of self.encode's mutable borrow).
            let view = enc_out[self.encode_output_name.as_str()]
                .try_extract_array::<f32>()
                .context("extract encoder output")?;
            view.to_owned()
        }; // mutable borrow of self.encode released here

        // Rebuild encoder DynValue for each decode step.
        // Cost: ~48 KB memcpy per token for moonshine-tiny [1, ~47, 256].
        let make_enc = || -> Result<DynValue> {
            let shape: Vec<i64> = encoder_arr.shape().iter().map(|&s| s as i64).collect();
            f32_tensor(encoder_arr.iter().copied().collect(), shape)
        };

        // 3. Decoder init: [BOS] → first token logits + initial KV cache
        let (first_token, mut kv_cache) = {
            let init_inputs: Vec<(String, DynValue)> = vec![
                (self.dec_enc_input.clone(), make_enc()?),
                (self.dec_ids_input.clone(), i64_1x1(BOS_TOKEN)?),
            ];
            let init_out = self
                .decoder_init
                .run(init_inputs)
                .context("decoder_init run")?;

            let first = {
                let lv = init_out["logits"]
                    .try_extract_array::<f32>()
                    .context("extract init logits")?;
                let flat = lv
                    .view()
                    .into_shape_with_order(IxDyn(&[lv.len()]))
                    .context("flatten init logits")?;
                argmax(flat.as_slice().context("init logits not contiguous")?)
            };

            // Consume outputs: keep KV cache, discard logits.
            let kv: Vec<(String, DynValue)> = init_out
                .into_iter()
                .filter(|(k, _)| *k != "logits")
                .map(|(k, v)| (k.to_string(), v))
                .collect();

            (first, kv)
        }; // mutable borrow of self.decoder_init released here

        if first_token == EOS_TOKEN {
            return Ok(String::new());
        }
        let mut tokens: Vec<i64> = vec![first_token];

        // 4. Autoregressive decode loop
        for _ in 1..MAX_DECODE_TOKENS {
            let last = *tokens.last().unwrap();

            let mut step_inputs: Vec<(String, DynValue)> = vec![
                (self.dec_enc_input.clone(), make_enc()?),
                (self.dec_ids_input.clone(), i64_1x1(last)?),
            ];
            step_inputs.extend(kv_cache);

            let (next_token, new_kv) = {
                let step_out = self
                    .decoder_step
                    .run(step_inputs)
                    .context("decoder_step run")?;

                let tok = {
                    let lv = step_out["logits"]
                        .try_extract_array::<f32>()
                        .context("extract step logits")?;
                    let flat = lv
                        .view()
                        .into_shape_with_order(IxDyn(&[lv.len()]))
                        .context("flatten step logits")?;
                    argmax(flat.as_slice().context("step logits not contiguous")?)
                };

                let kv: Vec<(String, DynValue)> = step_out
                    .into_iter()
                    .filter(|(k, _)| *k != "logits")
                    .map(|(k, v)| (k.to_string(), v))
                    .collect();

                (tok, kv)
            }; // mutable borrow of self.decoder_step released here

            kv_cache = new_kv;

            if next_token == EOS_TOKEN {
                break;
            }
            tokens.push(next_token);
        }

        // 5. Decode token IDs to text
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
