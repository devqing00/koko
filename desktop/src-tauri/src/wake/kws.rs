//! Pure-Rust streaming Zipformer2 + Transducer open-vocabulary keyword spotter (`tract-onnx`).
use super::bpe::{expand_phrase_variants, UnigramTokenizer};
use super::fbank::{KaldiFbank, WakeAudioFrontend, NUM_MEL_BINS};
use super::model::ModelFiles;
use anyhow::{ensure, Context, Result};
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use tract_onnx::prelude::*;
use tract_onnx::tract_core::ops::element_wise::{ElementWiseMiniOp, ElementWiseOp};
use tract_onnx::tract_hir::infer::Factoid;
use tract_onnx::tract_hir::internal::{
    check_input_arity, check_output_arity, expand, ElementWiseIntoHir, Expansion, InferenceResult,
    Solver, TensorProxy,
};

const CHUNK_INPUT_FRAMES: usize = 45;
const CHUNK_STEP_FRAMES: usize = 32;
const BEAM_SIZE: usize = 8;
const DEFAULT_BOOST: f32 = 1.8;
const MAX_TRAILING_BLANKS: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakePhase {
    Standby,
    Active,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeKind {
    Start,
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Detection {
    pub kind: WakeKind,
    pub phrase: String,
    pub score: f32,
}

pub fn threshold_for_sensitivity(sensitivity: &str) -> f32 {
    match sensitivity.trim().to_ascii_lowercase().as_str() {
        "sensitive" => 0.12,
        "strict" => 0.24,
        _ => 0.16, // balanced
    }
}

#[derive(Debug, Clone, Hash)]
struct CastToI64;

impl ElementWiseMiniOp for CastToI64 {
    fn name(&self) -> String {
        "CastToI64".into()
    }

    fn output_type(&self, _input_type: DatumType) -> Option<DatumType> {
        Some(DatumType::I64)
    }

    fn eval_out_of_place(&self, t: &Tensor, _out_dt: Option<DatumType>) -> TractResult<Tensor> {
        Ok(t.cast_to::<i64>()?.into_owned())
    }

    fn eval_in_place(&self, _t: &mut Tensor, _out_dt: Option<DatumType>) -> TractResult<()> {
        unreachable!("CastToI64 always runs out-of-place")
    }

    fn operating_datum_type(&self, dt: DatumType) -> DatumType {
        dt
    }
}

/// Replacement for tract-hir's `Range` expansion that computes output length
/// accurately for negative step sizes (used by Zipformer2 relative positions).
#[derive(Debug, Default, Clone, Hash)]
struct FixedRange;

impl Expansion for FixedRange {
    fn name(&self) -> Cow<'static, str> {
        "FixedRange".into()
    }

    fn rules<'r, 'p: 'r, 's: 'r>(
        &'s self,
        s: &mut Solver<'r>,
        inputs: &'p [TensorProxy],
        outputs: &'p [TensorProxy],
    ) -> InferenceResult {
        check_input_arity(inputs, 3)?;
        check_output_arity(outputs, 1)?;
        s.given_3(
            &inputs[0].datum_type,
            &inputs[1].datum_type,
            &inputs[2].datum_type,
            move |s, dt0, dt1, dt2| {
                let dt = DatumType::super_type_for([dt0, dt1, dt2]).context("No supertype")?;
                s.equals(dt, &outputs[0].datum_type)
            },
        )?;
        s.equals(&inputs[0].rank, 0)?;
        s.equals(&inputs[1].rank, 0)?;
        s.equals(&inputs[2].rank, 0)?;
        s.equals(&outputs[0].rank, 1)?;
        s.given_3(
            &inputs[0].value,
            &inputs[1].value,
            &inputs[2].value,
            move |s, v0, v1, v2| {
                let v0 = *v0.cast_to::<i64>()?.to_scalar::<i64>()?;
                let v1 = *v1.cast_to::<i64>()?.to_scalar::<i64>()?;
                let v2 = *v2.cast_to::<i64>()?.to_scalar::<i64>()?;
                let len = if v2 > 0 {
                    ((v1 - v0 + v2 - 1) / v2).max(0)
                } else if v2 < 0 {
                    ((v0 - v1 - v2 - 1) / (-v2)).max(0)
                } else {
                    0
                };
                s.equals(&outputs[0].shape[0], TDim::Val(len))
            },
        )?;
        Ok(())
    }

    fn wire(
        &self,
        prefix: &str,
        model: &mut TypedModel,
        inputs: &[OutletId],
    ) -> TractResult<TVec<OutletId>> {
        let dt = DatumType::super_type_for(
            inputs
                .iter()
                .map(|o| model.outlet_fact(*o).unwrap().datum_type),
        )
        .context("No supertype")?;
        let inputs = tract_onnx::tract_core::ops::cast::wire_cast(prefix, model, inputs, dt)?;
        let len = model.symbols.new_with_prefix("range");
        model.wire_node(
            prefix,
            tract_onnx::tract_core::ops::array::Range::new(len.into()),
            &inputs,
        )
    }
}

fn patch_zipformer_hir(model: &mut InferenceModel) {
    let range_nodes: Vec<usize> = model
        .nodes
        .iter()
        .filter(|n| format!("{:?}", n.op) == "Range")
        .map(|n| n.id)
        .collect();
    let cast_targets: Vec<usize> = model
        .nodes
        .iter()
        .filter(|n| format!("{:?}", n.op) == "Range" || n.name.contains("Clip"))
        .flat_map(|n| n.inputs.iter().map(|o| o.node))
        .collect();
    for nid in cast_targets {
        if format!("{:?}", model.nodes[nid].op).contains("Cast { to: TDim }") {
            model.nodes[nid].op =
                ElementWiseOp(Box::new(CastToI64), Some(DatumType::I64)).into_hir();
        }
    }
    for nid in range_nodes {
        model.nodes[nid].op = expand(FixedRange);
    }
}

#[derive(Clone, Debug)]
struct ContextState {
    next: HashMap<i32, usize>,
    fail: usize,
    output: Option<usize>,
    depth: usize,
    node_score: f32,
    threshold: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct ContextGraph {
    states: Vec<ContextState>,
    entries: Vec<(String, usize, f32)>,
}

impl ContextGraph {
    #[allow(dead_code)]
    pub(crate) fn build(
        phrases: &[String],
        tokenizer: &UnigramTokenizer,
        boost: f32,
        threshold: f32,
    ) -> Self {
        let weighted: Vec<(String, f32)> =
            phrases.iter().map(|p| (p.clone(), threshold)).collect();
        Self::build_weighted(&weighted, tokenizer, boost)
    }

    pub(crate) fn build_weighted(
        phrases: &[(String, f32)],
        tokenizer: &UnigramTokenizer,
        boost: f32,
    ) -> Self {
        let mut states = vec![ContextState {
            next: HashMap::new(),
            fail: 0,
            output: None,
            depth: 0,
            node_score: 0.0,
            threshold: 0.0,
        }];
        let mut entries = Vec::new();

        for (display_phrase, entry_threshold) in phrases {
            for variant in expand_phrase_variants(display_phrase) {
                let tokens = tokenizer.encode(&variant);
                if tokens.is_empty() {
                    continue;
                }
                let idx = entries.len();
                entries.push((display_phrase.clone(), tokens.len(), *entry_threshold));

                let mut cur = 0usize;
                for (depth, &tok) in tokens.iter().enumerate() {
                    let next_id = if let Some(&nid) = states[cur].next.get(&tok) {
                        nid
                    } else {
                        let nid = states.len();
                        states.push(ContextState {
                            next: HashMap::new(),
                            fail: 0,
                            output: None,
                            depth: depth + 1,
                            node_score: (depth + 1) as f32 * boost,
                            threshold: *entry_threshold,
                        });
                        states[cur].next.insert(tok, nid);
                        nid
                    };
                    cur = next_id;
                }
                states[cur].output = Some(idx);
                states[cur].threshold = *entry_threshold;
            }
        }

        // Build Aho-Corasick failure links via BFS.
        let mut queue = VecDeque::new();
        let root_children: Vec<usize> = states[0].next.values().copied().collect();
        for child in root_children {
            states[child].fail = 0;
            queue.push_back(child);
        }
        while let Some(u) = queue.pop_front() {
            let edges: Vec<(i32, usize)> = states[u].next.iter().map(|(&k, &v)| (k, v)).collect();
            for (tok, v) in edges {
                let mut f = states[u].fail;
                while f != 0 && !states[f].next.contains_key(&tok) {
                    f = states[f].fail;
                }
                let fail_target = *states[f].next.get(&tok).unwrap_or(&0);
                states[v].fail = fail_target;
                if states[v].output.is_none() {
                    states[v].output = states[fail_target].output;
                }
                queue.push_back(v);
            }
        }

        Self { states, entries }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn forward(&self, state: usize, token: i32) -> (f32, usize, Option<usize>) {
        let mut cur = state;
        while cur != 0 && !self.states[cur].next.contains_key(&token) {
            cur = self.states[cur].fail;
        }
        let next = *self.states[cur].next.get(&token).unwrap_or(&0);
        let delta = self.states[next].node_score - self.states[state].node_score;
        (delta, next, self.states[next].output)
    }
}

#[derive(Clone)]
struct Hypothesis {
    ys: Vec<i32>,
    log_prob: f32,
    ctx_state: usize,
    ac_trail: Vec<f32>,
    trailing_blanks: usize,
}

impl Hypothesis {
    fn initial() -> Self {
        Self {
            ys: vec![0, 0],
            log_prob: 0.0,
            ctx_state: 0,
            ac_trail: Vec::new(),
            trailing_blanks: 0,
        }
    }
}

fn log_softmax(logits: &[f32]) -> Vec<f32> {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = logits.iter().map(|&x| (x - max).exp()).sum();
    let log_sum = max + sum.ln();
    logits.iter().map(|&x| x - log_sum).collect()
}

type RunnableModel = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

pub struct KeywordSpotter {
    encoder: RunnableModel,
    decoder: RunnableModel,
    joiner: RunnableModel,
    state_specs: Vec<(DatumType, Vec<usize>)>,
    states: Vec<std::sync::Arc<Tensor>>,
    dec_cache: HashMap<(i64, i64), std::sync::Arc<Tensor>>,
    frontend: WakeAudioFrontend,
    agc_buf: Vec<f32>,
    fbank: KaldiFbank,
    start_graph: ContextGraph,
    stop_graph: ContextGraph,
    phase: WakePhase,
    hyps: Vec<Hypothesis>,
}

impl KeywordSpotter {
    #[allow(dead_code)]
    pub fn load(
        files: &ModelFiles,
        start_phrases: &[String],
        stop_phrases: &[String],
        threshold: f32,
    ) -> Result<Self> {
        let start_w: Vec<(String, f32)> =
            start_phrases.iter().map(|p| (p.clone(), threshold)).collect();
        let stop_w: Vec<(String, f32)> =
            stop_phrases.iter().map(|p| (p.clone(), threshold)).collect();
        Self::load_weighted(files, &start_w, &stop_w)
    }

    pub fn load_weighted(
        files: &ModelFiles,
        start_phrases: &[(String, f32)],
        stop_phrases: &[(String, f32)],
    ) -> Result<Self> {
        let tokenizer = UnigramTokenizer::from_file(&files.bpe_model)?;
        let start_graph = ContextGraph::build_weighted(start_phrases, &tokenizer, DEFAULT_BOOST);
        let stop_graph = ContextGraph::build_weighted(stop_phrases, &tokenizer, DEFAULT_BOOST);
        ensure!(
            !start_graph.is_empty(),
            "No valid wake start phrases could be tokenized"
        );

        let mut enc_model = tract_onnx::onnx()
            .model_for_path(&files.encoder)
            .with_context(|| format!("Loading {}", files.encoder.display()))?;
        let mut input_specs = Vec::with_capacity(enc_model.inputs.len());
        for i in 0..enc_model.inputs.len() {
            let fact = enc_model.input_fact(i)?.clone();
            let dt = fact
                .datum_type
                .concretize()
                .context("Encoder input missing concrete datum type")?;
            let shape: Vec<usize> = fact
                .shape
                .dims()
                .map(|d| {
                    d.concretize()
                        .and_then(|v| v.to_i64().ok())
                        .map(|v| v as usize)
                        .unwrap_or(1)
                })
                .collect();
            input_specs.push((dt, shape));
        }
        for (i, (dt, shape)) in input_specs.iter().enumerate() {
            enc_model.set_input_fact(i, InferenceFact::dt_shape(*dt, shape.as_slice()))?;
        }
        patch_zipformer_hir(&mut enc_model);
        let encoder = enc_model
            .into_optimized()
            .context("Optimizing KWS encoder")?
            .into_runnable()
            .context("Preparing KWS encoder")?;

        let mut dec_model = tract_onnx::onnx()
            .model_for_path(&files.decoder)
            .with_context(|| format!("Loading {}", files.decoder.display()))?
            .with_input_fact(0, InferenceFact::dt_shape(i64::datum_type(), [1usize, 2]))?;
        patch_zipformer_hir(&mut dec_model);
        let decoder = dec_model
            .into_optimized()
            .context("Optimizing KWS decoder")?
            .into_runnable()
            .context("Preparing KWS decoder")?;

        let joiner = tract_onnx::onnx()
            .model_for_path(&files.joiner)
            .with_context(|| format!("Loading {}", files.joiner.display()))?
            .with_input_fact(0, InferenceFact::dt_shape(f32::datum_type(), [1usize, 320]))?
            .with_input_fact(1, InferenceFact::dt_shape(f32::datum_type(), [1usize, 320]))?
            .into_optimized()
            .context("Optimizing KWS joiner")?
            .into_runnable()
            .context("Preparing KWS joiner")?;

        let state_specs: Vec<(DatumType, Vec<usize>)> = input_specs.into_iter().skip(1).collect();
        let states = zero_states(&state_specs)?;

        Ok(Self {
            encoder,
            decoder,
            joiner,
            state_specs,
            states,
            dec_cache: HashMap::new(),
            frontend: WakeAudioFrontend::new(),
            agc_buf: Vec::with_capacity(2048),
            fbank: KaldiFbank::new(),
            start_graph,
            stop_graph,
            phase: WakePhase::Standby,
            hyps: vec![Hypothesis::initial()],
        })
    }

    pub fn current_gain(&self) -> f32 {
        self.frontend.current_gain()
    }

    pub fn set_phase(&mut self, phase: WakePhase) {
        if self.phase != phase {
            self.phase = phase;
            self.reset_beam();
        }
    }

    pub fn reset_beam(&mut self) {
        self.hyps = vec![Hypothesis::initial()];
    }

    pub fn reset_all(&mut self) -> Result<()> {
        self.frontend.reset();
        self.agc_buf.clear();
        self.fbank.reset();
        self.states = zero_states(&self.state_specs)?;
        self.reset_beam();
        Ok(())
    }

    /// Feed 16 kHz mono PCM samples in `[-1.0, 1.0]` and return the first detection matching the phase.
    pub fn accept_samples(&mut self, samples: &[f32]) -> Result<Option<Detection>> {
        self.frontend.process(samples, &mut self.agc_buf);
        if self.agc_buf.is_empty() {
            return Ok(None);
        }
        self.fbank.push_samples(&self.agc_buf);

        while self.fbank.frames.len() >= CHUNK_INPUT_FRAMES {
            let mut chunk = Vec::with_capacity(CHUNK_INPUT_FRAMES * NUM_MEL_BINS);
            for frame in self.fbank.frames.iter().take(CHUNK_INPUT_FRAMES) {
                chunk.extend_from_slice(frame);
            }
            for _ in 0..CHUNK_STEP_FRAMES {
                self.fbank.frames.pop_front();
            }

            let active_empty = match self.phase {
                WakePhase::Standby => self.start_graph.is_empty(),
                WakePhase::Active => self.stop_graph.is_empty(),
            };
            if active_empty {
                continue;
            }

            let x = Tensor::from_shape(&[1, CHUNK_INPUT_FRAMES, NUM_MEL_BINS], &chunk)?;
            let mut inputs = tvec![x.into()];
            inputs.extend(self.states.iter().cloned().map(TValue::Const));
            let mut out = self.encoder.run(inputs)?;
            let enc_out = out.remove(0);
            self.states = out.into_iter().map(TValue::into_arc_tensor).collect();

            if let Some(det) = self.decode_encoder_output(&enc_out)? {
                self.reset_beam();
                return Ok(Some(det));
            }
        }
        Ok(None)
    }

    fn decode_encoder_output(&mut self, enc_out: &TValue) -> Result<Option<Detection>> {
        let (kind, graph) = match self.phase {
            WakePhase::Standby => (WakeKind::Start, &self.start_graph),
            WakePhase::Active => (WakeKind::Stop, &self.stop_graph),
        };
        let view = enc_out.to_array_view::<f32>()?;
        let n_frames = view.shape()[1];
        let mut best_match: Option<Detection> = None;

        for t in 0..n_frames {
            let frame_view = view.slice(tract_ndarray::s![0, t, ..]);
            let frame_slice = frame_view
                .as_slice()
                .context("Non-contiguous encoder frame")?;
            let enc_frame = Tensor::from_shape(&[1, 320], frame_slice)?;
            let mut next_hyps: HashMap<Vec<i32>, Hypothesis> = HashMap::new();

            for hyp in &self.hyps {
                let y0 = i64::from(hyp.ys[hyp.ys.len() - 2]);
                let y1 = i64::from(hyp.ys[hyp.ys.len() - 1]);
                let dec_out = if let Some(cached) = self.dec_cache.get(&(y0, y1)) {
                    TValue::Const(cached.clone())
                } else {
                    if self.dec_cache.len() > 2048 {
                        self.dec_cache.clear();
                    }
                    let y = tract_ndarray::arr2(&[[y0, y1]]).into_tensor();
                    let d = self
                        .decoder
                        .run(tvec![y.into()])?
                        .remove(0)
                        .into_arc_tensor();
                    self.dec_cache.insert((y0, y1), d.clone());
                    TValue::Const(d)
                };
                let logit = self
                    .joiner
                    .run(tvec![enc_frame.clone().into(), dec_out])?
                    .remove(0);
                let logp = log_softmax(logit.as_slice::<f32>()?);

                let mut indexed: Vec<(usize, f32)> = logp.iter().copied().enumerate().collect();
                indexed.sort_by(|a, b| b.1.total_cmp(&a.1));

                let mut candidates: Vec<(usize, f32)> =
                    indexed.iter().take(BEAM_SIZE).copied().collect();
                let mut s = hyp.ctx_state;
                loop {
                    for &edge_tok in graph.states[s].next.keys() {
                        let u = edge_tok as usize;
                        if u < logp.len() && !candidates.iter().any(|&(id, _)| id == u) {
                            candidates.push((u, logp[u]));
                        }
                    }
                    if s == 0 {
                        break;
                    }
                    s = graph.states[s].fail;
                }

                for (tok_id, lp) in candidates {
                    let tok = tok_id as i32;
                    let mut next = hyp.clone();
                    next.log_prob += lp;
                    if tok == 0 {
                        next.trailing_blanks += 1;
                        if next.trailing_blanks > MAX_TRAILING_BLANKS && next.ctx_state != 0 {
                            next.log_prob -= graph.states[next.ctx_state].node_score;
                            next.ctx_state = 0;
                            next.ac_trail.clear();
                        }
                    } else {
                        next.trailing_blanks = 0;
                        next.ys.push(tok);
                        if next.ys.len() > 32 {
                            let drain = next.ys.len() - 16;
                            next.ys.drain(..drain);
                        }
                        let (boost, next_state, matched) = graph.forward(next.ctx_state, tok);
                        next.log_prob += boost;
                        next.ctx_state = next_state;
                        let d = graph.states[next_state].depth;
                        if d == 0 {
                            next.ac_trail.clear();
                        } else {
                            next.ac_trail.push(lp);
                            if next.ac_trail.len() > d {
                                let drop_n = next.ac_trail.len() - d;
                                next.ac_trail.drain(..drop_n);
                            }
                        }
                        if let Some(kw_idx) = matched {
                            let (ref phrase, tok_len, entry_threshold) = graph.entries[kw_idx];
                            let ac_sum: f32 = next.ac_trail.iter().rev().take(tok_len).sum();
                            let avg_prob = (ac_sum / tok_len as f32).exp();
                            if avg_prob >= entry_threshold {
                                let replace =
                                    best_match.as_ref().is_none_or(|prev| avg_prob > prev.score);
                                if replace {
                                    best_match = Some(Detection {
                                        kind,
                                        phrase: phrase.clone(),
                                        score: avg_prob,
                                    });
                                }
                                next.ctx_state = 0;
                                next.ac_trail.clear();
                            }
                        }
                    }

                    let key_start = next.ys.len().saturating_sub(8);
                    let key = next.ys[key_start..].to_vec();
                    match next_hyps.get_mut(&key) {
                        Some(existing) if existing.log_prob >= next.log_prob => {}
                        _ => {
                            next_hyps.insert(key, next);
                        }
                    }
                }
            }

            let mut sorted: Vec<Hypothesis> = next_hyps.into_values().collect();
            sorted.sort_by(|a, b| b.log_prob.total_cmp(&a.log_prob));
            sorted.truncate(BEAM_SIZE);
            if let Some(top) = sorted.first().map(|h| h.log_prob) {
                for h in &mut sorted {
                    h.log_prob -= top;
                }
            }
            self.hyps = sorted;

            if best_match.is_some() {
                return Ok(best_match);
            }
        }
        Ok(None)
    }
}

fn zero_states(specs: &[(DatumType, Vec<usize>)]) -> Result<Vec<std::sync::Arc<Tensor>>> {
    specs
        .iter()
        .map(|(dt, shape)| {
            let tensor = if *dt == DatumType::I64 {
                Tensor::zero::<i64>(shape)?
            } else {
                Tensor::zero::<f32>(shape)?
            };
            Ok(tensor.into_arc_tensor())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Tiny PCM16 mono/stereo WAV loader so we don't need an extra `hound` crate for tests.
    fn load_wav_16k(path: &Path) -> Result<Vec<f32>> {
        let bytes = std::fs::read(path).with_context(|| format!("Reading {}", path.display()))?;
        ensure!(bytes.len() > 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE", "Not a WAV");
        let mut pos = 12usize;
        let mut sample_rate = 16_000u32;
        let mut channels = 1u16;
        let mut bits = 16u16;
        let mut data: &[u8] = &[];
        while pos + 8 <= bytes.len() {
            let id = &bytes[pos..pos + 4];
            let sz = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into()?) as usize;
            let start = pos + 8;
            let end = (start + sz).min(bytes.len());
            if id == b"fmt " && sz >= 16 {
                channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into()?);
                sample_rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into()?);
                bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into()?);
            } else if id == b"data" {
                data = &bytes[start..end];
                break;
            }
            pos = start + sz + (sz & 1);
        }
        ensure!(bits == 16 && !data.is_empty(), "Expected non-empty 16-bit PCM WAV");
        let frames = data.len() / (2 * channels as usize);
        let mut mono = Vec::with_capacity(frames);
        for i in 0..frames {
            let mut sum = 0.0f32;
            for c in 0..channels as usize {
                let off = (i * channels as usize + c) * 2;
                let s = i16::from_le_bytes([data[off], data[off + 1]]);
                sum += f32::from(s) / 32768.0;
            }
            mono.push(sum / channels as f32);
        }
        let mut out = vec![0.0f32; 8_000];
        if sample_rate == 16_000 {
            out.extend_from_slice(&mono);
        } else {
            let ratio = f64::from(sample_rate) / 16_000.0;
            let n = (mono.len() as f64 / ratio) as usize;
            for i in 0..n {
                let p = i as f64 * ratio;
                let idx = p.floor() as usize;
                let frac = (p - idx as f64) as f32;
                let a = mono[idx.min(mono.len() - 1)];
                let b = mono[(idx + 1).min(mono.len() - 1)];
                out.push(a + (b - a) * frac);
            }
        }
        out.extend(std::iter::repeat_n(0.0f32, 9_600));
        Ok(out)
    }

    fn feed(spotter: &mut KeywordSpotter, samples: &[f32]) -> Result<Option<Detection>> {
        for chunk in samples.chunks(1_600) {
            if let Some(det) = spotter.accept_samples(chunk)? {
                return Ok(Some(det));
            }
        }
        Ok(None)
    }

    #[test]
    fn real_zipformer_spots_official_human_test_wavs() -> Result<()> {
        let Some(files) = super::super::model::find_installed_model() else {
            eprintln!("SKIP: set KOKO_WAKE_MODEL_DIR to run real Zipformer KWS test");
            return Ok(());
        };
        let wav_dir = Path::new("/tmp/koko_kws_test/sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01/test_wavs");
        let w0_path = wav_dir.join("0.wav");
        let w1_path = wav_dir.join("1.wav");
        if !(w0_path.is_file() && w1_path.is_file()) {
            eprintln!("SKIP: official human test WAVs missing under {}", wav_dir.display());
            return Ok(());
        }

        let w0 = load_wav_16k(&w0_path)?;
        let w1 = load_wav_16k(&w1_path)?;
        let thresh = threshold_for_sensitivity("balanced");

        // 1. Official keywords spot cleanly on real human speech.
        let mut official = KeywordSpotter::load(
            &files,
            &["light up".into()],
            &["lovely child".into(), "forever".into()],
            thresh,
        )?;
        official.set_phase(WakePhase::Standby);
        let d0 = feed(&mut official, &w0)?.expect("expected 'light up' on 0.wav");
        assert_eq!(d0.kind, WakeKind::Start);
        eprintln!("Official 0.wav detected: {:?} score={:.3}", d0.phrase, d0.score);

        official.reset_all()?;
        official.set_phase(WakePhase::Active);
        let d1 = feed(&mut official, &w1)?.expect("expected 'lovely child' or 'forever' on 1.wav");
        assert_eq!(d1.kind, WakeKind::Stop);
        eprintln!("Official 1.wav detected: {:?} score={:.3}", d1.phrase, d1.score);

        // 2. Koko wake/stop phrases (including solo "koko") produce 0 false positives across real human speech & silence.
        let solo_thresh = (thresh + 0.08).max(0.24);
        let mut start_w: Vec<(String, f32)> = super::super::START_PHRASES
            .iter()
            .map(|s| ((*s).to_string(), thresh))
            .collect();
        start_w.extend(
            super::super::SOLO_START_PHRASES
                .iter()
                .map(|s| ((*s).to_string(), solo_thresh)),
        );
        let stop_w: Vec<(String, f32)> = super::super::STOP_PHRASES
            .iter()
            .map(|s| ((*s).to_string(), thresh))
            .collect();
        let mut koko = KeywordSpotter::load_weighted(&files, &start_w, &stop_w)?;
        let fan_noise: Vec<f32> = (0u32..48_000)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                ((2.0 * std::f32::consts::PI * 115.0 * t).sin() * 0.012)
                    + ((2.0 * std::f32::consts::PI * 230.0 * t).sin() * 0.005)
                    + (((i.wrapping_mul(1103515245).wrapping_add(12345) >> 16) as i32 - 16384) as f32
                        / 32768.0)
                        * 0.008
            })
            .collect();
        for (label, wav) in [
            ("silence", vec![0.0f32; 24_000]),
            ("fan_noise", fan_noise),
            ("0.wav", w0),
            ("1.wav", w1),
        ] {
            koko.reset_all()?;
            koko.set_phase(WakePhase::Standby);
            assert!(
                feed(&mut koko, &wav)?.is_none(),
                "false positive on {label} in Standby!"
            );
            koko.reset_all()?;
            koko.set_phase(WakePhase::Active);
            assert!(
                feed(&mut koko, &wav)?.is_none(),
                "false positive on {label} in Active!"
            );
        }
        Ok(())
    }

    #[test]
    fn real_zipformer_spots_koko_wake_and_stop_phrases() -> Result<()> {
        let Some(files) = super::super::model::find_installed_model() else {
            eprintln!("SKIP: set KOKO_WAKE_MODEL_DIR to run real Zipformer KWS test");
            return Ok(());
        };
        let stop_path = Path::new("/tmp/koko_kws_test/stop_koko.wav");
        let neutral_path = Path::new("/tmp/koko_kws_test/neutral.wav");
        if !(stop_path.is_file() && neutral_path.is_file()) {
            eprintln!("SKIP: synthesized test WAVs missing under /tmp/koko_kws_test/");
            return Ok(());
        }

        let thresh = threshold_for_sensitivity("balanced");
        let solo_thresh = (thresh + 0.08).max(0.24);
        let mut start_w: Vec<(String, f32)> = super::super::START_PHRASES
            .iter()
            .map(|s| ((*s).to_string(), thresh))
            .collect();
        start_w.extend(
            super::super::SOLO_START_PHRASES
                .iter()
                .map(|s| ((*s).to_string(), solo_thresh)),
        );
        let stop_w: Vec<(String, f32)> = super::super::STOP_PHRASES
            .iter()
            .map(|s| ((*s).to_string(), thresh))
            .collect();
        let mut spotter = KeywordSpotter::load_weighted(&files, &start_w, &stop_w)?;

        // 1. Silence, synthetic room fan noise, & neutral speech produce zero triggers in both phases.
        spotter.set_phase(WakePhase::Standby);
        assert!(feed(&mut spotter, &vec![0.0f32; 24_000])?.is_none(), "silence triggered!");
        let fan_noise: Vec<f32> = (0u32..48_000)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                ((2.0 * std::f32::consts::PI * 115.0 * t).sin() * 0.012)
                    + ((2.0 * std::f32::consts::PI * 230.0 * t).sin() * 0.005)
                    + (((i.wrapping_mul(1103515245).wrapping_add(12345) >> 16) as i32 - 16384) as f32
                        / 32768.0)
                        * 0.008
            })
            .collect();
        spotter.reset_all()?;
        spotter.set_phase(WakePhase::Standby);
        assert!(feed(&mut spotter, &fan_noise)?.is_none(), "fan noise triggered in Standby!");
        spotter.reset_all()?;
        spotter.set_phase(WakePhase::Active);
        assert!(feed(&mut spotter, &fan_noise)?.is_none(), "fan noise triggered in Active!");
        let neutral = load_wav_16k(neutral_path)?;
        spotter.reset_all()?;
        spotter.set_phase(WakePhase::Standby);
        assert!(feed(&mut spotter, &neutral)?.is_none(), "neutral triggered in Standby!");
        spotter.reset_all()?;
        spotter.set_phase(WakePhase::Active);
        assert!(feed(&mut spotter, &neutral)?.is_none(), "neutral triggered in Active!");

        // 2. Wake start detection across normal AND quiet-gain (0.06x / -24dB) clips.
        let mut start_hits = Vec::new();
        for p in [
            Path::new("/tmp/koko_kws_test/hey_koko.wav"),
            Path::new("/tmp/koko_kws_test/okay_koko.wav"),
            Path::new("/tmp/koko_kws_test/hi_koko.wav"),
            Path::new("/tmp/koko_kws_test/koko.wav"),
        ] {
            if !p.is_file() {
                continue;
            }
            let wav = load_wav_16k(p)?;
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            spotter.reset_all()?;
            spotter.set_phase(WakePhase::Standby);
            let res = feed(&mut spotter, &wav)?;
            eprintln!("Start probe {name} (1.0x): {:?}", res);
            if let Some(det) = res {
                assert_eq!(det.kind, WakeKind::Start);
                start_hits.push(name.clone());
            }

            let quiet: Vec<f32> = wav.iter().map(|&s| s * 0.06).collect();
            spotter.reset_all()?;
            spotter.set_phase(WakePhase::Standby);
            let qres = feed(&mut spotter, &quiet)?;
            eprintln!("Start probe {name} (0.06x, gain={:.2}x): {:?}", spotter.current_gain(), qres);
            if name == "hey_koko.wav" || name == "okay_koko.wav" {
                if let Some(det) = qres {
                    assert_eq!(det.kind, WakeKind::Start);
                    start_hits.push(format!("{name}@0.06x"));
                }
            }
        }
        assert!(
            !start_hits.is_empty(),
            "expected at least one koko Start phrase (hey/okay/hi/solo koko) to trigger"
        );

        // 3. "stop koko" does NOT fire in Standby, DOES fire Stop in Active (including quiet 0.06x).
        let stop_wav = load_wav_16k(stop_path)?;
        spotter.reset_all()?;
        spotter.set_phase(WakePhase::Standby);
        assert!(feed(&mut spotter, &stop_wav)?.is_none(), "stop koko must not fire in Standby!");
        spotter.reset_all()?;
        spotter.set_phase(WakePhase::Active);
        let det_stop = feed(&mut spotter, &stop_wav)?.expect("expected stop koko to trigger Stop");
        assert_eq!(det_stop.kind, WakeKind::Stop);
        eprintln!("Detected Stop (1.0x): {:?} score={:.3}", det_stop.phrase, det_stop.score);

        let quiet_stop: Vec<f32> = stop_wav.iter().map(|&s| s * 0.06).collect();
        spotter.reset_all()?;
        spotter.set_phase(WakePhase::Active);
        let det_qstop = feed(&mut spotter, &quiet_stop)?.expect("expected quiet stop koko (0.06x) to trigger Stop");
        assert_eq!(det_qstop.kind, WakeKind::Stop);
        eprintln!("Detected Stop (0.06x, gain={:.2}x): {:?} score={:.3}", spotter.current_gain(), det_qstop.phrase, det_qstop.score);

        Ok(())
    }
}
