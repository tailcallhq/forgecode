# Agent doc inventory

Sources: `AGENTS.md` (7331 B), `docs/tool-guidelines.md` (4588 B).

Classes: **M** = mechanically enforced (test/script), **M-new** = enforcement added in this PR, **J** = judgment-only (stays as prose), **S** = stale/fixed.

| # | Claim (source line) | Class | Enforcement |
|---|---|---|---|
| 1 | anyhow::Result in services/repos (AGENTS:7) | J | - |
| 2 | Domain errors via thiserror (AGENTS:8) | J | - |
| 3 | No `From` for domain errors (AGENTS:9) | J | - |
| 4 | Arrange/act/assert test structure (AGENTS:13) | J | - |
| 5 | Use pretty_assertions (AGENTS:26) | M-new | `scripts/check-agent-rules.sh` R2 (ratchet, baseline 45) |
| 6 | Fixtures, assert_eq!/assert!, unwrap, naming (AGENTS:28-79) | J | - |
| 7 | Tests in same file as source (AGENTS:42) | J | - |
| 8 | Verify with cargo insta test; no release builds (AGENTS:94-107) | J | - |
| 9 | derive_setters on domain types (AGENTS:111) | J | - |
| 10 | Rust docs on public items, no examples (AGENTS:115-117) | J | candidate: `missing_docs` lint (not enabled; too noisy today) |
| 11 | Confirm before changing tests vs impl (AGENTS:121) | J | - |
| 12 | Commit trailer (AGENTS:127) | J | - |
| 13 | Service principles (AGENTS:135-142) | J | - |
| 14 | No `Box<dyn>` in services (AGENTS:138) | M-new | check script R1 (count 0) |
| 15 | Tool description <=1024 chars, must not grow (tool-guidelines) | M-new | `cargo test -p forge_domain within_1024` |
| 16 | Tool registry path (tool-guidelines:30) | S | fixed to `ToolCatalog` / `forge_app/src/tool_registry.rs`; check script R3 guards against stale paths |
