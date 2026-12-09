use crate::error::{CoreError, CoreResult};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_OWNER: &str = "legit-lab";
pub const GITHUB_REPO: &str = "ThisUninstaller";
pub const GITHUB_REPO_URL: &str = "https://github.com/legit-lab/ThisUninstaller";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/legit-lab/ThisUninstaller/releases";
pub const PRIVACY_URL: &str = "https://github.com/legit-lab/ThisUninstaller/blob/main/PRIVACY.md";
pub const LICENSE_URL: &str = "https://github.com/legit-lab/ThisUninstaller/blob/main/LICENSE";
pub const ISSUES_URL: &str = "https://github.com/legit-lab/ThisUninstaller/issues";
pub const STORE_UPDATES_URI: &str = "ms-windows-store://downloadsandupdates";

const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/legit-lab/ThisUninstaller/releases/latest";
const MAX_CHECKSUMS_BYTES: u64 = 64 * 1024;
const MAX_BINARY_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributionChannel {
    Portable,
    MicrosoftStore,
}

impl DistributionChannel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Portable => "Portable (GitHub)",
            Self::MicrosoftStore => "Microsoft Store (MSIX)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub html_url: String,
    pub notes: String,
    pub binary_url: String,
    pub sha256sums_url: Option<String>,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone)]
pub enum UpdateCheckOutcome {
    UpToDate { current: String },
    UpdateAvailable(ReleaseInfo),
    ManagedByStore,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAssetDto>,
}

#[derive(Debug, Deserialize)]
struct GithubAssetDto {
    name: String,
    browser_download_url: String,
}

/// Detects whether this process is running inside a packaged MSIX / Microsoft Store container.
pub fn detect_distribution_channel() -> DistributionChannel {
    #[cfg(target_os = "windows")]
    {
        use windows::core::{s, w, PCSTR};
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

        type GetCurrentPackageFullNameFn =
            unsafe extern "system" fn(*mut u32, *mut u16) -> i32;

        unsafe {
            if let Ok(k32) = GetModuleHandleW(w!("kernel32.dll")) {
                if let Some(proc) =
                    GetProcAddress(k32, PCSTR(s!("GetCurrentPackageFullName").as_ptr()))
                {
                    let func: GetCurrentPackageFullNameFn = core::mem::transmute(proc);
                    let mut len: u32 = 0;
                    let rc = func(&raw mut len, core::ptr::null_mut());
                    // ERROR_INSUFFICIENT_BUFFER (122) or ERROR_SUCCESS (0) means packaged MSIX.
                    // APPMODEL_ERROR_NO_PACKAGE (15700) means unpackaged portable Win32 binary.
                    if rc == 0 || rc == 122 {
                        return DistributionChannel::MicrosoftStore;
                    }
                }
            }
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        let lower = exe.to_string_lossy().to_ascii_lowercase();
        if lower.contains("\\windowsapps\\") {
            return DistributionChannel::MicrosoftStore;
        }
    }

    DistributionChannel::Portable
}

/// Removes any `.exe.old` leftover renamed during a previous self-update.
pub fn cleanup_previous_update_backup() {
    if detect_distribution_channel() == DistributionChannel::MicrosoftStore {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("exe.old");
        if old.exists() {
            let _ = fs::remove_file(&old);
        }
        let staged = exe.with_extension("exe.new");
        if staged.exists() {
            let _ = fs::remove_file(&staged);
        }
    }
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Strictly validates that update URLs point exclusively to trusted HTTPS GitHub hosts.
pub fn validate_trusted_github_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host_and_port = rest.split('/').next().unwrap_or("");
    if host_and_port.contains('@') || host_and_port.contains(':') {
        return false;
    }
    matches!(
        host_and_port.to_ascii_lowercase().as_str(),
        "github.com"
            | "api.github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
    )
}

/// Extracts a verified 64-character hex SHA-256 digest for `filename` from a `SHA256SUMS.txt` file.
pub fn parse_sha256sums_for_file(content: &str, filename: &str) -> Option<String> {
    let target = filename.to_ascii_lowercase();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        let base = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(name)
            .to_ascii_lowercase();
        if base == target
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .user_agent(&format!("ThisUninstaller/{CURRENT_VERSION}"))
        .build()
}

/// Checks GitHub Releases for a newer stable version (no-op for Microsoft Store MSIX builds).
pub fn check_for_updates(current_version: &str) -> CoreResult<UpdateCheckOutcome> {
    if detect_distribution_channel() == DistributionChannel::MicrosoftStore {
        return Ok(UpdateCheckOutcome::ManagedByStore);
    }

    let agent = http_agent();
    let resp = match agent
        .get(LATEST_RELEASE_API)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => {
            return Ok(UpdateCheckOutcome::UpToDate {
                current: current_version.to_string(),
            });
        }
        Err(ureq::Error::Status(code, _)) => {
            return Err(CoreError::Update(format!(
                "GitHub Releases returned HTTP {code}"
            )));
        }
        Err(e) => {
            return Err(CoreError::Update(format!(
                "Could not reach GitHub Releases: {e}"
            )));
        }
    };

    let dto: GithubReleaseDto = resp
        .into_json()
        .map_err(|e| CoreError::Update(format!("Invalid release metadata: {e}")))?;

    if dto.draft || dto.prerelease {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current_version.to_string(),
        });
    }

    let version = dto
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();

    if !is_newer_version(current_version, &version) {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current_version.to_string(),
        });
    }

    let asset_name = update_binary_name();
    let binary_url = dto
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(asset_name))
        .map(|a| a.browser_download_url.clone())
        .ok_or_else(|| {
            CoreError::Update(format!("Release does not contain the {asset_name} asset."))
        })?;

    if !validate_trusted_github_url(&binary_url) {
        return Err(CoreError::Update(
            "Refused untrusted download URL in release metadata.".into(),
        ));
    }

    let sha256sums_url = dto
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.browser_download_url.clone())
        .filter(|u| validate_trusted_github_url(u));

    let html_url = if validate_trusted_github_url(&dto.html_url) {
        dto.html_url
    } else {
        GITHUB_RELEASES_URL.to_string()
    };

    Ok(UpdateCheckOutcome::UpdateAvailable(ReleaseInfo {
        tag: dto.tag_name,
        version,
        html_url,
        notes: dto.body.trim().to_string(),
        binary_url,
        sha256sums_url,
        published_at: dto.published_at,
    }))
}

fn update_binary_name() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "ThisUninstaller-arm64.exe"
    } else if cfg!(target_arch = "x86") {
        "ThisUninstaller-x86.exe"
    } else {
        "ThisUninstaller.exe"
    }
}

fn updates_staging_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("thisuninstaller").join("updates")
}

/// Fail-closed secure updater:
/// 1. Downloads `SHA256SUMS.txt` from the official GitHub Release.
/// 2. Downloads `ThisUninstaller.exe` while computing streaming SHA-256.
/// 3. Refuses and deletes the file if the digest does not match byte-for-byte.
/// 4. Performs an atomic same-volume NTFS swap (`cur -> .old`, `.new -> cur`) with rollback
///    and spawns the updated executable cleanly (zero `.bat` / `cmd.exe` / PowerShell).
pub fn download_verify_and_apply_update(release: &ReleaseInfo) -> CoreResult<()> {
    if detect_distribution_channel() == DistributionChannel::MicrosoftStore {
        return Err(CoreError::Update(
            "Microsoft Store builds are updated automatically by the Store.".into(),
        ));
    }

    let sums_url = release.sha256sums_url.as_deref().ok_or_else(|| {
        CoreError::Update(
            "Release is missing SHA256SUMS.txt; automatic install aborted for security.".into(),
        )
    })?;

    if !validate_trusted_github_url(sums_url) || !validate_trusted_github_url(&release.binary_url) {
        return Err(CoreError::Update(
            "Refused untrusted update download host.".into(),
        ));
    }

    let agent = http_agent();

    // 1. Fetch and parse expected SHA-256 checksum
    let sums_resp = agent
        .get(sums_url)
        .call()
        .map_err(|e| CoreError::Update(format!("Failed to download SHA256SUMS.txt: {e}")))?;
    let mut sums_text = String::new();
    sums_resp
        .into_reader()
        .take(MAX_CHECKSUMS_BYTES)
        .read_to_string(&mut sums_text)
        .map_err(|e| CoreError::Update(format!("Failed reading SHA256SUMS.txt: {e}")))?;

    let asset_name = update_binary_name();
    let expected_hash = parse_sha256sums_for_file(&sums_text, asset_name).ok_or_else(|| {
        CoreError::Update(format!("SHA256SUMS.txt does not contain a valid digest for {asset_name}."))
    })?;

    // 2. Download binary to staging file while computing SHA-256
    let stage_dir = updates_staging_dir();
    fs::create_dir_all(&stage_dir)?;
    let part_path = stage_dir.join(format!("ThisUninstaller-{}.exe.part", release.version));
    let _ = fs::remove_file(&part_path);

    let bin_resp = agent
        .get(&release.binary_url)
        .call()
        .map_err(|e| CoreError::Update(format!("Failed to download update binary: {e}")))?;

    let mut reader = bin_resp.into_reader().take(MAX_BINARY_BYTES + 1);
    let mut out_file = File::create(&part_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    let mut total: u64 = 0;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_BINARY_BYTES {
            drop(out_file);
            let _ = fs::remove_file(&part_path);
            return Err(CoreError::Update(
                "Downloaded update exceeded safety size limit (64 MB).".into(),
            ));
        }
        hasher.update(&buf[..n]);
        out_file.write_all(&buf[..n])?;
    }
    out_file.flush()?;
    drop(out_file);

    // 3. Verify SHA-256 strictly (fail-closed)
    let actual_hash = format!("{:x}", hasher.finalize());
    if actual_hash != expected_hash {
        let _ = fs::remove_file(&part_path);
        return Err(CoreError::Update(format!(
            "SHA-256 integrity check failed (expected {}..., got {}...). Update aborted.",
            &expected_hash[..12],
            &actual_hash[..12]
        )));
    }

    // 4. Stage onto same volume next to current executable for atomic swap
    let cur_exe = std::env::current_exe()?;
    let new_same_vol = cur_exe.with_extension("exe.new");
    let old_backup = cur_exe.with_extension("exe.old");
    let _ = fs::remove_file(&new_same_vol);
    let _ = fs::remove_file(&old_backup);

    if let Err(e) = fs::copy(&part_path, &new_same_vol) {
        let _ = fs::remove_file(&part_path);
        return Err(CoreError::Update(format!(
            "Cannot write update to application folder (check folder permissions): {e}"
        )));
    }
    let _ = fs::remove_file(&part_path);

    // NTFS allows renaming a running executable, then moving the verified replacement in place.
    if let Err(e) = fs::rename(&cur_exe, &old_backup) {
        let _ = fs::remove_file(&new_same_vol);
        return Err(CoreError::Update(format!(
            "Could not prepare running executable for swap: {e}"
        )));
    }

    if let Err(e) = fs::rename(&new_same_vol, &cur_exe) {
        // Automatic rollback
        let _ = fs::rename(&old_backup, &cur_exe);
        let _ = fs::remove_file(&new_same_vol);
        return Err(CoreError::Update(format!(
            "Failed to finalize update swap (rolled back safely): {e}"
        )));
    }

    // 5. Launch updated binary cleanly
    Command::new(&cur_exe)
        .spawn()
        .map_err(|e| CoreError::Update(format!("Updated binary failed to relaunch: {e}")))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_compares_semver() {
        assert_eq!(parse_semver("v0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_semver("1.2.3-beta.1"), Some((1, 2, 3)));
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
    }

    #[test]
    fn validates_trusted_github_hosts_only() {
        assert!(validate_trusted_github_url(
            "https://github.com/legit-lab/ThisUninstaller/releases/download/v0.2.0/ThisUninstaller.exe"
        ));
        assert!(validate_trusted_github_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        ));
        assert!(!validate_trusted_github_url(
            "http://github.com/legit-lab/ThisUninstaller/releases"
        ));
        assert!(!validate_trusted_github_url(
            "https://github.com.evil.example/ThisUninstaller.exe"
        ));
        assert!(!validate_trusted_github_url(
            "https://github.com@evil.example/ThisUninstaller.exe"
        ));
    }

    #[test]
    fn parses_sha256sums_correctly() {
        let sample = "\
8a0177692173b0110831d187c4daa58af1629a5d39ced5aba41dbe3bbbe892e4  ThisUninstaller.exe
d63d8a1b6a87d8c67519b30c9d4c65c25a03f8103545c40c59ebdca6b98fc3a8  ThisUninstaller-v0.2.0-windows-x64-portable.zip
";
        assert_eq!(
            parse_sha256sums_for_file(sample, "ThisUninstaller.exe").as_deref(),
            Some("8a0177692173b0110831d187c4daa58af1629a5d39ced5aba41dbe3bbbe892e4")
        );
        assert!(parse_sha256sums_for_file("notahash ThisUninstaller.exe", "ThisUninstaller.exe").is_none());
    }
}
