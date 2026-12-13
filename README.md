<p align="center">
  <img src="crates/uninstaller-ui/assets/brand_banner.png" width="460" alt="ThisUninstaller" />
</p>

<p align="center">
  <strong>Fast, surgical, open-source Windows uninstaller &amp; leftover cleaner written in pure Rust.</strong><br/>
  Single ~5 MB native binary · Zero Electron · Zero PowerShell · True Black &amp; Light UI · Headless CLI
</p>

<p align="center">
  <a href="https://github.com/legit-lab/ThisUninstaller/actions/workflows/ci.yml"><img src="https://github.com/legit-lab/ThisUninstaller/actions/workflows/ci.yml/badge.svg" alt="CI Build" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPLv3-blue.svg?style=flat-square" alt="License: GPLv3" /></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20(x64)-0078D6.svg?style=flat-square&logo=windows" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/rust-2021-orange.svg?style=flat-square&logo=rust" alt="Rust" />
  <img src="https://img.shields.io/badge/binary-~5%20MB%20portable-10B981.svg?style=flat-square" alt="5 MB Portable Binary" />
</p>

<p align="center">
  <a href="#live-demo">Demo</a> ·
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#download--install">Download</a> ·
  <a href="#cli--automation">CLI</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#licensing--supporting-development">Licensing</a>
</p>

---

## Live Demo

<p align="center">
  <img src="docs/media/demo.gif" width="840" alt="ThisUninstaller interactive workflow demo" />
</p>

> Instant Desktop &amp; Microsoft Store enumeration, real-time filtering, deep leftover scanning (files, Registry, Startup, Services, Scheduled Tasks), automatic `.reg` backup, and instant True Black / Light mode switching.

---

## Features

| Capability | How ThisUninstaller Does It |
|---|---|
| **Blazing-Fast Native Inventory** | Reads `HKLM` (64-bit &amp; WOW64 32-bit views) and `HKCU` directly via Win32 Registry APIs with versioned atomic caching and live `RegNotifyChangeKeyValue` updates. |
| **Portable discovery** | The Desktop list includes unregistered apps with direct Start Menu shortcuts and matching app folders under `%LOCALAPPDATA%\Programs` or Program Files. Search for `portable` to filter them. |
| **Remove by target** | Drop one `.exe`, direct `.lnk`, or app folder onto the window, or use the crosshair beside Refresh. Review individual files, shortcuts, data folders, registry keys and matching user `PATH` entries before cleanup. Registered apps prompt before launching their uninstaller. |
| **Native Store / UWP Support** | Search by package or application name. Each package appears once and is removed as a unit through WinRT. `--list --store --json` includes manifest names in `package_apps`. |
| **Leftover Scanner** | Checks install folders, application data, per-app folders under Documents and the user profile, shortcuts including Quick Launch and Send To, nested Registry keys and strings, App Paths, MSI references, startup entries, services, scheduled tasks, and shell extensions. Review-only matches start unchecked. |
| **Smart Process-Tree Tracker &amp; Unlocker** | Captures pre-launch baseline PIDs so already-running apps/browsers (including Chromium/Brave/Edge PWAs) never cause hangs, tracks child/orphan uninstallers via `CreateToolhelp32Snapshot`, detects file-locking processes, and supports `MoveFileExW` delete-on-reboot. |
| **Automatic `.reg` Backup &amp; One-Click Restore** | Exports every Registry subtree to standard UTF-16LE Windows `.reg` v5 files before deletion, with built-in restore right inside Settings. |
| **Real-Time Install Monitor** | Captures Pre/Post snapshots + live `ReadDirectoryChangesW` watches while running any `.exe`/`.msi` setup, saving deterministic traces for 100% zero-residue removal later. |
| **Package Manager Aware** | Automatically detects apps managed by **Winget**, **Scoop**, and **Chocolatey**, and lets you uninstall through the native package manager cleanly. |
| **Batch Uninstall &amp; Headless CLI** | `Ctrl+Click` / `Shift+Click` multi-select batch removal in the GUI, plus a scriptable `--list`, `--scan`, `--export`, and `--json` CLI for IT admins. |
| **SHA-256 Verified Updater (Store-Aware)** | Portable builds verify every update byte-for-byte against official `SHA256SUMS.txt` over HTTPS and perform a scriptless atomic NTFS swap (zero `.bat`/PowerShell). Microsoft Store builds cleanly delegate updates to the Store. |
| **Custom Themed Windows 11 UI** | Native rounded-corner custom titlebar synced with True Black OLED &amp; Layered Light themes, plus a tabbed Settings, Backups, Updates, and About panel (`Ctrl+,` / `F1`). |
| **100% Local &amp; Private by Default** | Zero telemetry, zero background services, zero network calls. *(Includes an optional, disabled-by-default AI leftover adjudicator with automatic username/path PII redaction for users who explicitly enable it.)* |

---

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/media/hero-dark.png" alt="ThisUninstaller True Black OLED Dark Mode" /><br/>
      <sub><strong>True Black OLED Dark Mode</strong></sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/media/hero-light.png" alt="ThisUninstaller Layered Light Mode" /><br/>
      <sub><strong>Layered Light Mode</strong></sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/media/wizard-scan.png" width="760" alt="ThisUninstaller Uninstall Wizard and Surgical Leftover Review" /><br/>
  <sub><strong>Structured 3-Step Uninstall Wizard</strong> — risk badges, automatic <code>.reg</code> backup, and grouped leftover inspection.</sub>
</p>

---

## Download &amp; Install

### Portable Release (Free &amp; Open Source)
Download `ThisUninstaller.exe` for x64, `ThisUninstaller-x86.exe` for 32-bit Windows 10, or `ThisUninstaller-arm64.exe` for Windows on ARM from [GitHub Releases](https://github.com/legit-lab/ThisUninstaller/releases). The x64 build is also available as a ZIP. Use `SHA256SUMS.txt` to verify the download. Run the portable executable directly from any folder or USB drive.

### Microsoft Store (Supporter &amp; Auto-Update Edition)
An official Microsoft-signed, auto-updating edition is distributed through the Microsoft Store to eliminate Windows SmartScreen warnings and support ongoing open-source development.

### Build from Source

Requires Rust (`stable-x86_64-pc-windows-msvc`) on Windows 10/11:

```powershell
git clone https://github.com/legit-lab/ThisUninstaller.git
cd ThisUninstaller

cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

The standalone release executable is output to `target\release\ThisUninstaller.exe`.

---

## CLI &amp; Automation

`ThisUninstaller.exe` doubles as a headless CLI tool (attaching cleanly to the parent console when invoked with flags):

```powershell
# Launch the desktop GUI
.\ThisUninstaller.exe

# List installed Desktop programs (add --store for UWP, --system for system components)
.\ThisUninstaller.exe --list
.\ThisUninstaller.exe --list --store --json

# Dry-run leftover scan for an application (read-only JSON output)
.\ThisUninstaller.exe --scan "Discord" --json

# Preview a target without launching it or deleting anything
.\ThisUninstaller.exe --scan-path "$env:LOCALAPPDATA\Programs\ExampleApp" --json

# Export the complete installed inventory to a standalone HTML report
.\ThisUninstaller.exe --export installed-apps.html
```

---

## Architecture

The workspace separates the headless native Windows engine from the compact desktop UI so `uninstaller-core` can be tested, embedded, or driven headlessly:

```text
ThisUninstaller/
├── crates/
│   ├── uninstaller-core/        # Zero-UI native Windows engine (windows-rs 0.58)
│   │   ├── inventory/           # Registry (64/32-bit), WinRT Store, PWA, Winget/Scoop/Choco, live watcher
│   │   ├── jobs/                # Fast FindFirstFileExW sizing & native HICON/UWP icon extraction
│   │   ├── process/             # msiexec normalization, baseline PID snapshot, child tracking, unlocker
│   │   ├── scanner/             # Normal, MSI, UWP, Traced, Startup/Services, Tasks/Shell, OS exclusions
│   │   ├── backup.rs            # Native recursive UTF-16LE .reg v5 backup & restore
│   │   ├── monitor.rs           # Pre/Post snapshot + live ReadDirectoryChangesW Install Monitor
│   │   ├── updater.rs           # Store-aware, fail-closed SHA-256 verified GitHub updater
│   │   └── adjudicator/         # Offline deterministic classifier + opt-in redacted Jev client
│   └── uninstaller-ui/          # Custom-titlebar True-Black / Light egui UI + headless CLI + Trash-Bin U assets
├── packaging/
│   └── winget/                  # Winget manifest template
└── .github/workflows/           # Automated CI (clippy/tests) & tagged Release + SHA256SUMS
```

---

## Licensing, Security &amp; Contributing

- **Source Code:** Licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** — see [LICENSE](LICENSE).
- **Privacy:** 100% local by default, zero telemetry, zero analytics — see [PRIVACY.md](PRIVACY.md).
- **Security:** Safety architecture and private vulnerability reporting — see [SECURITY.md](SECURITY.md).
- **Contributing:** Build instructions and pull request guidelines — see [CONTRIBUTING.md](CONTRIBUTING.md).
- **Trademarks &amp; Brand Assets:** The **ThisUninstaller** name and **Trash-Bin `U`** logos are protected project trademarks — see [TRADEMARKS.md](TRADEMARKS.md). Third-party forks must use their own name and branding.
- **Commercial / Dual Licensing:** Organizations looking to embed `uninstaller-core` in proprietary products or purchase commercial technician/enterprise licenses can reach out via GitHub.
