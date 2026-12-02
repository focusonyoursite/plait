# Plait — Spec & Slice Plan

## 1. Doel & Buiten scope
- **Doel:** Herbruikbare, trait-gestuurde pure-Rust boilerplate om zware desktop-applicaties te strippen tot snelle, agent-native headless engines (CLI + stdio MCP + geharde HTTP/1.1-server + WASM C-ABI) met een declaratieve pipe-taal (`plait-lang`) en CoW-transacties.
- **Buiten scope:** GUI-rendering of vensterbeheer, externe databases/ORM's, cloud-SDK's of een voorgecompileerde `.wasm`-binary in git.

## 2. Interfaces & Types
```rust
pub trait DomainItem: Clone + Send + Sync + 'static {
    fn invariants(&self) -> serde_json::Value;
    fn summary(&self) -> String;
    fn is_valid(&self) -> bool;
}

pub trait DomainKernel: Send + Sync + 'static {
    type Item: DomainItem;
    fn name(&self) -> &'static str;
    fn spec(&self) -> &'static str;
    fn spec_gbnf(&self) -> &'static str;
    fn spec_topic(&self, topic: &str) -> Result<&'static str, String>;
    fn is_op(&self, _name: &str) -> bool { false }
    fn is_keyword(&self, _id: &str) -> bool { false }
    fn eval_ctor(&self, name: &str, pos: &[Val<Self::Item>], kw: &HashMap<String, Val<Self::Item>>, ctx: &mut EvalCtx<'_, Self::Item>) -> Result<Val<Self::Item>, String>;
    fn apply_op(&self, item: Self::Item, op: &str, pos: &[Val<Self::Item>], kw: &HashMap<String, Val<Self::Item>>, ctx: &mut EvalCtx<'_, Self::Item>) -> Result<Self::Item, String>;
    fn export_bytes(&self, session: &Session<Self::Item>, format: &str, target: Option<&str>, opts: &ExportOpts) -> Result<Vec<u8>, String>;
}
```
Kernstructuren: `Val<T>`, `Session<T>`, `Observation`, `ExportOpts`.

## 3. Modulaire deeltaken
- [x] Stap 1: Repo-initialisatie, `TASK.md`, `docs/decisions.md` en workspace `Cargo.toml`
- [x] Stap 2: `plait-kernel` (Session/CoW/DomainKernel) en generieke `plait-lang` pipe-evaluator
- [x] Stap 3: Referentie-domein `plait-domain-svg` + `grammar/plait_svg.gbnf`
- [x] Stap 4: Herbruikbare `plait-runtime` (CLI/MCP/HTTP) + dunne `plait-app` en `plait-wasm` crates
- [x] Stap 5: Documentatie, `run.sh`/`start.bat`, GitHub CI en volledige verificatie
