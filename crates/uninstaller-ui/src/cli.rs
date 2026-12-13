use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use uninstaller_core::{
    export_html, format_bytes, inventory, resolve_target, scan_leftovers, DeterministicAdjudicator,
};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};

/// Inspects command-line arguments. Returns `Some(exit_code)` if invoked in CLI mode,
/// or `None` to launch the normal desktop GUI.
pub fn try_run_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || (args.len() == 1 && args[0].eq_ignore_ascii_case("/store_apps")) {
        return None;
    }

    // Attach to parent PowerShell / CMD console when compiled as a GUI subsystem binary.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }

    let as_json = args.iter().any(|a| a == "--json");
    let include_store = args.iter().any(|a| a == "--store");
    let include_system = args.iter().any(|a| a == "--system");

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Some(0);
    }

    if args.iter().any(|a| a == "--list") {
        return Some(cmd_list(include_store, include_system, as_json));
    }

    if let Some(pos) = args.iter().position(|a| a == "--scan") {
        let Some(query) = args.get(pos + 1) else {
            eprintln!("error: --scan requires a program name query");
            return Some(1);
        };
        return Some(cmd_scan(query, include_store, include_system, as_json));
    }

    if let Some(pos) = args.iter().position(|a| a == "--scan-path") {
        let Some(target) = args.get(pos + 1) else {
            eprintln!("error: --scan-path requires a file, shortcut, or folder path");
            return Some(1);
        };
        return Some(cmd_scan_path(PathBuf::from(target), as_json));
    }

    if let Some(pos) = args.iter().position(|a| a == "--export") {
        let Some(path) = args.get(pos + 1) else {
            eprintln!("error: --export requires an output HTML path");
            return Some(1);
        };
        return Some(cmd_export(
            PathBuf::from(path),
            include_store,
            include_system,
        ));
    }

    eprintln!("Unknown arguments: {}", args.join(" "));
    print_help();
    Some(1)
}

fn print_help() {
    println!("ThisUninstaller — fast native Windows uninstaller (GUI + CLI)");
    println!();
    println!("USAGE:");
    println!("  ThisUninstaller.exe                           Launch GUI");
    println!("  ThisUninstaller.exe --list [--store] [--system] [--json]");
    println!("  ThisUninstaller.exe --scan <name> [--store] [--json]");
    println!("  ThisUninstaller.exe --scan-path <exe|lnk|dir> [--json]");
    println!("  ThisUninstaller.exe --export <out.html> [--store]");
}

fn cmd_list(store: bool, include_system: bool, as_json: bool) -> i32 {
    let apps = if store {
        inventory::load_store_inventory(include_system)
    } else {
        inventory::load_desktop_inventory(include_system)
    };
    let Ok(apps) = apps else {
        eprintln!("Failed to load inventory");
        return 1;
    };

    if as_json {
        match serde_json::to_string_pretty(&apps) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("Serialization error: {e}");
                return 1;
            }
        }
        return 0;
    }

    println!(
        "{:<42} {:<24} {:<14} {:<6} {:>10}",
        "NAME", "PUBLISHER", "VERSION", "TYPE", "SIZE"
    );
    println!("{}", "-".repeat(100));
    for app in &apps {
        let size = app
            .size_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "-".into());
        println!(
            "{:<42} {:<24} {:<14} {:<6} {:>10}",
            clip(&app.display_name, 41),
            clip(app.publisher.as_deref().unwrap_or(""), 23),
            clip(app.version.as_deref().unwrap_or(""), 13),
            app.display_type_label(),
            size
        );
    }
    println!("\nTotal: {} program(s)", apps.len());
    0
}

fn cmd_scan(query: &str, store: bool, include_system: bool, as_json: bool) -> i32 {
    let apps = if store {
        inventory::load_store_inventory(include_system)
    } else {
        inventory::load_desktop_inventory(include_system)
    };
    let Ok(apps) = apps else {
        eprintln!("Failed to load inventory");
        return 1;
    };

    let q = query.to_lowercase();
    let Some(app) = apps
        .iter()
        .find(|a| a.display_name.to_lowercase() == q)
        .or_else(|| apps.iter().find(|a| a.package_apps.iter().any(|n| n.to_lowercase() == q)))
        .or_else(|| apps.iter().find(|a| a.matches_name(&q)))
    else {
        eprintln!("No installed program matched '{query}'");
        return 1;
    };

    print_scan(app, as_json)
}

fn print_scan(app: &uninstaller_core::AppEntry, as_json: bool) -> i32 {
    let cancel = AtomicBool::new(false);
    let items = match scan_leftovers(app, Some(&DeterministicAdjudicator), &cancel, |_| {}) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("Scan failed: {e}");
            return 1;
        }
    };

    if as_json {
        let payload = serde_json::json!({
            "app": app.display_name,
            "source": app.display_type_label(),
            "install_location": app.install_location,
            "leftovers": items,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
        return 0;
    }

    println!(
        "Leftover preview for '{}' ({} item(s)):",
        app.display_name,
        items.len()
    );
    for item in &items {
        println!(
            "  [{:<9}] [{:<8}] {}",
            item.risk.label(),
            item.kind.label(),
            item.display_path
        );
    }
    0
}

fn cmd_scan_path(path: PathBuf, as_json: bool) -> i32 {
    match resolve_target(&path) {
        Ok(app) => print_scan(&app, as_json),
        Err(e) => {
            eprintln!("Target error: {e}");
            1
        }
    }
}

fn cmd_export(dest: PathBuf, store: bool, include_system: bool) -> i32 {
    let apps = if store {
        inventory::load_store_inventory(include_system)
    } else {
        inventory::load_desktop_inventory(include_system)
    };
    let Ok(apps) = apps else {
        eprintln!("Failed to load inventory");
        return 1;
    };
    if let Err(e) = export_html(&apps, &dest) {
        eprintln!("Export failed: {e}");
        return 1;
    }
    println!("Exported {} program(s) to {}", apps.len(), dest.display());
    0
}

fn clip(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        format!(
            "{}…",
            chars[..max.saturating_sub(1)].iter().collect::<String>()
        )
    }
}
