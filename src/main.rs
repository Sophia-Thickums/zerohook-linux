//! zerohook-linux - see and stop overlay hooks on Linux.
//!
//! ZeroHook (GS-ZeroHook/ZeroHook, GPL-3.0) does this on Windows by changing file permissions on
//! overlay DLLs and disabling Vulkan layers in the registry. None of that machinery exists here.
//! On Linux the same two hooks are:
//!
//!   * **Vulkan layers** - JSON manifests in <prefix>/share/vulkan/{implicit,explicit}_layer.d/.
//!     Steam ships `steamoverlay_x86_64.json` with `enable_environment` set, so the loader pulls
//!     `steamoverlayvulkanlayer.so` into every game whether or not the overlay is switched on.
//!   * **LD_PRELOAD** - `gameoverlayrenderer.so` is preloaded into the game process by Steam.
//!
//! The layer's OWN disable switch does not work: setting `DISABLE_VK_LAYER_VALVE_steam_overlay_1=1`
//! leaves the layer listed in `vulkaninfo`. Only `VK_LOADER_LAYERS_DISABLE` removes it, which is
//! what this tool emits. Nothing is deleted, moved or edited - the change is an environment variable
//! in a launch command, so removing the command removes the change.
//!
//!   zerohook-linux list                 what layers exist, and which are overlay hooks
//!   zerohook-linux watch <pid>          what is actually loaded inside a running process
//!   zerohook-linux env                  the export / Steam launch line that disables them

use std::env;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

// ------------------------------------------------------------------ tiny json reader

fn jstr(doc: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let at = doc.find(&pat)? + pat.len();
    let rest = doc[at..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let body = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut esc = false;
    for c in body.chars() {
        if esc {
            out.push(match c { 'n' => '\n', 't' => '\t', '"' => '"', '\\' => '\\', o => o });
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == '"' {
            return Some(out);
        } else {
            out.push(c);
        }
    }
    None
}

// ------------------------------------------------------------------ layers

#[derive(Debug, Clone)]
struct Layer {
    name: String,
    library: String,
    manifest: PathBuf,
    implicit: bool,
    hook: Option<&'static str>,
}

/// Everything this tool knows how to name.
///
/// The third field is the one that matters: `true` means it is an OVERLAY - something that draws
/// into your frame - and it is disabled by default. `false` means it is a FUNCTIONAL layer that
/// looks like a hook but is load-bearing. Mesa's device_select chooses which GPU renders, and
/// gamescope's WSI layer is how a gamescope session presents at all. Disabling either would break
/// the machine, so they are named (you can see them) but never disabled unless you ask with --all.
const KHOWN: &[(&str, &str, bool)] = &[
    ("steam_overlay", "Steam overlay", true),
    ("fossilize", "Steam Fossilize (shader recording - functional, keep)", false),
    ("mangohud", "MangoHud", true),
    ("discord", "Discord overlay", true),
    ("obs", "OBS / capture", true),
    ("rtss", "RivaTuner", true),
    ("vkbasalt", "vkBasalt", true),
    ("vr_overlay", "VR overlay", true),
    ("lsfg", "Lossless Scaling frame gen", true),
    ("nr_layer", "neural rendering layer", true),
    ("gamescope_wsi", "gamescope WSI (functional - keep)", false),
    ("device_select", "Mesa device select (functional - keep)", false),
];

fn known(name: &str) -> Option<(&'static str, bool)> {
    let n = name.to_ascii_lowercase();
    for (needle, label, overlay) in KHOWN {
        if n.contains(needle) {
            return Some((label, *overlay));
        }
    }
    None
}

/// The label to print, if this layer is something we recognise at all.
fn classify(name: &str) -> Option<&'static str> {
    known(name).map(|(l, _)| l)
}

/// True only for layers that draw into the frame and are safe to disable.
fn is_overlay(name: &str) -> bool {
    matches!(known(name), Some((_, true)))
}

fn layer_dirs() -> Vec<(PathBuf, bool)> {
    let mut v = Vec::new();
    for prefix in ["/usr/share", "/usr/local/share", "/etc"] {
        v.push((Path::new(prefix).join("vulkan/implicit_layer.d"), true));
        v.push((Path::new(prefix).join("vulkan/explicit_layer.d"), false));
    }
    if let Some(home) = env::var_os("HOME") {
        let h = PathBuf::from(home);
        v.push((h.join(".local/share/vulkan/implicit_layer.d"), true));
        v.push((h.join(".local/share/vulkan/explicit_layer.d"), false));
    }
    v
}

fn find_layers() -> Vec<Layer> {
    let mut out = Vec::new();
    for (dir, implicit) in layer_dirs() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Ok(txt) = fs::read_to_string(&p) else { continue };
            let Some(name) = jstr(&txt, "name") else { continue };
            let library = jstr(&txt, "library_path").unwrap_or_else(|| "(unknown)".into());
            let hook = classify(&name).or_else(|| classify(&library));
            out.push(Layer { name, library, manifest: p, implicit, hook });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name && a.manifest == b.manifest);
    out
}

// ------------------------------------------------------------------ running process

fn read_maps(pid: &str) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(s) = fs::read_to_string(format!("/proc/{pid}/maps")) {
        for line in s.lines() {
            if let Some(path) = line.split_whitespace().nth(5) {
                if path.ends_with(".so") || path.contains(".so.") {
                    let base = path.rsplit('/').next().unwrap_or(path).to_string();
                    if !names.contains(&base) {
                        names.push(base);
                    }
                }
            }
        }
    }
    names
}

fn read_env(pid: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(bytes) = fs::read(format!("/proc/{pid}/environ")) {
        let s = String::from_utf8_lossy(&bytes);
        for kv in s.split('\0') {
            if let Some((k, v)) = kv.split_once('=') {
                out.push((k.to_string(), v.to_string()));
            }
        }
    }
    out
}

// ------------------------------------------------------------------ commands

fn cmd_list() {
    let layers = find_layers();
    if layers.is_empty() {
        println!("no Vulkan layer manifests found");
        return;
    }
    println!("{:<44} {:<8} {:<26} {}", "LAYER", "KIND", "HOOK", "MANIFEST");
    for l in &layers {
        println!(
            "{:<44} {:<8} {:<26} {}",
            l.name,
            if l.implicit { "implicit" } else { "explicit" },
            l.hook.unwrap_or("-"),
            l.manifest.display()
        );
        // An unclassified layer is the one a reader most needs help with: show the library it loads,
        // because the manifest name and the .so name often disagree and the .so is what you grep for.
        if l.hook.is_none() {
            println!("{:44} {:8} library: {}", "", "", l.library);
        }
    }
    let overlays = layers.iter().filter(|l| is_overlay(&l.name)).count();
    let functional = layers
        .iter()
        .filter(|l| l.hook.is_some() && !is_overlay(&l.name))
        .count();
    println!();
    // Count overlays and functional layers separately: "8 of 9 are overlays" overstates, because the
    // functional ones are named so they can be seen, not so they can be disabled.
    println!(
        "{overlays} overlay layer(s) would be disabled; {functional} functional layer(s) are named and kept."
    );
    if overlays > 0 {
        println!("Disable them with `zerohook-linux env`, or launch through `zerohook-linux run -- %command%`.");
    }
}

fn cmd_watch(pid: &str) {
    let maps = read_maps(pid);
    let envs = read_env(pid);
    if maps.is_empty() && envs.is_empty() {
        eprintln!("cannot read /proc/{pid} - wrong pid, or not permitted");
        std::process::exit(1);
    }
    println!("process {pid}");

    let preload = envs.iter().find(|(k, _)| k == "LD_PRELOAD").map(|(_, v)| v.clone()).unwrap_or_default();
    let disabled = envs
        .iter()
        .find(|(k, _)| k == "VK_LOADER_LAYERS_DISABLE")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();

    println!("\nVULKAN LAYERS");
    let loaded: Vec<&String> = maps.iter().filter(|m| m.contains("layer") || m.contains("overlay")).collect();
    if loaded.is_empty() {
        println!("  no layer libraries mapped");
    }
    for m in &loaded {
        let hook = classify(m);
        println!("  {:<48} {}", m, hook.map(|h| format!("<- {h}")).unwrap_or_default());
    }

    println!("\nLD_PRELOAD");
    if preload.is_empty() {
        println!("  (unset)");
    } else {
        for part in preload.split([':', ' ']).filter(|s| !s.is_empty()) {
            let base = part.rsplit('/').next().unwrap_or(part);
            let note = if base.contains("gameoverlayrenderer") { "  <- Steam overlay" } else { "" };
            println!("  {base}{note}");
        }
    }

    println!("\nDISABLE SWITCHES");
    println!("  VK_LOADER_LAYERS_DISABLE = {}", if disabled.is_empty() { "(unset)" } else { &disabled });

    let overlay_loaded = loaded.iter().any(|m| classify(m).is_some())
        || preload.contains("gameoverlayrenderer");
    println!();
    if overlay_loaded {
        println!("VERDICT: overlay hooks ARE inside this process.");
        if disabled.is_empty() {
            println!("         VK_LOADER_LAYERS_DISABLE is not set, so the layer cannot have been filtered.");
        }
    } else {
        println!("VERDICT: no overlay hook libraries found in this process.");
    }
}

fn cmd_env(all: bool) {
    let layers = find_layers();
    let names = disabled_names(&layers, all);
    if names.is_empty() {
        println!("# no layers matched");
        return;
    }
    let list = names.join(",");
    println!("# Export these, or paste the last line into Steam > Properties > Launch Options.");
    println!("export VK_LOADER_LAYERS_DISABLE={list}");
    println!("export LD_PRELOAD=$(printf '%s' \"$LD_PRELOAD\" | tr ':' '\\n' | grep -v gameoverlayrenderer | paste -sd:)");
    println!();
    println!("%command%");
}

/// The layers `env` and `run` disable: overlays only by default, every recognised hook with `--all`.
fn disabled_names(layers: &[Layer], all: bool) -> Vec<String> {
    layers
        .iter()
        .filter(|l| if all { l.hook.is_some() } else { is_overlay(&l.name) })
        .map(|l| l.name.clone())
        .collect()
}

/// True for an `LD_PRELOAD` entry that is Steam's overlay renderer.
fn is_overlay_preload(entry: &str) -> bool {
    let base = entry.rsplit('/').next().unwrap_or(entry);
    base.contains("gameoverlayrenderer")
}

/// `LD_PRELOAD` with the overlay renderer removed and empty entries dropped.
///
/// Steam sets `gameoverlayrenderer.so` in the game's preload list, and nothing the user does in the
/// Steam UI removes it - it is in the environment before the game starts. Filtering it here is the
/// only place it can be filtered without editing Steam's files.
fn strip_overlay_preload(preload: &str) -> String {
    preload
        .split(':')
        .filter(|p| !p.is_empty() && !is_overlay_preload(p))
        .collect::<Vec<_>>()
        .join(":")
}

/// Append our list to any `VK_LOADER_LAYERS_DISABLE` already in the environment, without duplicates.
fn merge_disable(existing: Option<&str>, ours: &str) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for part in existing.unwrap_or("").split(',').chain(ours.split(',')) {
        let p = part.trim();
        if !p.is_empty() && !seen.contains(&p) {
            seen.push(p);
        }
    }
    seen.join(",")
}

fn cmd_run(args: &[String]) -> ! {
    let mut all = false;
    let mut dry = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--all" => {
                all = true;
                i += 1;
            }
            "--dry-run" => {
                dry = true;
                i += 1;
            }
            "--" => {
                i += 1;
                break;
            }
            other if other.starts_with('-') => {
                eprintln!("run: unknown option {other}");
                std::process::exit(2);
            }
            _ => break,
        }
    }
    let cmd = &args[i..];
    if cmd.is_empty() {
        eprintln!("run: needs a command after `--`, e.g. zerohook-linux run -- %command%");
        std::process::exit(2);
    }

    let layers = find_layers();
    let names = disabled_names(&layers, all);
    let disable = merge_disable(env::var("VK_LOADER_LAYERS_DISABLE").ok().as_deref(), &names.join(","));
    let preload = env::var("LD_PRELOAD").unwrap_or_default();
    let new_preload = strip_overlay_preload(&preload);

    if dry {
        println!("# zerohook-linux run --dry-run");
        println!("VK_LOADER_LAYERS_DISABLE={disable}");
        println!("LD_PRELOAD={new_preload}");
        println!("command: {}", cmd.join(" "));
        std::process::exit(0);
    }

    let mut c = Command::new(&cmd[0]);
    c.args(&cmd[1..]);
    if !disable.is_empty() {
        c.env("VK_LOADER_LAYERS_DISABLE", &disable);
    }
    if new_preload.is_empty() {
        // Leaving an empty LD_PRELOAD set is not the same as unsetting it: an empty string still
        // counts as "set" to some loaders and to anything that tests for presence.
        c.env_remove("LD_PRELOAD");
    } else {
        c.env("LD_PRELOAD", &new_preload);
    }
    // exec, not spawn: the wrapper is replaced by the game, so the process tree, signals, exit code
    // and Steam's process watch all behave exactly as if the game had been launched directly.
    let err = c.exec();
    eprintln!("run: failed to start {}: {err}", cmd[0]);
    std::process::exit(127);
}

fn usage() {
    eprintln!(
        "zerohook-linux - see and stop overlay hooks on Linux\n\n\
         \x20 list                 what Vulkan layers exist, and which are overlay hooks\n\
         \x20 watch <pid>          what is loaded inside a running process\n\
         \x20 env [--all]          the environment / Steam launch line that disables the hooks\n\
         \x20 run [--all] [--dry-run] -- <command...>\n\
         \x20                      launch a game with the hooks already stripped\n"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("list") => cmd_list(),
        Some("watch") => match args.get(1) {
            Some(pid) => cmd_watch(pid),
            None => {
                eprintln!("watch needs a pid");
                std::process::exit(2);
            }
        },
        Some("env") => cmd_env(args.iter().any(|a| a == "--all")),
        Some("run") => cmd_run(&args[1..]),
        _ => usage(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(name: &str) -> Layer {
        Layer {
            name: name.to_string(),
            library: String::new(),
            manifest: PathBuf::from("/dev/null"),
            implicit: true,
            hook: classify(name),
        }
    }

    #[test]
    fn overlay_preload_entries_are_removed() {
        assert_eq!(
            strip_overlay_preload("/home/x/.steam/ubuntu12_32/gameoverlayrenderer.so:/usr/lib/libfoo.so"),
            "/usr/lib/libfoo.so"
        );
    }

    #[test]
    fn empty_and_separator_only_preload_becomes_empty() {
        assert_eq!(strip_overlay_preload(""), "");
        assert_eq!(strip_overlay_preload("::"), "");
        assert_eq!(strip_overlay_preload("gameoverlayrenderer.so:"), "");
    }

    #[test]
    fn unrelated_preload_is_untouched() {
        let keep = "/usr/lib/libgamemode.so:/usr/lib/libMangoHud.so";
        assert_eq!(strip_overlay_preload(keep), keep);
    }

    #[test]
    fn functional_layers_are_never_disabled_by_default() {
        let layers = vec![
            layer("VK_LAYER_MESA_device_select"),
            layer("VK_LAYER_VALVE_steam_overlay_64"),
            layer("VK_LAYER_VALVE_steam_fossilize_64"),
        ];
        let default = disabled_names(&layers, false);
        assert!(default.iter().any(|n| n.contains("steam_overlay")));
        assert!(!default.iter().any(|n| n.contains("device_select")));
        // Fossilize records shaders; it draws nothing, so it is not an overlay and must survive by
        // default. Disabling it silently changes performance behaviour in the name of removing an
        // overlay, which is the one thing this tool must not do.
        assert!(!default.iter().any(|n| n.contains("fossilize")));
        let all = disabled_names(&layers, true);
        assert!(all.iter().any(|n| n.contains("device_select")), "--all is the escape hatch, and it must work");
    }

    #[test]
    fn disable_list_merges_without_duplicates() {
        assert_eq!(merge_disable(None, "a,b"), "a,b");
        assert_eq!(merge_disable(Some("a"), "a,b"), "a,b");
        assert_eq!(merge_disable(Some("x,y"), "y,z"), "x,y,z");
        assert_eq!(merge_disable(Some(""), ""), "");
    }
}