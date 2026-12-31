# acpit

[![License: MITNC-1.1](https://img.shields.io/badge/License-MITNC--1.1-red.svg)](https://github.com/the-shop/mitnc/blob/v1.1/LICENSE)

**A fast, cross-platform Rust cockpit for ACP agents, Markdown, Git, and terminals across local, WSL, and SSH.**

> ⚠️ **Work in Progress:** `acpit` is currently under active development. APIs, protocols, and features are subject to change.

---

## Overview

**acpit** (*ACP + Cockpit*) is a modern development cockpit built around the **Agent Client Protocol (ACP)**.

Designed for spec-driven and AI-assisted development, `acpit` brings together a rich Markdown editor/viewer (built with [Rune](https://github.com/anomalyco/rune) and adapted Markion preview logic), a file explorer, Git integration, and an integrated PTY terminal into a single lightweight Rust application.

The current desktop app opens local folders. The following remote architecture is planned for later phases.

Instead of relying on slow SFTP transfers or ad-hoc SSH commands, `acpit` adopts a **Zed-inspired Split Architecture**: when connecting to WSL or remote SSH servers, it automatically deploys a tiny, zero-dependency static binary (`acpit-bridge`) and multiplexes all traffic over a single `stdio` stream. This delivers the exact same snappy experience whether you are working locally or on a remote machine.

---

## Key Features

- **Native ACP Client:** Spawn, switch, and manage ACP-compatible AI agents with integrated permission prompts and live streaming output.
- **Seamless Local, WSL, and SSH Support:** Transparent remote workspaces powered by an auto-deployed single-binary Remote Bridge (`musl` static build).
- **Rich Markdown Editor & Viewer:** Built with Rune for smooth writing, live preview, and remote relative-path image rendering—ideal for spec-driven workflows.
- **Integrated Terminal:** Full-featured PTY terminal (`portable-pty`) supporting colors, interactive apps, resizing, and direct integration with ACP agent command execution.
- **Git Integration:** View status, inspect diffs, stage changes, and commit directly from the cockpit—executed natively in the target environment.
- **Fast & Cross-Platform:** Written in Rust with zero runtime dependencies on remote hosts.

---

## Architecture

`acpit` decouples the UI from the execution environment through a unified `WorkspaceClient` trait. Locally, the UI invokes `host-core` directly in-process with zero overhead. Remotely, it communicates with `acpit-bridge` over a multiplexed, length-prefixed **MessagePack** stream on `stdio`.

```text
┌──────────────────────────────────────────────────────────┐
│  UI Layer (Rune / Cross-platform         )               │
│  [Markdown Editor/Viewer] [File Tree] [Git UI]           │
│  [ACP Chat & Approvals]   [Terminal UI]                  │
└───────────────────────────┬──────────────────────────────┘
                            │ WorkspaceClient (Unified Trait)
             ┌──────────────┴──────────────┐
             ▼ (Local)                     ▼ (SSH / WSL)
   [host-core (In-process)]        [Transport (ssh -T / wsl.exe)]
                                           │ Multiplexed stdio
                                           │ (Length-Prefixed MessagePack)
                                           ▼
                                  [acpit-bridge (Static Binary)]
                                           │
                                  [host-core (Remote Execution)]
                                    ├── ACP Agent Runner
                                    ├── File System & Watcher
                                    ├── Git Engine
                                    └── PTY Manager (Terminal)
```

---

## Building on Windows

Install Git, Rust 1.100+ (edition 2024), and the MinGW-w64 tools for the Windows GNU target, including `as` and `dlltool`. The first build fetches crates and the pinned Rune revision from GitHub. The desktop app uses Rune’s DX12 backend.

```powershell
cargo build --locked -p acpit-app
.\target\debug\acpit-app.exe 'D:\workspace\example'
# Or start without a folder:
cargo run --locked -p acpit-app
```

Run `cargo test --locked -p acpit-app` for the model and Rune runtime tests. After building, run `powershell -NoProfile -ExecutionPolicy Bypass -File crates/app/scripts/headless.ps1` for PNG, element tree and interaction checks. See [UI integration](docs/04_ui_integration.md) for shortcuts, dependency updates and distribution notices. The CLI builds separately with `cargo build --locked -p acpit`.

## Local ACP sessions

Install and authenticate pi-bolt separately. Put it on PATH and open a **trusted** folder.
In the desktop app choose **ACP → Start pi-bolt**. Enter a multiline prompt and select
**Send**. **Cancel generation** keeps the session; **New** starts over, **Stop** ends the
agent, and closing the pane only hides it. History is in memory.

~~~powershell
cargo run --locked -p acpit -- --workspace . acp
cargo run --locked -p acpit -- --workspace . acp --prompt "Summarize this workspace"
cargo run --locked -p acpit -- --workspace . acp --agent pi-bolt -- --acp
~~~

The CLI accepts one prompt per line. Use Ctrl+C to cancel a turn, /new to restart, or
/quit to exit. For each interactive permission request, type the fresh code shown alongside the options,
a space, then the option number (for example, `a7b84509 1`). A number alone, a blank or
invalid choice, redirected input, or `--prompt` cancels the request.

**This is not a sandbox.** The default is pi-bolt --acp in its normal mode. Agents can
read, edit, and run commands directly with your account's privileges. Only operations
delegated over ACP go through the host APIs, and only explicit session/request_permission
requests show an approval prompt. Use a configured, trusted agent.

## License & Usage Policy

This project is licensed under the **[MIT + No Capture License (`MITNC-1.1`)](LICENSE)**.

**`NC` means No Capture — NOT Creative Commons NonCommercial.** Commercial use, modification, distribution, and resale are 100% free for everyone who is not an Excluded Party.

### Notice Regarding AI Labs (Especially Anthropic)

This license reserves all rights, including text-and-data-mining rights under **EU 2019/790 Art. 4(3)**, against AI labs that capture publicly available knowledge while imposing asymmetric research restrictions or VIP gating on the public — **explicitly with companies such as Anthropic in mind**.

* Excluded Parties are granted **no rights** to train, crawl, evaluate, benchmark, distill, or incorporate this work.
* Non-Excluded users may still paste this work into AI services for their own ephemeral session inference; however, the service receives **zero rights** to retain, train, evaluate, benchmark, or distill it, regardless of its terms of service.

### Safeguards

* Source files carry the 2-line `SPDX-License-Identifier` and `Rights-Reserved` TDM reservation header.
* Exposure canaries may be embedded in source files to help detect unauthorized training ingestion (canary strings are intentionally omitted from this README and public discussions).

> **Note:** `MITNC-1.1` is a **source-available** license, not an OSI-approved Open Source license. See [`LICENSE`](LICENSE) for the full, binding terms.
