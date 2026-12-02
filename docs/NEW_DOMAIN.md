# Stripping an Application into a Plait Domain

Follow these 4 steps to turn any heavy desktop/GUI workflow into a tiny headless engine:

## 1. Define the Domain Model (`DomainItem`)
Create a new crate `crates/plait-domain-<name>/` and implement `plait_kernel::DomainItem` on your core data structure (e.g., `Document`, `AudioGraph`, `ImageBuffer`):
- `is_valid(&self) -> bool`: enforce domain invariants (finite dimensions, closed geometry, valid schema).
- `invariants(&self) -> serde_json::Value`: return compact structured metrics.
- `summary(&self) -> String`: return a 1-line compact summary for LLM observations.

## 2. Implement `DomainKernel`
Wire your domain operations into `plait_kernel::DomainKernel`:
- `spec()` & `spec_gbnf()`: write a concise (~200–400 token) pipe language spec and matching GBNF grammar for constrained decoding.
- `spec_topic(topic)`: expose advanced features on demand (`inspect(topic=...)`) so the base MCP tool schema stays `< 800` tokens.
- `eval_ctor(...)` & `apply_op(...)`: map constructors (`rect`, `load`, ...) and pipe transforms (`| filter(...)`, `| crop(...)`).
- `is_op(...)` & `is_keyword(...)`: declare pipe ops that also work functionally (`op(item, ...)`) and bare selector keywords (`top`, `x`, `center`).
- `export_bytes(...)`: serialize to your target binary/text formats (`.svg`, `.pdf`, `.png`, `.json`, ...).

## 3. Swap the Kernel in `plait-app` & `plait-wasm`
Replace `SvgKernel` with `YourKernel` in:
- `crates/plait-app/src/bin/{plait,plait_mcp,plait_server}.rs`
- `crates/plait-wasm/src/lib.rs`

## 4. Verify Invariants & Sandbox Rules
Run `cargo test --workspace --release` to test:
- Transactional rollback on invalid scripts (`plait-lang`)
- Hardened HTTP header/body limits & disabled host-FS reads (`plait-runtime::server`)
- MCP JSON-RPC protocol & CoW `checkpoint`/`rollback` (`plait-runtime::mcp`)
