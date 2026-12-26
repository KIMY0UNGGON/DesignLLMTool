//! Structural archetypes of paper diagrams (`design_guide(topic="paper-archetypes")`).
//!
//! Each archetype describes a common structure in words written for this tool: which blocks, on which axis, what repeats and
//! where the emphasis goes. None holds or points to a published figure, its image, or its coordinates.

use crate::manual::mentions;
use serde::Serialize;
use serde_json::{json, Value};

pub const TOPIC: &str = "paper-archetypes";

/// Print widths of the paper guides, in mm: a single and a double column.
const SINGLE: u32 = 84;
const DOUBLE: u32 = 174;
const EMU_PER_MM: u32 = 36_000;
/// The lowest score that counts as a match: one naming keyword.
const STRONG: u32 = 3;
const TOP: usize = 3;

/// A block of an archetype and what draws it: a recipe of the shape library or a node kind (rectangle, text).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct BlockRole {
    pub role: &'static str,
    pub shape: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Archetype {
    pub id: &'static str,
    pub title: &'static str,
    pub venues_typical: &'static [&'static str],
    pub reading_axis: &'static str,
    pub block_roles: &'static [BlockRole],
    pub repeat_blocks: &'static str,
    pub emphasis_slot: &'static str,
    pub recommended_width_mm: u32,
    pub palette_role_hint: &'static str,
    pub step2_canvas_checklist: &'static [&'static str],
    /// Words that name the structure, and words that only hint at it (English as whole words, Korean anywhere).
    #[serde(skip)]
    names: (&'static [&'static str], &'static [&'static str]),
    #[serde(skip)]
    hints: (&'static [&'static str], &'static [&'static str]),
}

const fn block(role: &'static str, shape: &'static str) -> BlockRole {
    BlockRole { role, shape }
}

pub const ARCHETYPES: [Archetype; 10] = [
    Archetype {
        id: "transformer_stack",
        title: "Transformer layer stack",
        venues_typical: &["NeurIPS", "ICML", "ICLR", "ACL", "EMNLP"],
        reading_axis: "bottom to top",
        block_roles: &[
            block("token input", "text"),
            block("embedding", "rectangle"),
            block("positional addition", "circle_plus"),
            block("attention", "rectangle"),
            block("add and norm", "rectangle"),
            block("feed-forward", "rectangle"),
            block("output head", "rectangle"),
        ],
        repeat_blocks: "One layer (attention, add and norm, feed-forward, add and norm) inside one frame with N× beside its left edge; never draw the layer twice.",
        emphasis_slot: "The one sub-block the paper changes, usually attention or feed-forward.",
        recommended_width_mm: SINGLE,
        palette_role_hint: "attention, feed-forward, normalization, embedding, output head; new component on the emphasis slot only",
        step2_canvas_checklist: &[
            "Give every block of the layer one width and one height, centred on one vertical axis.",
            "Route each residual line out of the main path on one side, parallel to it at a fixed offset, and into the side of the add and norm block it feeds.",
            "Put the input tokens below the embedding and the output above the head; every main arrow points up (stroke_start filled on a vertical Line).",
            "For an encoder and a decoder, place two stacks side by side on one baseline and join them with one elbow into the cross-attention block.",
        ],
        names: (&["transformer", "decoder-only", "layer stack", "self-attention", "bert", "gpt", "language model architecture"], &["트랜스포머", "셀프 어텐션"]),
        hints: (&["attention", "residual", "layer", "layers", "feed-forward", "encoder", "decoder", "llm", "stack"], &["어텐션", "인코더", "디코더", "언어 모델"]),
    },
    Archetype {
        id: "vit_patch_pipeline",
        title: "Vision transformer patch pipeline",
        venues_typical: &["CVPR", "ICCV", "ECCV", "ICLR"],
        reading_axis: "left to right",
        block_roles: &[
            block("input image cut into patches", "rectangle"),
            block("linear projection", "rectangle"),
            block("patch and position tokens", "rectangle"),
            block("class token", "rectangle"),
            block("transformer encoder", "rectangle"),
            block("prediction head", "rectangle"),
        ],
        repeat_blocks: "The patch tokens as one row of equal squares (at most nine, with an ellipsis for the rest); the encoder once, with L× beside it.",
        emphasis_slot: "The tokenizer or the encoder block the paper changes.",
        recommended_width_mm: DOUBLE,
        palette_role_hint: "embedding for projection and tokens, attention for the encoder, output head for the prediction",
        step2_canvas_checklist: &[
            "Draw the image as a 3 × 3 grid of equal cells with sharp corners, then the same cells as one row of tokens: the shared size shows that they are the same patches.",
            "Set the class token apart with its fill only, at the start of the token row.",
            "Give the encoder the height of the token row and place the head on the same centre line.",
            "Put the encoder's inside in a panel (b) at the right when the paper needs it, not inside the block.",
        ],
        names: (&["vit", "vision transformer", "patch embedding", "patchify", "image patches", "patch tokens"], &["비전 트랜스포머", "패치 임베딩", "이미지 패치"]),
        hints: (&["patch", "patches", "image classification", "class token", "vision", "tokenizer", "image"], &["패치", "비전", "이미지 분류"]),
    },
    Archetype {
        id: "diffusion_denoising",
        title: "Diffusion noising and denoising chain",
        venues_typical: &["NeurIPS", "ICLR", "CVPR", "SIGGRAPH"],
        reading_axis: "left to right for the reverse (denoising) chain; the forward chain runs right to left above it",
        block_roles: &[
            block("noisy state x_T ... x_0", "rectangle"),
            block("denoiser (U-Net or DiT)", "rectangle"),
            block("condition (text, class, image)", "rectangle"),
            block("timestep", "text"),
            block("latent encoder", "trapezoid_narrowing_right"),
            block("latent decoder", "trapezoid_widening_right"),
        ],
        repeat_blocks: "Four or five states of the chain with an ellipsis between two of them; the denoiser once, with T× on its loop.",
        emphasis_slot: "The denoiser, or the way the condition enters it.",
        recommended_width_mm: DOUBLE,
        palette_role_hint: "data white for the states, attention for the denoiser, embedding for the condition, new component on the emphasis slot",
        step2_canvas_checklist: &[
            "Draw the states as equal squares on one row; label them x_T to x_0 in italic below the squares.",
            "Draw the forward process as dashed lines above the row and the learned reverse process as solid lines on it.",
            "Bring the condition and the timestep into the denoiser from below or above with dashed Lines, never through the main row.",
            "For latent diffusion, close the row with the two trapezoids and keep pixels outside them and latents between them.",
        ],
        names: (&["diffusion", "diffusion transformer", "ddpm", "denoising", "score-based", "noise schedule", "dit", "flow matching"], &["디퓨전", "확산 모델", "노이즈 제거", "잡음 제거"]),
        hints: (&["noise", "noising", "latent", "sampler", "generative", "markov", "conditioning", "text-to-image"], &["노이즈", "잠재", "생성 모델"]),
    },
    Archetype {
        id: "multi_agent_orchestrator",
        title: "Planner, parallel workers and verifier",
        venues_typical: &["ICLR", "NeurIPS", "ACL", "AAMAS"],
        reading_axis: "left to right",
        block_roles: &[
            block("task", "text"),
            block("planner", "rectangle"),
            block("worker agent", "rectangle"),
            block("tool or memory", "cylinder"),
            block("verifier or aggregator", "rectangle"),
            block("accept or retry", "diamond"),
            block("answer", "text"),
        ],
        repeat_blocks: "Two or three equal workers stacked in one column with an ellipsis; one frame with K× when the workers are identical.",
        emphasis_slot: "The coordination rule: the planner or the verifier, not a worker.",
        recommended_width_mm: DOUBLE,
        palette_role_hint: "attention for the planner, feed-forward for the workers, output head for the verifier, data white for memory",
        step2_canvas_checklist: &[
            "Fan out from the planner with one vertical trunk and equal branches, and fan in to the verifier the same way.",
            "Align the workers edge to edge; the column's centre sits on the planner to verifier axis.",
            "Draw the retry path as one dashed elbow under the row, back to the planner, with a one-word label.",
            "Put shared memory below the workers, joined by one line to the column rather than one line for each worker.",
        ],
        names: (&["multi-agent", "multiagent", "orchestrator", "agentic", "planner", "agent workflow", "worker pool"], &["멀티 에이전트", "다중 에이전트", "오케스트레이터", "플래너"]),
        hints: (&["agent", "agents", "worker", "workers", "verifier", "aggregator", "tool use", "debate"], &["에이전트", "검증기"]),
    },
    Archetype {
        id: "rag_retrieval_flow",
        title: "Retrieval-augmented generation flow",
        venues_typical: &["ACL", "EMNLP", "SIGIR", "NAACL"],
        reading_axis: "left to right",
        block_roles: &[
            block("query", "text"),
            block("query encoder", "trapezoid_narrowing_right"),
            block("vector store", "cylinder"),
            block("retriever", "rectangle"),
            block("retrieved passages", "document"),
            block("reranker", "rectangle"),
            block("generator", "rectangle"),
            block("answer", "text"),
        ],
        repeat_blocks: "Three passages as offset documents with top-k beside them; not one box for each passage.",
        emphasis_slot: "The stage the paper adds between the query and the generator, usually the retriever or the reranker.",
        recommended_width_mm: DOUBLE,
        palette_role_hint: "embedding for the encoder, data white for the store and the passages, feed-forward for the reranker, output head for the generator",
        step2_canvas_checklist: &[
            "Keep query, retriever, reranker, generator and answer on one row; hang the vector store below the retriever.",
            "Send the query to the generator too, with one bypass line above the row at a fixed offset.",
            "Draw offline indexing (documents to the store) with dashed lines below the row, so that it does not read as a step of the query.",
            "Show passages as data (sharp corners) and stages as modules (rounded corners).",
        ],
        names: (&["rag", "retrieval-augmented", "retrieval augmented", "retriever", "reranker", "vector store", "vector database"], &["검색 증강", "리트리버", "벡터 저장소", "재순위"]),
        hints: (&["retrieval", "passages", "documents", "knowledge base", "index", "query", "question answering"], &["검색", "질의", "문서 검색"]),
    },
    Archetype {
        id: "multimodal_fusion",
        title: "Dual encoders with cross-attention fusion",
        venues_typical: &["CVPR", "ICCV", "ACL", "ICML"],
        reading_axis: "left to right, two parallel rows that merge",
        block_roles: &[
            block("modality input", "rectangle"),
            block("modality encoder", "trapezoid_narrowing_right"),
            block("modality features", "cuboid"),
            block("cross-attention bridge", "rectangle"),
            block("shared decoder", "rectangle"),
            block("output", "text"),
        ],
        repeat_blocks: "The two encoder rows mirror each other; the fusion layer once, with N× on its frame.",
        emphasis_slot: "The cross-attention bridge between the rows.",
        recommended_width_mm: DOUBLE,
        palette_role_hint: "one embedding tint for each modality (from input to features), attention for the bridge, output head for the decoder",
        step2_canvas_checklist: &[
            "Give both rows the same block widths and the same column positions, so that matching stages line up vertically.",
            "Centre the bridge between the rows and enter it from above and below with one elbow each.",
            "Label the entering arrows Q and K, V in italic when the direction of attention matters.",
            "Keep each modality's tint through its row; after the bridge use the decoder's tint only.",
        ],
        names: (&["multimodal", "multi-modal", "vision-language", "cross-modal", "dual encoder", "dual encoders", "vlm", "modality fusion"], &["멀티모달", "다중 모달", "시각 언어", "교차 모달"]),
        hints: (&["cross-attention", "fusion", "modality", "modalities", "audio", "contrastive", "two-tower", "clip"], &["융합", "모달리티", "교차 어텐션"]),
    },
    Archetype {
        id: "rl_policy_loop",
        title: "Reinforcement learning loop",
        venues_typical: &["ICML", "NeurIPS", "ICLR", "CoRL"],
        reading_axis: "clockwise cycle, starting at the environment",
        block_roles: &[
            block("environment", "rectangle"),
            block("state and reward", "text"),
            block("policy (actor)", "rectangle"),
            block("value (critic)", "rectangle"),
            block("action", "text"),
            block("replay buffer", "cylinder"),
        ],
        repeat_blocks: "Nothing repeats: one cycle stands for every step. Mark the time index on the arrows (s_t, a_t, r_t).",
        emphasis_slot: "The part of the agent the paper changes: the policy, the critic or the objective.",
        recommended_width_mm: SINGLE,
        palette_role_hint: "data white for the environment and the buffer, attention for the policy, feed-forward for the critic, output head for the objective",
        step2_canvas_checklist: &[
            "Place the environment and the agent at two facing sides, and close the loop with exactly two orthogonal paths: action out, state and reward back.",
            "Put the policy and the critic in one frame named by the agent; equal size, one axis.",
            "Label the arrows with s_t, a_t and r_t in italic, beside the line.",
            "Draw gradient or update paths dashed, inside the agent's frame, so that they do not read as interaction.",
        ],
        names: (&["reinforcement learning", "actor-critic", "actor critic", "rl", "policy gradient", "ppo", "rlhf", "markov decision process"], &["강화학습", "강화 학습", "액터 크리틱", "정책 경사"]),
        hints: (&["policy", "reward", "environment", "critic", "action", "replay buffer", "rollout"], &["정책", "보상", "환경"]),
    },
    Archetype {
        id: "encoder_decoder_unet",
        title: "U-shaped encoder and decoder with skips",
        venues_typical: &["MICCAI", "CVPR", "IEEE TMI", "NeurIPS"],
        reading_axis: "down the left side, across the bottom, up the right side",
        block_roles: &[
            block("input", "rectangle"),
            block("encoder stage", "cuboid"),
            block("downsampling", "block_arrow_right"),
            block("bottleneck", "cuboid"),
            block("decoder stage", "cuboid"),
            block("skip connection", "line"),
            block("output map", "rectangle"),
        ],
        repeat_blocks: "Three or four resolution levels, each drawn once on each side; two convolutions of a stage are one block.",
        emphasis_slot: "The skip connections or the bottleneck, whichever the paper changes.",
        recommended_width_mm: SINGLE,
        palette_role_hint: "one feature tint for the encoder and the decoder, attention for a changed skip or bottleneck, output head for the output map",
        step2_canvas_checklist: &[
            "Mirror the two sides: level i has the same height and the same vertical position on both.",
            "Halve the block height at each level and widen it a little, so that the size shows resolution and channels.",
            "Draw each skip as one horizontal Line at its level, from the encoder's right edge to the decoder's left edge.",
            "Write channels above a block and spatial size at its lower left, once for each level.",
        ],
        names: (&["u-net", "unet", "encoder-decoder", "skip connections", "u-shaped", "hourglass"], &["유넷", "인코더-디코더", "인코더 디코더", "스킵 연결"]),
        hints: (&["segmentation", "encoder", "decoder", "bottleneck", "downsampling", "upsampling", "skip"], &["분할", "인코더", "디코더", "병목"]),
    },
    Archetype {
        id: "benchmark_eval_harness",
        title: "Benchmark and evaluation harness",
        venues_typical: &["NeurIPS Datasets and Benchmarks", "ACL", "EMNLP", "ICLR"],
        reading_axis: "left to right",
        block_roles: &[
            block("dataset", "cylinder"),
            block("prompt or task instance", "document"),
            block("model under test", "rectangle"),
            block("response", "document"),
            block("automated judge or rubric", "rectangle"),
            block("metrics", "rectangle"),
        ],
        repeat_blocks: "One row for one instance; the models under test as one block with M models beside it.",
        emphasis_slot: "The judge or rubric, or the dataset when the dataset is the contribution.",
        recommended_width_mm: DOUBLE,
        palette_role_hint: "data white for the dataset, prompts and responses, plain operations for the model, output head for the judge and metrics",
        step2_canvas_checklist: &[
            "Leave the model under test plain and grey-stroked: it is the variable, not the contribution.",
            "Send the reference answer from the dataset to the judge with one line under the row, past the model.",
            "Name the metrics in the last block (1 to 3 words each) and no scores: results belong in a table or a plot.",
            "When one real instance helps, show it in a panel (b) with its real text, never an invented one.",
        ],
        names: (&["benchmark", "evaluation harness", "evaluation pipeline", "evaluation protocol", "llm-as-a-judge", "leaderboard", "rubric"], &["벤치마크", "평가 파이프라인", "평가 하네스", "루브릭"]),
        hints: (&["evaluation", "dataset", "judge", "metrics", "scoring", "test suite", "annotation"], &["평가", "데이터셋", "지표", "채점"]),
    },
    Archetype {
        id: "ablation_comparison_grid",
        title: "Baseline against proposed, in aligned columns",
        venues_typical: &["CVPR", "ICML", "ICLR", "ACL"],
        reading_axis: "columns left to right (baseline first), each read top to bottom",
        block_roles: &[
            block("shared stage", "rectangle"),
            block("replaced module", "rectangle"),
            block("proposed module", "rectangle"),
            block("removed module (dashed outline)", "rectangle"),
            block("panel letter", "text"),
        ],
        repeat_blocks: "Two to four columns with the same rows; a stage that all variants share keeps its place, size and fill in each column.",
        emphasis_slot: "The one module that differs, in the proposed column only.",
        recommended_width_mm: DOUBLE,
        palette_role_hint: "plain operations for every shared stage, new component for the changed module only",
        step2_canvas_checklist: &[
            "Build the baseline column first, duplicate it, then change only the modules that differ.",
            "Align the rows across the columns, and leave the slot of a removed module as a dashed outline.",
            "Name the columns (a) Baseline and (b) Proposed at the top left of each; no ticks, crosses or verdict words.",
            "Leave numbers to the ablation table: the grid shows what changed, not how much it helped.",
        ],
        names: (&["ablation", "baseline vs", "baseline versus", "comparison grid", "side-by-side", "side by side", "variants"], &["어블레이션", "절제 실험", "제거 실험", "기존 방법과 비교"]),
        hints: (&["baseline", "comparison", "compare", "proposed", "variant", "module"], &["비교", "베이스라인", "제안"]),
    },
];

const WORKFLOW: [&str; 2] = [
    "Step 1: pick structural archetype & palette via design_guide(topic=\"paper-archetypes\") with subject set to the method in a few words. Take the archetype whose reading axis and blocks fit the paper, and its colours from the functional roles of design_guide(topic=\"paper-diagram\"), or from design_guide(topic=\"palette\") when the user names a colour.",
    "Step 2: draw fresh editable Canvas vector nodes with changes_apply: rectangles with their own text, typed Path shapes (design_guide(topic=\"shapes-json\")) and orthogonal Lines, following the archetype's step2_canvas_checklist and the paper-diagram guide. Use the paper's own block names. Never trace, embed or copy a published figure, and never place a generated picture of the diagram.",
];

/// Checks that hold for every archetype.
const COMMON_CHECKLIST: [&str; 4] = [
    "Use recommended_width_emu for Canvas (84 or 174 mm). Figure profiles use 85 or 175 mm. Set size explicitly and use 7 to 9 pt labels.",
    "Drop the blocks the paper does not have and add the ones it has: the archetype gives the structure, the paper gives the content.",
    "Use the strongest fill once, on the emphasis slot. No title, step number or legend inside the figure.",
    "Render with render_get, then list every edge as from block -> to block and compare the list with the method text.",
];

fn score(archetype: &Archetype, subject: &str) -> u32 {
    let normalize = |text: &str| text.split(|c: char| c.is_whitespace() || "_-–—‑".contains(c))
        .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    let subject = normalize(subject);
    if subject.trim().eq_ignore_ascii_case(&archetype.id.replace('_', " ")) {
        return 100;
    }
    let count = |(english, korean): (&[&str], &[&str])| {
        let english = english.iter().filter(|word| mentions(&subject, &[&normalize(word)], &[])).count();
        (english + korean.iter().filter(|word| mentions(&subject, &[], &[&normalize(word)])).count()) as u32
    };
    STRONG * count(archetype.names) + count(archetype.hints)
}

/// The archetypes for `subject`, best first: up to three when one is named by it, none when no strong match exists.
pub fn matches(subject: &str) -> Vec<&'static Archetype> {
    let mut scored: Vec<(u32, &Archetype)> = ARCHETYPES.iter().map(|archetype| (score(archetype, subject), archetype)).filter(|(score, _)| *score > 0).collect();
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    if scored.first().is_none_or(|(best, _)| *best < STRONG) {
        return Vec::new();
    }
    scored.into_iter().take(TOP).map(|(_, archetype)| archetype).collect()
}

fn slugs() -> Vec<&'static str> {
    ARCHETYPES.iter().map(|archetype| archetype.id).collect()
}

/// The structured answer: every archetype without a subject, the best matches with one, and only the ids when none fits.
pub fn payload(subject: &str) -> Value {
    let subject = subject.trim();
    let found = matches(subject);
    let (result, shown): (&str, Vec<&Archetype>) = match (subject.is_empty(), found.is_empty()) {
        (true, _) => ("all", ARCHETYPES.iter().collect()),
        (false, true) => ("no strong match", Vec::new()),
        (false, false) => ("matched", found),
    };
    let archetypes: Vec<Value> = shown
        .into_iter()
        .map(|archetype| {
            let mut item = json!(archetype);
            item["recommended_width_emu"] = json!(archetype.recommended_width_mm * EMU_PER_MM);
            item
        })
        .collect();
    json!({
        "topic": TOPIC,
        "subject": subject,
        "result": result,
        "archetypes": archetypes,
        "all_ids": slugs(),
        "workflow": WORKFLOW,
        "common_checklist": COMMON_CHECKLIST,
    })
}

/// The Markdown answer: an index of the ten without a subject, the details of the matches with one.
pub fn markdown(subject: &str) -> String {
    let subject = subject.trim();
    let mut out = format!("# Paper diagram archetypes\n\n{}\n\n{}\n\n", WORKFLOW[0], WORKFLOW[1]);
    let found = matches(subject);
    if subject.is_empty() {
        out.push_str("| id | structure | reading axis | width |\n|---|---|---|---|\n");
        for a in &ARCHETYPES {
            out.push_str(&format!("| `{}` | {} | {} | {} mm |\n", a.id, a.title, a.reading_axis, a.recommended_width_mm));
        }
        out.push_str("\nPass subject (the method in a few words, or one id) for the blocks and the drawing checklist of the best matches.\n");
    } else if found.is_empty() {
        out.push_str(&format!("No strong match for \"{subject}\". Call again with one of these ids as subject, or plan the structure from the paper-diagram guide: {}.\n", slugs().join(", ")));
    }
    for a in &found {
        let blocks: Vec<String> = a.block_roles.iter().map(|b| format!("{} ({})", b.role, b.shape)).collect();
        out.push_str(&format!(
            "## {} (`{}`)\n\n- Typical venues: {}\n- Reading axis: {}\n- Blocks (shape): {}\n- Repeats: {}\n- Emphasis: {}\n- Width: {} mm ({} EMU)\n- Palette roles: {}\n",
            a.title, a.id, a.venues_typical.join(", "), a.reading_axis, blocks.join("; "), a.repeat_blocks, a.emphasis_slot, a.recommended_width_mm, a.recommended_width_mm * EMU_PER_MM, a.palette_role_hint
        ));
        for item in a.step2_canvas_checklist {
            out.push_str(&format!("- [ ] {item}\n"));
        }
        out.push('\n');
    }
    out.push_str("For every archetype:\n");
    for item in COMMON_CHECKLIST {
        out.push_str(&format!("- [ ] {item}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ten_archetypes_are_complete_and_name_shapes_that_exist() {
        assert_eq!(
            slugs(),
            [
                "transformer_stack", "vit_patch_pipeline", "diffusion_denoising", "multi_agent_orchestrator", "rag_retrieval_flow", "multimodal_fusion",
                "rl_policy_loop", "encoder_decoder_unet", "benchmark_eval_harness", "ablation_comparison_grid",
            ]
        );
        for a in &ARCHETYPES {
            assert!(a.block_roles.len() >= 5 && a.step2_canvas_checklist.len() >= 3 && !a.venues_typical.is_empty(), "{}", a.id);
            for text in [a.title, a.reading_axis, a.repeat_blocks, a.emphasis_slot, a.palette_role_hint] {
                assert!(!text.is_empty(), "{}", a.id);
            }
            assert!([SINGLE, DOUBLE].contains(&a.recommended_width_mm), "{}", a.id);
            for b in a.block_roles {
                let known = ["rectangle", "text", "line"].contains(&b.shape) || designllm_contracts::shape_library::SHAPES.iter().any(|s| s.id == b.shape);
                assert!(known, "{}: {} is no shape", a.id, b.shape);
            }
        }
        // Structures in words only: no picture and no address of one.
        let all = payload("").to_string() + &ARCHETYPES.iter().map(|a| markdown(a.id)).collect::<String>();
        for forbidden in ["http", ".png", ".jpg", ".svg", "data:image", "thumbnail"] {
            assert!(!all.contains(forbidden), "{forbidden}");
        }
        assert!(all.is_ascii() || all.chars().filter(|c| !c.is_ascii()).all(|c| c == '×'), "the guide is in English");
    }

    #[test]
    fn a_subject_finds_its_structure_in_english_and_korean() {
        for (subject, id) in [
            ("encoder decoder", "encoder_decoder_unet"),
            ("encoder–decoder", "encoder_decoder_unet"),
            ("multi agent", "multi_agent_orchestrator"),
            ("multi_agent", "multi_agent_orchestrator"),
            ("Transformer encoder layer stack", "transformer_stack"),
            ("ViT for image classification", "vit_patch_pipeline"),
            ("latent diffusion with text conditioning", "diffusion_denoising"),
            ("diffusion transformer", "diffusion_denoising"),
            ("Planner with parallel worker agents and a verifier", "multi_agent_orchestrator"),
            ("RAG with a reranker", "rag_retrieval_flow"),
            ("vision-language model with cross-attention", "multimodal_fusion"),
            ("PPO actor-critic loop", "rl_policy_loop"),
            ("U-Net for medical segmentation", "encoder_decoder_unet"),
            ("LLM benchmark with an automated judge", "benchmark_eval_harness"),
            ("ablation of the proposed module against the baseline", "ablation_comparison_grid"),
            ("강화학습 정책 구조도", "rl_policy_loop"),
            ("멀티모달 융합 모델", "multimodal_fusion"),
            ("검색 증강 생성 파이프라인", "rag_retrieval_flow"),
        ] {
            let found = matches(subject);
            assert_eq!(found.first().map(|a| a.id), Some(id), "{subject}");
            assert!(found.len() <= TOP, "{subject}");
        }
        for a in &ARCHETYPES {
            assert_eq!(matches(a.id)[0].id, a.id, "an id finds itself");
        }
    }

    #[test]
    fn a_weak_subject_gives_the_ids_and_every_answer_stays_compact() {
        for subject in ["quarterly sales", "encoder", "storage rack", "fragile"] {
            assert!(matches(subject).is_empty(), "{subject}");
        }
        let none = payload("quarterly sales");
        assert_eq!((&none["result"], none["archetypes"].as_array().map(Vec::len), none["all_ids"].as_array().map(Vec::len)), (&json!("no strong match"), Some(0), Some(10)));
        let text = markdown("quarterly sales");
        assert!(text.contains("No strong match") && ARCHETYPES.iter().all(|a| text.contains(a.id)));

        assert_eq!(payload("")["archetypes"].as_array().map(Vec::len), Some(10));
        let matched = payload("diffusion transformer");
        assert_eq!(matched["result"], "matched");
        assert_eq!(matched["archetypes"][0]["recommended_width_emu"], json!(174 * 36_000));
        assert!(matched["archetypes"][0].get("names").is_none());
        for subject in ["", "quarterly sales", "diffusion transformer", "multi-agent RAG benchmark"] {
            assert!(markdown(subject).len() < 8_000, "{subject}: {} bytes", markdown(subject).len());
        }
        assert!(markdown("rag").contains("Step 1: pick structural archetype") && markdown("rag").contains("Step 2: draw fresh editable Canvas vector nodes"));
    }
}
