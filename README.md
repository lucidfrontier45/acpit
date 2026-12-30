# acpit

[![License: MITNC-1.1](https://img.shields.io/badge/License-MITNC--1.1-red.svg)](https://github.com/the-shop/mitnc/blob/v1.1/LICENSE)

**A fast, cross-platform Rust cockpit for ACP agents, Markdown, Git, and terminals across local, WSL, and SSH.**

> ⚠️ **Work in Progress:** `acpit` is currently under active development. APIs, protocols, and features are subject to change.

---

## Overview

**acpit** (*ACP + Cockpit*) is a modern development cockpit built around the **Agent Client Protocol (ACP)**.

Designed for spec-driven and AI-assisted development, `acpit` brings together a rich Markdown editor/viewer (built on top of [Markion](https://github.com/willmove/markion)), a file explorer, Git integration, and an integrated PTY terminal into a single lightweight Rust application.

Instead of relying on slow SFTP transfers or ad-hoc SSH commands, `acpit` adopts a **Zed-inspired Split Architecture**: when connecting to WSL or remote SSH servers, it automatically deploys a tiny, zero-dependency static binary (`acpit-bridge`) and multiplexes all traffic over a single `stdio` stream. This delivers the exact same snappy experience whether you are working locally or on a remote machine.

---

## Key Features

- **Native ACP Client:** Spawn, switch, and manage ACP-compatible AI agents with integrated permission prompts and live streaming output.
- **Seamless Local, WSL, and SSH Support:** Transparent remote workspaces powered by an auto-deployed single-binary Remote Bridge (`musl` static build).
- **Rich Markdown Editor & Viewer:** Built on Markion for smooth writing, live preview, and remote relative-path image rendering—ideal for spec-driven workflows.
- **Integrated Terminal:** Full-featured PTY terminal (`portable-pty`) supporting colors, interactive apps, resizing, and direct integration with ACP agent command execution.
- **Git Integration:** View status, inspect diffs, stage changes, and commit directly from the cockpit—executed natively in the target environment.
- **Fast & Cross-Platform:** Written in Rust with zero runtime dependencies on remote hosts.

---

## Architecture

`acpit` decouples the UI from the execution environment through a unified `WorkspaceClient` trait. Locally, the UI invokes `host-core` directly in-process with zero overhead. Remotely, it communicates with `acpit-bridge` over a multiplexed, length-prefixed **MessagePack** stream on `stdio`.

```text
┌──────────────────────────────────────────────────────────┐
│  UI Layer (Markion-based / Cross-platform)               │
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

The UI (`acpit-app`) uses GPUI's D3D11 renderer, whose build script compiles HLSL shaders with **`fxc.exe`** from the Windows SDK. This requirement applies to both `x86_64-pc-windows-gnu` and `x86_64-pc-windows-msvc` targets; without it the build fails with `Failed to find the Windows SDK`.

Required files (they must sit in the same directory):

- `fxc.exe` — the HLSL compiler shipped with the Windows SDK (`C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64\`)
- `d3dcompiler_47.dll` — the same SDK directory, loaded by `fxc.exe`

### Setup

1. Install the [Windows SDK](https://developer.microsoft.com/windows/downloads/windows-sdk/) (`winget install Microsoft.WindowsSDK`), or extract the [`Microsoft.Windows.SDK.CPP`](https://www.nuget.org/packages/Microsoft.Windows.SDK.CPP) NuGet package (`c/bin/<version>/x64/`).
2. If the SDK is installed in the standard location it is auto-detected via the registry. Otherwise point `GPUI_FXC_PATH` at `fxc.exe`:

   ```powershell
   $env:GPUI_FXC_PATH = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\fxc.exe'
   cargo build
   ```

   The build script only checks `GPUI_FXC_PATH` and the registered Windows SDK location — **having the directory on `PATH` is not enough**. Any directory works as long as `fxc.exe` and `d3dcompiler_47.dll` are together, e.g. a copy extracted from the NuGet package:

   ```powershell
   Invoke-WebRequest 'https://www.nuget.org/api/v2/package/Microsoft.Windows.SDK.CPP/10.0.26100.1742' -OutFile sdk.zip
   Expand-Archive sdk.zip -DestinationPath sdk
   New-Item -ItemType Directory -Force D:\bin
   Copy-Item sdk\c\bin\10.0.26100.0\x64\fxc.exe, sdk\c\bin\10.0.26100.0\x64\d3dcompiler_47.dll D:\bin\
   ```

   To avoid setting the variable in every shell, persist it as a user environment variable:

   ```powershell
   setx GPUI_FXC_PATH "D:\bin\fxc.exe"   # takes effect in new terminals
   ```

   or put it in a local `.cargo/config.toml` in the repository root (machine-specific; do not commit it):

   ```toml
   [env]
   GPUI_FXC_PATH = "D:/bin/fxc.exe"
   ```

   Do not commit `fxc.exe` itself: it is Microsoft's redistributable-restricted binary.

The MSVC toolchain normally already includes the Windows SDK via Visual Studio Build Tools; with the GNU toolchain (MinGW) the SDK is not otherwise required, so `fxc.exe` must be provided separately. The CLI alone can be built without it:

```sh
cargo build -p acpit
```

See [UI Integration](docs/04_ui_integration.md) for details.

---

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
