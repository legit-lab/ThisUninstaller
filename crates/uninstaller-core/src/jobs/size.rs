use crate::shell::to_wide;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows::Win32::Storage::FileSystem::{
    FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FIND_FIRST_EX_LARGE_FETCH,
    WIN32_FIND_DATAW,
};

/// Maximum directory recursion depth to guard against pathological trees.
const MAX_DEPTH: usize = 32;

/// Fast recursive directory size calculator modeled on `CFindSizeJob::CalculateSize`
/// (`FUN_00478360`), upgraded with `FindFirstFileExW(FindExInfoBasic, LARGE_FETCH)`.
///
/// Skips `FILE_ATTRIBUTE_REPARSE_POINT` (junctions/symlinks) to prevent cycles and
/// double counting, and polls `cancel` inside every directory loop.
pub fn calculate_dir_size(root: &Path, cancel: &AtomicBool) -> Option<u64> {
    if !root.is_dir() {
        return None;
    }
    let mut total = 0u64;
    if walk_dir_size(root, 0, cancel, &mut total) {
        Some(total)
    } else {
        None
    }
}

fn walk_dir_size(dir: &Path, depth: usize, cancel: &AtomicBool, total: &mut u64) -> bool {
    if depth > MAX_DEPTH || cancel.load(Ordering::Relaxed) {
        return false;
    }

    let mut pattern = dir.as_os_str().to_os_string();
    if !dir.to_string_lossy().ends_with('\\') {
        pattern.push("\\");
    }
    pattern.push("*");

    let pattern_w = to_wide(&pattern);
    let mut data = WIN32_FIND_DATAW::default();

    let handle = unsafe {
        FindFirstFileExW(
            PCWSTR(pattern_w.as_ptr()),
            FindExInfoBasic,
            (&mut data as *mut WIN32_FIND_DATAW).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };

    let Ok(handle) = handle else {
        return true; // Skip inaccessible directories without aborting total.
    };
    if handle == INVALID_HANDLE_VALUE {
        return true;
    }

    let mut ok = true;
    loop {
        if cancel.load(Ordering::Relaxed) {
            ok = false;
            break;
        }

        let name_len = data
            .cFileName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(data.cFileName.len());
        let name_slice = &data.cFileName[..name_len];

        let is_dot = name_slice == [b'.' as u16]
            || name_slice == [b'.' as u16, b'.' as u16];

        if !is_dot {
            let attrs = data.dwFileAttributes;
            let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
            let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;

            if !is_dir {
                let file_size = (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow);
                *total = total.saturating_add(file_size);
            } else if !is_reparse {
                let child_name = String::from_utf16_lossy(name_slice);
                let child_path = dir.join(child_name);
                if !walk_dir_size(&child_path, depth + 1, cancel, total) {
                    ok = false;
                    break;
                }
            }
        }

        if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
            break;
        }
    }

    unsafe {
        let _ = FindClose(handle);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn sums_files_in_nested_directories() {
        let dir = std::env::temp_dir().join(format!("thisuninstaller_size_test_{}", std::process::id()));
        let sub = dir.join("nested");
        fs::create_dir_all(&sub).unwrap();
        fs::write(dir.join("a.bin"), vec![0u8; 1234]).unwrap();
        fs::write(sub.join("b.bin"), vec![0u8; 5678]).unwrap();

        let cancel = AtomicBool::new(false);
        let size = calculate_dir_size(&dir, &cancel).unwrap();
        assert_eq!(size, 1234 + 5678);

        let _ = fs::remove_dir_all(&dir);
    }
}
