---
name: designllm-react-ecosystem
description: >-
  Route external React, Next.js, and Tailwind web apps to vetted open-source UI
  component registries, chart kits, and motion/WebGL libraries instead of hand-coding
  generic defaults. Enforces strict license compliance and anti-slop restraint.
---

# External React & Motion Ecosystem Routing

When working in an external React/Next.js/Tailwind codebase (outside `DesignLLMTool`'s offline-isolated `WebCode` preview), stop trying to invent visual polish with prose prompts alone—delegate micro-interactions and primitives to vetted registries under strict license and restraint rules.

## 1. Unified Registry Strategy
- Prefer the official **shadcn MCP / CLI** as the single discovery and installation entry point across compatible registries rather than mounting a dozen separate MCP servers.
- Always audit installed third-party `.tsx` files before shipping: strip unused dependencies, verify keyboard focus, dark/light tokens, and `prefers-reduced-motion`.

## 2. Vetted High-Leverage Catalog & License Gate

| Need | Preferred Library (Install / Reference) | License Gate |
|---|---|---|
| General & AI-app UI primitives | `affectUI` (MIT free tier), `beUI` (MIT), `Magic UI` (MIT free tier) | Safe for project code; never vendor paid Pro code |
| Micro-interactions & transitions | `transitions.dev` (user-installed slices), `emilkowalski/skills` rules, `ui-moments` (MIT snippets) | Keep transitions crisp; do not redistribute collections |
| Toasts & drag-and-drop | `Sonner` (MIT), `dnd-kit` (MIT) | Add `dnd-kit` only when drag interaction is required |
| Web dashboard charts | `EvilCharts` (MIT, Recharts/ECharts) | Web dashboards only; use Okabe-Ito `Figure` for papers |
| Smooth scroll & timeline motion | `anime.js` (MIT), `Lenis` (MIT), `GSAP + ScrollTrigger` (standard free license) | GSAP allowed in AI-authored sites, forbidden in no-code animation builders |
| 2D / 3D WebGL & Shaders | `PixiJS` + `pixi-filters` (MIT), `curtains.js` (MIT), `Vanta` (MIT), `react-three-fiber` + `drei` + `postprocessing` (MIT/Zlib) | Watch `drei` presets/Draco CDN fetches for offline targets; skip archived `lamina` |

**Hard License & Vendoring Prohibitions**:
- **Never vendor/redistribute inside tools or starter packs**: `React Bits` (MIT + Commons Clause), `Animate UI` (MIT + Commons Clause), `Halation` (AGPL-3.0; use only for exported PNG/MP4 media), `Kobra` free tier (personal-only), `Aceternity` / `Magic UI` / `affectUI` Pro source, or `Remotion` (>3 seats / automated render fees).

## 3. Anti-Slop Restraint Rules for Rich Libraries
- **One Hero Effect Per View**: Never stack glowing borders, fluid WebGL backgrounds, 3D tilt cards, and animated text gradients on the same screen. Pick one signature effect that serves the content.
- **Lock a 5-Color Scheme First**: Run `design_guide(topic="palette", ...)` (or define equivalent 5-role CSS tokens) before pulling components so registry installs inherit one cohesive palette instead of clashing stock blues/purples.
- **Run `designllm-anti-slop-critique` Before Shipping**: Verify live rendered screenshots (desktop + mobile), zero console errors, zero layout shift, and run a Subtraction Pass.
