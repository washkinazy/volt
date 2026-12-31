# Volt

Volt is a Wayland on-screen display for volume, speaker mute, microphone mute,
brightness, and keyboard locks. It uses a click-through overlay that updates in
place and disappears when the controls stop changing.

## Local installation

Build and install with Rust 1.89 or newer and Just. On Fedora, building
requires `gtk4-devel` and `gtk4-layer-shell-devel`.

```sh
just install
```

Run `just uninstall` to remove the local binary. Stop any running `volt daemon`
before uninstalling or restarting with a new build.

## Appearance

`just install` seeds `~/.config/volt/config.toml` and `themes/nord.toml` in
the same directory. Volt uses `$XDG_CONFIG_HOME/volt` when
`XDG_CONFIG_HOME` is an absolute path. Reinstalling and uninstalling preserve
your settings.

Volt follows the session’s GTK 4 theme and font by default. The example
config includes optional Nord Dark values under comments for `[colors]`
and `[panel]`. Set colors using six-digit hex values. The panel's
`corner_radius` is in logical pixels and accepts values from 0 to 42.
Set `font` to an installed font family or leave it blank for the GTK font.

Set `theme` to a TOML file to use its colors and radius in place of the
inline settings. Paths can be absolute, start with `~/`, or be relative
to `config.toml`. Leave `theme` empty to edit the inline values, or start
from the bundled `themes/nord.toml`. The daemon reads the configuration at
startup, so restart it after editing these settings.

## Niri

Add Volt at session startup to watch keyboard lock state. The media commands
can also start Volt the first time they are used. Run Volt as the logged-in
user. It uses the named compositor socket from `WAYLAND_DISPLAY` and keeps
notifications in the user's private `XDG_RUNTIME_DIR`.

```kdl
spawn-at-startup "~/.local/bin/volt" "daemon"

binds {
    XF86AudioRaiseVolume allow-when-locked=true { spawn "~/.local/bin/volt" "--output-volume" "raise"; }
    XF86AudioLowerVolume allow-when-locked=true { spawn "~/.local/bin/volt" "--output-volume" "lower"; }
    XF86AudioMute allow-when-locked=true { spawn "~/.local/bin/volt" "--output-volume" "mute-toggle"; }
    XF86AudioMicMute allow-when-locked=true { spawn "~/.local/bin/volt" "--input-volume" "mute-toggle"; }
    XF86MonBrightnessUp allow-when-locked=true { spawn "~/.local/bin/volt" "--brightness" "raise"; }
    XF86MonBrightnessDown allow-when-locked=true { spawn "~/.local/bin/volt" "--brightness" "lower"; }
    XF86KbdBrightnessUp allow-when-locked=true { spawn "~/.local/bin/volt" "--keyboard-brightness" "raise"; }
    XF86KbdBrightnessDown allow-when-locked=true { spawn "~/.local/bin/volt" "--keyboard-brightness" "lower"; }
}
```

Merge the media entries into the existing `binds` block. Niri controls how the
overlay appears during a locked session. Media changes can still succeed if
the compositor hides the overlay.

## System dependencies

- Wayland with layer shell, GTK 4, and `gtk4-layer-shell` 1.3 or newer.
- WirePlumber's `wpctl` for default audio output and microphone. Volume changes
  in 5 percentage point steps and is capped at 100%. Raising or lowering the
  volume unmutes the output first if it is muted.
- `brightnessctl` for built-in displays and keyboard backlights. On systems
  without a built-in backlight, Volt uses `ddcutil` with the first DDC/CI display.
  This requires a monitor that supports brightness control over DDC/CI and
  user access to its I²C device.
- GNU Coreutils `timeout` to bound the runtime of backend commands.
- Caps Lock, Num Lock, and Scroll Lock each need a readable Linux input LED
  brightness entry and a compositor that updates it. Volt samples these
  entries every 100 ms and checks for newly attached keyboards every 2 seconds.
  The daemon reads LED state directly as a normal user.

Some XKB layouts leave the Scroll Lock LED unchanged by default. If you use
Scroll Lock as a toggle, add `scrolllock:mod3` to the comma-separated
`options` in your Niri `input.keyboard.xkb` settings.

## Fedora RPM

```sh
sudo dnf copr enable washkinazy/vShell
sudo dnf install volt
```

The RPM installs `/usr/bin/volt`. Update a session command that points directly
to a local build before switching it to the packaged executable.
Example settings and the Nord theme are under `/usr/share/volt/`.

See [release and COPR setup](packaging/COPR.md).
