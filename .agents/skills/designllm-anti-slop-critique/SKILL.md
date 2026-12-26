---
name: designllm-anti-slop-critique
description: >-
  Run an isolated anti-slop critique, subtraction pass, and visual hill-climbing
  verification on Canvas, Slides, or WebCode artifacts before delivery. Use when
  reviewing generated designs, removing visual clutter, or preventing generic AI looks.
---

# Anti-Slop Critique & Subtraction Workflow

Separate aesthetic judgment from automated linting so anchoring bias does not hide generic, cluttered, or robotic designs.

## 1. Isolated Two-Pass Audit (Critique A vs. Linter B)
- **Pass A — Visual Critique (Blind to Linter)**: Inspect only the rendered output (`render_get` PNG for Canvas/Slides, or live screenshot for WebCode) alongside the user's original brief. Do NOT read `quality_metrics` or diagnostic lists first.
  - Check conceptual fit: Is there fake specificity (invented stats/quotes), missing functional states, or generic template chrome?
  - Check structural clarity: Can a viewer grasp the focal anchor and reading order in under 2 seconds?
  - Check copy tone: Flag promotional filler, redundant subtitles, and explanatory fluff.
- **Pass B — Deterministic Linter**: Run `artifact_validate` for `quality_summary` and diagnostics. Pass `compare_revision` for `comparison` with `added`, `resolved`, `changed` (including `previous_severity`) and `unchanged`. Read `quality_metrics` from `render_get` for Canvas and Slides. For WebCode inspect the source and the materialized page. Reconcile Pass A and Pass B findings. If Pass A and Pass B could not be isolated in separate contexts, explicitly mark the review `DEGRADED (single-context)`.

## 2. Mandatory Subtraction Pass
Before adding any polish, delete at least one unnecessary element per screen/slide:
- Remove eyebrow kickers above self-explanatory headings.
- Remove colored left edge bars, nested cards, ghost cards (border + heavy blur shadow), and normal-state status badges.
- Collapse decorative 3-card KPI strips or greeting banners unless the user specifically asked for those metrics.
- Remove every sentence that restates what the layout or heading already shows.

## 3. Optional Visual Hill-Climb Ratchet (`v1 -> v2 -> v3`)
When auditing multi-page decks or batch screens, use a fast 0-output-token binary scorer (such as `gemini-decision-2` if available) across 6 criteria:
1. `no_colored_left_border`
2. `concise_plain_copy`
3. `exception_only_badges`
4. `clear_visual_hierarchy`
5. `zero_overlap_or_clip`
6. `balanced_whitespace_rhythm`

Route only pages scoring `< 0.85` for surgical fixes, capped at 3 iterations (`v1 -> v3`) to prevent infinite churn.

## 4. Cross-Model Fresh-Eyes & History Hygiene
- Prefer reviewing a builder's output with a different model family than the one that built it, without passing the builder's self-praise summary.
- Check `design_guide(topic="directions")` history overlap warnings so consecutive artifacts do not repeat the same archetype, surface polarity, or accent hue.
- Record intentional user-requested exceptions via `design_quality_waive(action="add", ..., reason)` with a concrete reason. The tool requires a nonempty reason. Aim for at least 24 characters as an authoring convention. Remove `UNUSED_WAIVER` entries once fixed.
