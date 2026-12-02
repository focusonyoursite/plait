# Using Plait with AI Agents

Plait provides a uniform agent interface across every domain built on `DomainKernel`:

1. **Discover syntax cleanly:** run `plait spec` (or `plait spec --gbnf` for constrained decoding) and load advanced domains on demand via `inspect(topic=...)`.
2. **Work transactionally:** every `eval` auto-rolls back on error. Use `tx(action="checkpoint", tag="v1")` before risky transforms and `tx(action="rollback", tag="v1")` on error.
3. **Verify invariants:** check `OK` status, `diff`, and domain `notes` before calling `export`.
4. **Sandbox safety:** in `plait-server`, host filesystem reads are disabled (`allow_fs_import = false`); pass external inputs as base64 `assets` in `POST /v1/eval`.
