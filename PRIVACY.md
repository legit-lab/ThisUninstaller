# Privacy Policy — ThisUninstaller

**Last updated:** 2026-12-08  
**Publisher:** Legit Lab

## 1. Local-First & Zero Telemetry

**ThisUninstaller** is designed to run **100% locally on your Windows device**. By default:

- We do **not** collect, store, or transmit any personal data, usage analytics, crash telemetry, or installed software inventories.
- Application caches (`%LOCALAPPDATA%\thisuninstaller\cache.v1.json`), Install Monitor traces, and Registry `.reg` backups are stored strictly on your local disk under your user profile.
- **ThisUninstaller** makes **zero network requests** during normal operation.

## 2. Optional Third-Party AI Adjudicator (Disabled by Default)

If you explicitly opt in to the optional **TypeSafe AI (Jev)** leftover adjudicator inside Settings and supply your own endpoint/API key:

- Only the candidate leftover path and software metadata required for classification are sent to the endpoint you configure.
- Windows user-profile paths (such as `C:\Users\<username>`) are automatically redacted to `%USERPROFILE%` before any request leaves your machine.
- You can disable this feature at any time in Settings; when disabled, zero network traffic occurs.

## 3. External Links

Features that explicitly open external websites (such as clicking *Publisher Website* or *Search Online* in the context menu) launch your default web browser only when triggered directly by you.

## 4. Open Source Transparency

The full source code of **ThisUninstaller** is auditable under GPLv3 at [https://github.com/legit-lab/ThisUninstaller](https://github.com/legit-lab/ThisUninstaller).

## 5. Contact

For privacy inquiries, please open an issue at [https://github.com/legit-lab/ThisUninstaller/issues](https://github.com/legit-lab/ThisUninstaller/issues).
