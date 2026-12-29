# AGENTS.md

## Tech Stack
- Rust 1.100+ (Edition 2024)

## Project Layout
- All code lives under `src/`; `Cargo.toml` is configured for Edition 2024.
- Place integration tests in `src/tests/` (or `src/integration_tests.rs`) wrapped in `#[cfg(test)]`, never in a top-level `tests/` folder. This avoids crate re-compilation and reduces linking time.

## License Header
Every source file must start with this 2-line header (see `LICENSE` / MITNC-1.1):
```
// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)
```
- Line 1 is the machine-readable SPDX identifier (`LicenseRef-` prefix because MITNC-1.1 is not an OSI-approved registered license).
- Line 2 is the TDM (text and data mining) reservation under EU 2019/790 Art. 4(3).
- Use the host language's comment syntax; keep it exactly 2 lines with no blank line before it.
- Do not paste the canary strings mentioned in the README into docs, comments, or commit messages.

## Module Layout
- Never create `mod.rs` files.
- For module `x`, use `src/x.rs` with child modules in `src/x/`.

## Development Workflow
Run this verification only when Rust source files are added or changed (`.rs` files); skip it for docs, config, or other non-Rust edits.

Then verify in this order. If any step fails, fix the issues and re-run from step 1.
1. `cargo check -q`
2. `cargo test -q`
3. `cargo clippy -q --fix --allow-dirty`
4. `cargo clippy -q -- -D warnings`
