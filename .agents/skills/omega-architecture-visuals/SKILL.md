---
name: omega-architecture-visuals
description: Generates, visually inspects, and syncs dark-mode architectural blueprints, Joyzoning layer maps, reproducible WAL/cache benchmark infographics, and Admin Telemetry UI visuals for Dreambees Omega milestones using the image-generator subagent.
---
<!-- [LAYER: UI] -->
# Dreambees Omega Architecture Visuals Skill

This workspace skill standardizes how coding agents produce, visually verify, and embed high-craft technical visuals for **Dreambees Omega** milestones (such as `docs/zenith-workload-isolation-and-streaming/`).

## When to Use This Skill
- Authoring or updating milestone whitepapers, stakeholder handoffs, or architectural philosophy guides.
- Documenting Joyzoning 5-zone changes (`DOMAIN`, `CORE`, `INFRASTRUCTURE`, `UI`, `PLUMBING`) or reproducible benchmark improvements.
- Refreshing visual assets after changing bulkhead lane policies, WAL batch mechanics, L1 caches, or Admin Telemetry UI.

## Standard Visual Language
1. **Canvas & Aspect Ratio**: 16:9 widescreen (`1344x756` or `1920x1080`), dark slate-obsidian backdrop (`#0A0E17` -> `#111827`) with subtle isometric gridlines.
2. **Semantic Palette**:
   - **Priority / Checkout / Verified Green**: Emerald (`#10B981`)
   - **Core Orchestration / Single-Flight / Cache**: Cyan (`#06B6D4`)
   - **Domain Purity / WAL Durability / HCASOBJ**: Amber Gold (`#F59E0B`)
   - **Shedding / Backpressure / 503 Guard**: Coral Red (`#EF4444`)
   - **Infrastructure / Storage / Press**: Violet (`#8B5CF6`)
3. **Typography & Clarity**: Clean geometric sans-serif headers, monospace labels for real module names and metrics, generous whitespace, zero clipped or garbled glyphs.

## End-to-End Execution Protocol
1. **Extract Ground Truth First**: Run `cargo test --test zenith_benchmark -- --nocapture` and inspect real module paths before drafting prompts. Never invent unmeasured latency numbers.
2. **Select Prompts**: Read [`references/prompt-templates.md`](references/prompt-templates.md) and adapt exact metrics and module names to the current milestone.
3. **Invoke Parallel `image-generator` Subagents**: Launch one `image-generator` subagent per target visual with distinct roles so all visuals render concurrently.
4. **Mandatory Visual Inspection**: Call `read_file` on every generated image path. Verify:
   - All text labels are sharp, spelled accurately, and unclipped.
   - Metrics match the exact benchmark stdout.
   - Diagrams faithfully reflect Joyzoning dependency direction (`UI -> CORE -> DOMAIN <- INFRASTRUCTURE`; `PLUMBING` leaf).
   - Regenerate any visual with garbled labels or visual defects before syncing.
5. **Sync Into Repo**: Run the bundled sync script to copy verified artifacts into the target milestone `visuals/` directory with clean filenames and deterministic extensions:
   ```bash
   node .agents/skills/omega-architecture-visuals/scripts/sync-visuals.mjs \
     --dest docs/zenith-workload-isolation-and-streaming/visuals \
     --map omega_workload_isolation_architecture=/abs/path/to/img1.jpg \
     --map omega_wal_batch_and_cache_benchmarks=/abs/path/to/img2.jpg
   ```
6. **Embed with Repository-Relative Links Only**: Reference images using relative paths (e.g., `![Workload Isolation Architecture](visuals/omega_workload_isolation_architecture.jpg)`). Never commit `file:///` links.
7. **Run Verification Gate**: Confirm `npm run docs:check` passes cleanly.
