# Contributing to ThisUninstaller

Thank you for your interest in contributing to **ThisUninstaller**!

## Development Prerequisites

- Windows 10 or Windows 11 (`x86_64`)
- Rust stable toolchain (`stable-x86_64-pc-windows-msvc`) with `clippy` and `rustfmt`

## Workspace Layout

- `crates/uninstaller-core` — Zero-UI native Windows engine (Registry/WinRT inventory, process-tree tracker, leftover scanners, `.reg` backup/restore, `ReadDirectoryChangesW` Install Monitor, SHA-256 verified updater).
- `crates/uninstaller-ui` — Compact `egui`/`eframe` desktop GUI, custom themed Windows 11 titlebar, and headless CLI.

## Local Build & Verification

Before opening a pull request, ensure all checks pass with zero warnings:

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

## Guidelines

- Keep `uninstaller-core` strictly UI-independent so CLI automation and unit tests stay clean and fast.
- Never weaken OS-critical Registry exclusions or protected-directory guards without comprehensive unit tests.
- Maintain zero telemetry and zero background network calls by default.
- Keep commits focused and descriptive.

## License & Trademarks

By contributing, you agree that your contributions will be licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** — see [LICENSE](LICENSE). For brand/logo usage rules, see [TRADEMARKS.md](TRADEMARKS.md).
