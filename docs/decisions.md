# Architectural Decisions

- [2026-12-03] | Trait-driven `DomainKernel` + shared `plait-runtime` | Avoids duplicating CLI, stdio MCP, and hardened HTTP/1.1 boilerplate across rewritten headless apps.
- [2026-12-03] | Zero-bloat dependency budget (`serde`, `serde_json`, `thiserror` only) | Keeps cold-start, binary size, and WASM footprint minimal without heavy frameworks.
- [2026-12-03] | Reference domain `plait-domain-svg` | Pure-Rust 2D vector engine demonstrating constructors, pipeline ops, query notes, bundle export, and strict validation without external crates.
