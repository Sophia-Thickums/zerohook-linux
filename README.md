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

## Use

```
zerohook-linux list                 what Vulkan layers exist, and which are overlay hooks
zerohook-linux watch <pid>          what is loaded inside a running game
zerohook-linux env                  the environment / Steam launch line that disables them
zerohook-linux env --all            include functional layers (see below)
```

```
$ zerohook-linux list
VK_LAYER_MANGOHUD_overlay_x86_64            implicit  MangoHud
VK_LAYER_VALVE_steam_fossilize_64           implicit  Steam Fossilize (shader recording)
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

## It will not disable a layer that the machine needs

Mesa's `device_select` layer chooses which GPU renders. gamescope's `WSI` layer is how a gamescope session presents at all. Both look like hooks in a layer listing and both are load-bearing. They are named so you can see them, and skipped unless you pass `--all`.

## Nothing is deleted, moved or edited

The change is an environment variable in a launch command. Remove the command and the change is gone. There is no file to restore and no service to stop.

## Install

```sh
cargo build --release
```

Rust, standard library only, no crates, ~320 KB.

## What is not here yet

- A wrapper mode that launches a game with the environment applied.
- A per-game profile file. For now, `env` prints the line to paste into Steam → Properties → Launch Options.
- KWin/desktop output selection. On Wayland, `gamescope -O` is only a preference and the compositor places the window; that is a window-rule job, not this tool's.

GPL-3.0-only, matching ZeroHook's own licence.
