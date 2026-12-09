<!-- [LAYER: UI] -->
# Milestone Visual Generation Skill Guide (`omega-architecture-visuals`)

This milestone includes a reusable workspace skill installed at [`.agents/skills/omega-architecture-visuals/SKILL.md`](../../../.agents/skills/omega-architecture-visuals/SKILL.md) so future contributors and coding agents can regenerate, verify, and sync dark-mode architectural diagrams, benchmark infographics, and UI showcases whenever Dreambees Omega evolves.

## Skill Directory Layout

```text
.agents/skills/omega-architecture-visuals/
├── SKILL.md                          # Complete operational protocol & visual standards
├── references/
│   └── prompt-templates.md           # Structured 16:9 templates for blueprints, benchmarks & UI
└── scripts/
    └── sync-visuals.mjs              # Magic-byte extension detector & deterministic sync tool
```

## Quick Reproduction Steps

1. Capture fresh verified numbers first:
   ```bash
   cargo test --test zenith_benchmark -- --nocapture
   ```
2. Follow [`.agents/skills/omega-architecture-visuals/SKILL.md`](../../../.agents/skills/omega-architecture-visuals/SKILL.md) and adapt [`prompt-templates.md`](../../../.agents/skills/omega-architecture-visuals/references/prompt-templates.md) with the exact measured numbers and module paths.
3. Generate visuals with the `image-generator` subagent, **visually inspect every output** for sharp typography and factual accuracy, then sync into `visuals/`:
   ```bash
   node .agents/skills/omega-architecture-visuals/scripts/sync-visuals.mjs \
     --dest docs/zenith-workload-isolation-and-streaming/visuals \
     --map omega_workload_isolation_architecture=/path/to/blueprint.jpg \
     --map omega_wal_batch_and_cache_benchmarks=/path/to/benchmarks.jpg \
     --map omega_epoch_cache_and_hcasobj_flow=/path/to/cache_flow.jpg
   ```
4. Verify all relative image links and Joyzoning layer headers pass:
   ```bash
   npm run docs:check
   ```
