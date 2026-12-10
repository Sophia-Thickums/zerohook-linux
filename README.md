# zerohook-linux

**See and stop overlay hooks on Linux.** The Linux sibling of [ZeroHook](https://github.com/GS-ZeroHook/ZeroHook), which does this on Windows.

ZeroHook blocks overlay DLLs with a Deny permission and disables Vulkan layers in the registry. None of that machinery exists on Linux. The same two hooks are here:

| hook | Windows | Linux |
|---|---|---|
| overlay library injected into the game | `GameOverlayRenderer64.dll` in the process | `gameoverlayrenderer.so` in `LD_PRELOAD` |
| overlay in the Vulkan call chain | implicit layer disabled in the registry | `VK_LOADER_LAYERS_DISABLE` |

## The thing this exists to say

**Turning the overlay off in Steam does not stop it loading.** Steam still sets `ENABLE_VK_LAYER_VALVE_steam_overlay_1=1` in the game's environment, and the loader still pulls `steamoverlayvulkanlayer.so` into the process, where it sits in the path of every `vkQueuePresentKHR`. It is never drawn and it is never removed.

And **the layer's own disable switch does not work either.** Setting `DISABLE_VK_LAYER_VALVE_steam_overlay_1=1` leaves the layer listed. Only the loader variable removes it. Measured here with `vulkaninfo` as an independent client:

| | `steam_overlay` layers seen |
|---|---|
| normal launch | **2** |
| `VK_LOADER_LAYERS_DISABLE=VK_LAYER_VALVE_steam_overlay_64,VK_LAYER_VALVE_steam_overlay_32` | **0** |
| `DISABLE_VK_LAYER_VALVE_steam_overlay_1=1` | **2** |

And the same measurement **through the wrapper**, so the tool is verified end to end and not only as an environment snippet — same box, Steam overlay already switched off in the client:

| | `steam_overlay` layers seen | `mangohud` seen |
|---|---|---|
| `vulkaninfo` | **2** | 1 |
| `zerohook-linux run -- vulkaninfo` | **0** | **0** |

## Use

```
zerohook-linux list                 what Vulkan layers exist, and which are overlay hooks
zerohook-linux watch <pid>          what is loaded inside a running game
zerohook-linux env                  the environment / Steam launch line that disables them
zerohook-linux env --all            include functional layers (see below)
zerohook-linux run -- <command...>  launch a game with the hooks already stripped
```

```
$ zerohook-linux list
VK_LAYER_MANGOHUD_overlay_x86_64            implicit  MangoHud
VK_LAYER_VALVE_steam_fossilize_64           implicit  Steam Fossilize (shader recording - functional, keep)
VK_LAYER_VALVE_steam_overlay_64             implicit  Steam overlay
VK_LAYER_MESA_device_select                 implicit  Mesa device select (functional - keep)
...
```

`watch` reads `/proc/<pid>/maps` and `/proc/<pid>/environ`, so it reports what is actually inside the process rather than what a config file claims:

```
$ zerohook-linux watch 460314
process 460314
VULKAN LAYERS
  UnityPlayer.so
  gameoverlayrenderer.so
LD_PRELOAD
  gameoverlayrenderer.so  <- Steam overlay
VERDICT: overlay hooks ARE inside this process.
```

### `run` — the wrapper

```
zerohook-linux run -- %command%
```

Paste that into Steam → Properties → Launch Options and the game starts with the overlay layers
disabled and `gameoverlayrenderer.so` filtered out of `LD_PRELOAD`. Steam replaces `%command%` with
the real launch line; `run` takes everything after `--` and `exec`s it, so the wrapper is gone before
the game starts — same process tree, same signals, same exit code. Exit codes pass through (`run --
sh -c 'exit 7'` exits 7).

```
zerohook-linux run --dry-run -- %command%     print the environment and the command, start nothing
zerohook-linux run --all -- %command%         also disable the functional layers (not recommended)
```

Two behaviours worth knowing:

- **It appends, never overwrites.** If `VK_LOADER_LAYERS_DISABLE` is already set — by you, by a
  launcher, by another tool — `run` merges its list in without duplicates rather than replacing yours.
- **It removes `LD_PRELOAD` entirely when nothing is left.** An empty `LD_PRELOAD` still counts as
  "set" to some loaders; unsetting it is the honest form of "no preloads".

## It will not disable a layer that the machine needs

Mesa's `device_select` layer chooses which GPU renders. gamescope's `WSI` layer is how a gamescope session presents at all. Both look like hooks in a layer listing and both are load-bearing. They are named so you can see them, and skipped unless you pass `--all`.

## Nothing is deleted, moved or edited

The change is an environment variable in a launch command. Remove the command and the change is gone. There is no file to restore and no service to stop.

## Install

Download the static binary from [Releases](../../releases) — one file, no runtime, no dependencies:

```sh
curl -L -o zerohook-linux https://github.com/Sophia-Thickums/zerohook-linux/releases/latest/download/zerohook-linux-x86_64
chmod +x zerohook-linux
./zerohook-linux list
```

Or build it: `cargo build --release`, or `RUSTFLAGS="-C target-feature=+crt-static" cargo build --release`
for the static build the release uses.

Rust, standard library only, no crates. ~350 KB dynamic, ~1.2 MB static.

## What is not here yet

- A per-game profile file. For now, `env` prints the line to paste, and `run -- %command%` does the
  work without a profile.
- KWin/desktop output selection. On Wayland, `gamescope -O` is only a preference and the compositor places the window; that is a window-rule job, not this tool's.
- Blocking an arbitrary injected library by name, the way Windows ZeroHook denies a DLL. On Linux the
  preload path is Steam's specifically; anything else that arrives by preload is a launch-script
  problem, and this tool reports it in `watch` rather than guessing.

GPL-3.0-only, matching ZeroHook's own licence.
