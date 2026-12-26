---
name: designllm-web-craft
description: >-
  Craft polished, offline-safe HTML/CSS/JS pages and UI inside DesignLLMTool WebCode
  without AI slop. Use for WebCode landing pages, dashboards, interactive prototypes,
  5-color scheme selection, motion polish, and pre-ship visual verification.
---

# DesignLLMTool Web Craft (Offline WebCode)

Build self-contained HTML/CSS/JS pages for `DesignLLMTool` `WebCode` artifacts that render identically in the offline-isolated WebView2 preview (`default-src 'self' data: blob:`, zero external CDN access).

## 1. Pick Visual Direction & 5-Color Scheme First
- Never invent colors from Tailwind/Bootstrap defaults (`#3B82F6`, `#6366F1`, `#0F172A`) or purple gradients.
- Call `design_guide(topic="palette", mode=..., subject=...)` for 3 distinct 5-color recommendations (`ground`, `surface`, `ink`, `accent`, `secondary`), or pass `seed_color` + `scheme` (`monochromatic`, `analogous`, `complementary`, `split_complementary`, `triadic`, `neutral_accent`) + `polarity` (`light`/`dark`).
- Declare all five roles as CSS custom properties in `:root` and keep WCAG contrast >= 4.5:1 for body text and >= 3.0:1 for large text/controls.

## 2. Offline Runtime & Motion Rules
- Bundle local UMD/IIFE scripts or inline ES logic; never reference external CDNs (`unpkg`, `esm.sh`, Google Fonts, remote images). Embed small binary assets as `data:` URIs.
- For motion, load `design_guide(topic="motion")` and respect interaction frequency:
  - High-frequency actions (>100x/day): zero animation.
  - Buttons: 100–160 ms; tooltips: 125–200 ms; dropdowns: 150–250 ms; modals/drawers: 200–500 ms.
  - Avoid `ease-in` on UI transitions and avoid starting elements at `scale(0)`.
  - Animate compositor properties only (`transform`, `opacity`); never animate `width`, `height`, `top`, `left`.
  - Always include `@media (prefers-reduced-motion: reduce)` removing translation while keeping opacity/color cues.
- Limit showcase pages to **one** focal motion or WebGL effect (e.g., bundled MIT `anime.js` timeline or a restrained shader canvas).

## 3. Apply the 10 Unslop UI Rules
1. No colored left borders on cards or list rows.
2. Delete helper/explanatory filler text; keep only labels users need to act.
3. Never nest modals; replace sub-dialogs with inline inputs or drawers.
4. Write plain, concrete UI copy (no hype clichés like "finally free" or "let's go!").
5. Run a Subtraction Pass: remove greeting banners, decorative KPI strips, and redundant filter bars.
6. Use badges strictly for exceptions (e.g., `Delayed`, `Failed`), never for normal states (`On time`, `Active`).
7. Reserve explicit `aspect-ratio` or `width`/`height` on media slots to prevent layout shift (CLS = 0).
8. Make full list rows clickable with hover highlight and trailing chevron instead of tiny `View` links.
9. Ground forms and checkout flows in real-app structure (clear summary + anchored primary action).
10. Show one layout-matched skeleton during loading—never flash empty states or scattered gray boxes.

## 4. Pre-Ship Verification Gate
- Run `artifact_validate` (with `compare_revision` after edits) and fix all `error` and `warning` findings.
- Call `web_materialize` and inspect the rendered desktop (1440×900) and mobile (390×844) views in the desktop web board or a local headless browser CLI: require zero console errors and zero horizontal overflow before `artifact_export` (`html` or `zip`).
