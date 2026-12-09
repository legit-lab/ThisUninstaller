use crate::inventory::location::{extract_executable_path, normalize_app_token, similarity};
use crate::inventory::shortcut::{collect_shortcut_paths, resolve_shortcut};
use crate::model::{AppEntry, AppSource, IconRgba};
use crate::shell::to_wide;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::UI::Shell::{
    ExtractIconExW, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

/// Multi-stage icon resolver modeled on `CFindIconJob::FindIcon` & `MetroAppIcon::findLogoFile`:
/// 1. UWP/Store PNG logo (resolves `.scale-*` / `.targetsize-*` asset variants)
/// 2. `DisplayIcon` (`path,index` or direct `.ico`/`.png`)
/// 3. Executable extracted from `UninstallString`
/// 4. The Windows Installer product icon
/// 5. First non-uninstaller `.exe` inside `InstallLocation`
/// 6. Matching Start Menu `.lnk` shortcut target/icon via `IShellLinkW`
pub fn extract_app_icon(app: &AppEntry) -> Option<IconRgba> {
    if app.source == AppSource::StoreUwp {
        if let Some(logo) = resolve_uwp_logo_path(app) {
            if let Some(rgba) = decode_image_icon(&logo) {
                return Some(rgba);
            }
        }
    }

    if let Some(spec) = &app.display_icon {
        if let Some(icon) = extract_from_icon_spec(spec) {
            return Some(icon);
        }
    }

    if let Some(uninstall) = &app.uninstall_string {
        if let Some(exe) = extract_executable_path(uninstall) {
            let lower = exe.to_string_lossy().to_ascii_lowercase();
            if !lower.contains("msiexec") && !lower.contains("rundll32") {
                if let Some(icon) = extract_from_file(&exe, 0) {
                    return Some(icon);
                }
            }
        }
    }

    if let Some(icon) = app.msi_product_code.as_deref().and_then(extract_msi_icon) {
        return Some(icon);
    }

    if let Some(loc) = &app.install_location {
        if let Some(exe) = pick_main_executable(loc) {
            if let Some(icon) = extract_from_file(&exe, 0) {
                return Some(icon);
            }
        }
    }

    if app.source != AppSource::StoreUwp {
        if let Some(icon) = extract_from_start_menu_shortcut(app) {
            return Some(icon);
        }
    }

    None
}

fn extract_msi_icon(product_code: &str) -> Option<IconRgba> {
    use windows::Win32::System::ApplicationInstallationAndServicing::INSTALLPROPERTY_PRODUCTICON;

    let path = crate::inventory::registry::msi_product_property(product_code, INSTALLPROPERTY_PRODUCTICON)?;
    extract_from_icon_spec(&path)
}

/// Resolves UWP package PNG logos including MRT scale/targetsize qualifiers
/// (e.g. `Square44x44Logo.targetsize-24_altform-unplated.png`, `.scale-100.png`).
fn resolve_uwp_logo_path(app: &AppEntry) -> Option<PathBuf> {
    if let Some(raw) = app.display_icon.as_deref() {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Some(p);
        }
        if let Some(found) = find_qualified_png(&p) {
            return Some(found);
        }
    }

    let loc = app.install_location.as_deref()?;
    let assets_dir = loc.join("Assets");
    let search_dirs = [assets_dir.as_path(), loc];

    for dir in search_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut candidates: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
            })
            .collect();

        // Prefer 44x44 / AppList / StoreLogo / small icon variants.
        candidates.sort_by_key(|p| {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if name.contains("44x44") && name.contains("unplated") {
                0
            } else if name.contains("44x44") || name.contains("applist") {
                1
            } else if name.contains("storelogo") || name.contains("logo") {
                2
            } else {
                3
            }
        });

        if let Some(best) = candidates.into_iter().next() {
            return Some(best);
        }
    }

    None
}

fn find_qualified_png(base: &Path) -> Option<PathBuf> {
    let parent = base.parent()?;
    let stem = base.file_stem()?.to_str()?;
    let ext = base.extension().and_then(|e| e.to_str()).unwrap_or("png");

    let qualifiers = [
        "targetsize-24_altform-unplated",
        "targetsize-32_altform-unplated",
        "targetsize-48_altform-unplated",
        "targetsize-24",
        "targetsize-32",
        "scale-100",
        "scale-125",
        "scale-150",
        "scale-200",
    ];
    for q in qualifiers {
        let candidate = parent.join(format!("{stem}.{q}.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    // Fallback: any file in parent starting with `<stem>.` and ending in `.png`.
    let prefix = format!("{}.", stem.to_ascii_lowercase());
    let entries = std::fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if name.starts_with(&prefix) && name.ends_with(".png") {
            return Some(path);
        }
    }
    None
}

fn decode_image_icon(path: &Path) -> Option<IconRgba> {
    let img = image::open(path).ok()?;
    let resized = img.resize_exact(24, 24, image::imageops::FilterType::Triangle);
    let rgba = resized.to_rgba8();
    Some(IconRgba {
        width: rgba.width(),
        height: rgba.height(),
        pixels: rgba.into_raw(),
    })
}

fn extract_from_icon_spec(spec: &str) -> Option<IconRgba> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (path_part, index) = match trimmed.rsplit_once(',') {
        Some((p, idx)) => {
            if let Ok(parsed) = idx.trim().parse::<i32>() {
                (p.trim().trim_matches('"'), parsed)
            } else {
                (trimmed.trim_matches('"'), 0)
            }
        }
        None => (trimmed.trim_matches('"'), 0),
    };

    let path = PathBuf::from(path_part);
    if !path.exists() {
        return None;
    }

    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        return decode_image_icon(&path);
    }

    extract_from_file(&path, index)
}

fn extract_from_start_menu_shortcut(app: &AppEntry) -> Option<IconRgba> {
    let app_tok = normalize_app_token(&app.display_name);
    if app_tok.len() < 4 {
        return None;
    }
    for lnk in collect_shortcut_paths() {
        let Some(stem) = lnk.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if similarity(&app_tok, &normalize_app_token(stem)) < 0.88 {
            continue;
        }
        if let Some(info) = resolve_shortcut(&lnk) {
            if let Some(icon_p) = info.icon_path.filter(|p| p.exists()) {
                if let Some(icon) = extract_from_file(&icon_p, info.icon_index) {
                    return Some(icon);
                }
            }
            if let Some(target) = info.target_path.filter(|p| p.exists()) {
                if let Some(icon) = extract_from_file(&target, 0) {
                    return Some(icon);
                }
            }
        }
    }
    None
}

fn pick_main_executable(dir: &Path) -> Option<PathBuf> {
    if let Some(exe) = pick_exe_in_dir(dir) {
        return Some(exe);
    }

    // Descend one level into Electron/Squirrel (`app-*`) or `bin` subdirectories
    // (e.g. Discord\app-1.0.9270\Discord.exe).
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .is_some_and(|n| {
                        n.starts_with("app-") || n == "bin" || n == "bin64" || n == "application"
                    })
        })
        .collect();
    // Pick newest `app-*` version first.
    subdirs.sort();
    subdirs.reverse();

    for sub in subdirs {
        if let Some(exe) = pick_exe_in_dir(&sub) {
            return Some(exe);
        }
    }
    None
}

fn pick_exe_in_dir(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut fallback: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_exe = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        if !is_exe {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if name.contains("unins")
            || name.contains("crash")
            || name.contains("update")
            || name.contains("squirrel")
            || name.contains("helper")
        {
            if fallback.is_none() {
                fallback = Some(path);
            }
            continue;
        }
        return Some(path);
    }
    fallback
}

fn extract_from_file(path: &Path, index: i32) -> Option<IconRgba> {
    let path_w = to_wide(path);

    let mut small = HICON::default();
    let count =
        unsafe { ExtractIconExW(PCWSTR(path_w.as_ptr()), index, None, Some(&mut small), 1) };
    if count > 0 && !small.is_invalid() {
        let rgba = hicon_to_rgba(small);
        unsafe {
            let _ = DestroyIcon(small);
        }
        if rgba.is_some() {
            return rgba;
        }
    }

    let mut shfi = SHFILEINFOW::default();
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(path_w.as_ptr()),
            Default::default(),
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_SMALLICON,
        )
    };
    let icon = shfi.hIcon;
    if res != 0 && !icon.is_invalid() {
        let rgba = hicon_to_rgba(icon);
        unsafe {
            let _ = DestroyIcon(icon);
        }
        return rgba;
    }

    None
}

fn hicon_to_rgba(hicon: HICON) -> Option<IconRgba> {
    unsafe {
        let mut info = ICONINFO::default();
        if GetIconInfo(hicon, &mut info).is_err() {
            return None;
        }

        let result = (|| {
            let hbm = if !info.hbmColor.is_invalid() {
                info.hbmColor
            } else {
                info.hbmMask
            };
            if hbm.is_invalid() {
                return None;
            }

            let mut bm = BITMAP::default();
            if GetObjectW(
                hbm,
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            ) == 0
            {
                return None;
            }

            let width = bm.bmWidth.max(1) as u32;
            let height = bm.bmHeight.max(1) as u32;
            if width > 256 || height > 256 {
                return None;
            }

            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                return None;
            }

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bgra = vec![0u8; (width * height * 4) as usize];
            let lines = GetDIBits(
                hdc,
                hbm,
                0,
                height,
                Some(bgra.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(hdc);
            if lines == 0 {
                return None;
            }

            let any_alpha = bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
            for px in bgra.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
                if !any_alpha {
                    px[3] = 255;
                }
            }

            Some(IconRgba {
                width,
                height,
                pixels: bgra,
            })
        })();

        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask);
        }
        result
    }
}
