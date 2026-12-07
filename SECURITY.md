# Security Policy

**ThisUninstaller** runs with elevated privileges on Windows to uninstall applications and clean leftover files, Registry keys, and Scheduled Tasks. We treat security and system safety as first-class engineering priorities.

## Built-In Safety Guarantees

- **Zero Telemetry / Local-First:** No network calls occur during normal operation.
- **OS-Critical Registry Guards:** Core Windows Registry trees (`SideBySide`, `Fusion`, `Installer`, `.NETFramework`, `Component Based Servicing`, `Software\Classes`, system hives) are strictly protected from deletion.
- **Protected Directory Guards:** System roots (`Windows`, `Program Files`, `Users`, drive roots, and host browser directories for PWAs) can never be deleted as leftover folders.
- **Automatic `.reg` Backups:** Every Registry subtree selected for removal is exported to a standard UTF-16LE `.reg` v5 backup locally before deletion.
- **Fail-Closed SHA-256 Updater:** Portable builds verify downloaded updates byte-for-byte against the release's `SHA256SUMS.txt` over HTTPS (restricted exclusively to official GitHub release hosts) before swapping binaries, with zero `.bat` / `cmd.exe` / PowerShell scripts. Microsoft Store builds delegate updates exclusively to the Microsoft Store.

## Reporting a Vulnerability

If you discover a security vulnerability (such as an unsafe path deletion bypass, privilege escalation flaw, or update verification issue):

1. **Please do NOT open a public GitHub Issue.**
2. Report it privately using **GitHub Security Advisories** (`Security → Advisories → Report a vulnerability`) on [legit-lab/ThisUninstaller](https://github.com/legit-lab/ThisUninstaller/security/advisories).
3. Include reproduction steps, Windows version, and potential impact.

We aim to acknowledge reports promptly and publish verified fixes with transparent SHA-256 checksums.
