# Volt

Volt is a click-through Wayland on-screen display for volume, mute, brightness,
and keyboard locks.

## Use Volt in Niri

Run `volt daemon` in your Wayland session or start it at login so Volt can
show Caps Lock, Num Lock, and Scroll Lock changes. Media commands start the
daemon on demand. The overlay updates as you press the keys and disappears
when the controls stop changing. Run `volt --help` to see all commands.

Add the startup line to your Niri configuration and merge the media keys into
your existing `binds` block. The example uses a locally installed binary. For
the Fedora RPM, use `/usr/bin/volt` in these commands.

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

Raising or lowering the volume changes it by five percentage points, up to
100%, and unmutes the output first if needed. The microphone key toggles the
default input's mute state. Niri controls overlay visibility while locked.
Media changes can still take effect when the overlay is hidden.

Some keyboard layouts leave the Scroll Lock LED unchanged. If you use Scroll
Lock as a toggle, add `scrolllock:mod3` to the comma-separated `options` in
Niri's `input.keyboard.xkb` settings.

## Appearance

Volt follows your session's GTK 4 theme and font by default. To customize it,
copy the installed `config.example.toml` to
`${XDG_CONFIG_HOME:-$HOME/.config}/volt/config.toml`. Volt uses the default
directory when `XDG_CONFIG_HOME` is unset or relative.

Set `font` to an installed font family or leave it blank to use the GTK font.
Set `theme` to a TOML theme file, such as the bundled `themes/nord.toml` in
the examples directory. Use an absolute path, a path starting with `~/`, or a
path relative to `config.toml`. Leave `theme` empty to use inline settings
from the `[colors]` and `[panel]` tables. Colors use six-digit hex values, and
`corner_radius` accepts 0 to 42 logical pixels. Restart the daemon to apply
changes.

## Local development with Podman

Install Just and Podman on the host. The Fedora 45 development image supplies
Rust and the native libraries needed to build Volt.

```sh
just check
just test
just run
```

The recipes reuse image layers and keep Cargo downloads and build outputs in
`target/podman/`. `just run` builds a debug executable in Podman and starts
the daemon in your Wayland session. Stop any running daemon in that session
before trying a new build. Pass Volt arguments after `just run`, for example
`just run --help`.

Running Volt requires GTK 4, `gtk4-layer-shell` 1.3 or newer, a Wayland
compositor with layer shell, and a private `XDG_RUNTIME_DIR`. Use Fedora 45
or a host with compatible runtime libraries. Install the backends for the
controls you use.

- WirePlumber's `wpctl` controls the default audio output and microphone.
- `brightnessctl` controls built-in displays and keyboard backlights. On
  systems without a built-in backlight, Volt uses `ddcutil` for the first
  DDC/CI display. This requires a compatible monitor and access to its I²C
  device.
- GNU Coreutils `timeout` bounds the runtime of backend commands.
- Keyboard lock indicators require readable Linux input LED entries and a
  compositor that updates them.

## Local installation

```sh
just install
```

The recipe builds a release executable in Podman and installs it to
`~/.local/bin/volt`. The example settings and Nord theme are installed under
`${XDG_DATA_HOME:-$HOME/.local/share}/volt/examples/`. Use an absolute path
for `XDG_DATA_HOME` to override the default.

To remove a local install, remove any Volt startup line and key bindings you
added to Niri, then stop the running daemon or log out. Run `just uninstall`
to remove the executable, bundled examples, and unmodified configuration
files seeded by older local installs. Uninstall keeps customized settings and
the legacy Nord theme if your configuration might refer to it.

## Fedora RPM

Volt includes a Fedora RPM spec and builds it in CI. COPR publishing is paused.
Use the local installation above to install from this checkout.

The RPM installs `/usr/bin/volt` and puts the example settings and Nord theme
under `/usr/share/volt/`. Remove an existing RPM install with
`sudo dnf remove volt`. See [release and COPR setup](packaging/COPR.md).
