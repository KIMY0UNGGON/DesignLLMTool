---
name: designllm-paper-figure
description: >-
  Create publication-ready conference and journal architecture diagrams (Canvas)
  and scientific data figures (Figure) using a 2-step structural archetype workflow.
  Use for NeurIPS, ICML, ICLR, CVPR, ACL, AAAI main figures, pipelines, and plots.
---

# Publication Paper Figures & Architecture Diagrams

Follow a strict 2-step **Reference-Structure-First** workflow inspired by top-conference figure galleries, while keeping all outputs clean-room, vector-editable, and safe for unpublished manuscripts.

## 1. Choose the Correct Artifact Kind
- **Architecture / Pipeline / Method Overview** -> `Canvas` artifact (`design_guide(topic="paper-diagram")`). Supports typed vector `path` shapes (`designllm://shapes`), orthogonal `Line` arrows, dashed conditioning lines, and `N×` repeat frames.
- **Data Plots (CSV / PDF Evidence)** -> `Figure` artifact (`design_guide(topic="paper-figure")`). Okabe-Ito is recommended. Use the single_column or double_column profile or set the plot fill to `#0072B2` for blue followed by `#D55E00`. A custom fill outside the profile palettes uses the legacy colors for later series. Provide units and dataset provenance. Only the user can approve a review (`REVIEW_USER_ONLY`).
- **Confidentiality & Copyright Rule**: Never upload unpublished manuscript PDFs or drafts to external third-party cloud figure generators. Never copy or embed copyrighted figure images/thumbnails from conference galleries; reuse only abstract structural layouts and draw fresh editable vector nodes.

## 2. Step 1 — Lock Structural Archetype & Palette Before Drawing
1. Call `design_guide(topic="paper-archetypes")` to select the closest structural pattern (e.g., Transformer stack, ViT patch pipeline, Diffusion/denoising loop, Multi-Agent orchestration, RAG retrieval flow, Multimodal fusion, RL loop, Encoder-Decoder, Benchmark pipeline).
2. State a compact plan before any `add_node` call:
   - Canvas examples use 84 mm or 174 mm. Figure profiles `single_column` and `double_column` use 85 × 65 mm and 175 × 120 mm. A Figure created without a size is 170 mm wide. Pass `size` explicitly for a required width.
   - Single reading axis (left-to-right for pipelines, bottom-to-top for layer stacks).
   - Block inventory (<= 40 labels, <= 30 connections) and one emphasized focal component.
   - Muted role fills (HSL lightness >= 85%) + dark ink (`#1C1C1C`, contrast >= 4.5:1), zero gradients/shadows/emojis.

## 3. Step 2 — Build & Visually Verify in Tight Rounds
- Use typed shapes consistently: rounded rects for modules, sharp rects/cuboids for tensors, trapezoids for encoders/decoders, parallelograms for data/latents, cylinders for memory/stores, `circle_plus`/`circle_times` for joins/gating.
- Label blocks with 1–3 word names only; never put a figure title or explanatory paragraphs inside the drawing (the paper caption owns them).
- Route connectors orthogonally (horizontal/vertical segments meeting exact block edges); never cross arrows through text labels.
- Verify in 2–4 surgical `render_get` rounds: inspect at 100% print size, list concrete spatial defects (e.g., `"arrow-3 crosses norm label"`), patch only affected nodes, verify edge list (`from -> to`), remove one non-essential element, then run `artifact_validate` and export vector `PDF` or `SVG`.
