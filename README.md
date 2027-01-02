# Waynotice

Waynotice shows desktop notifications and click-through indicators for volume,
mute, brightness, and keyboard locks on Wayland.

## Desktop notifications

The notification service runs app notifications and system indicators in one
daemon. App popups and history follow your active GTK theme. See
[session startup](#session-startup) to start the service or run the OSD with
another notification daemon.

Up to four popups appear at the top right of the output selected by the
compositor. A visible popup stack stays on its assigned output while you switch
focus. Left-click a popup to run its default action, or right-click to dismiss
it. Notifications can also include action buttons. Normal notifications default to six seconds
and low urgency to two seconds. Both respect an explicit app timeout.
Critical notifications default to two seconds even when an app requests
another timeout.

Left-click the Waynotice bell in Rail to open or close history. It shows the
last 50 notifications, grouped by app. Use **Clear** at the bottom to empty
the history. The panel stays open when the pointer moves away. Click outside
the panel or press Escape to dismiss it. The outside click is used for dismissal.
The panel also closes when a display is connected or disconnected.
History lasts for the current daemon session. Choose an entry to run its
default action while it is active. Waynotice offers to launch an installed
app from history when it verified that the notification sender owned that
app's matching D-Bus name. Other history entries stay readable.

Right-click the bell to toggle **Do not disturb**. The history panel also has
a DND switch. DND hides current and incoming app popups, including
critical ones, and leaves their history available. App popups received during
DND stay in history when you turn it off. Apps can mark notifications as
transient to skip history. Volume, mute, brightness, and keyboard locks
continue to show their OSDs during DND and stay out of history.

```sh
waynotice notifications status
waynotice notifications history
waynotice notifications dismiss
waynotice notifications restore
waynotice notifications reload
waynotice dnd toggle
```

Run these controls from the notification daemon's desktop session. They use a
private socket in the session's runtime directory.

To change notification behavior, copy the bundled
`notifications.example.toml` to
`${XDG_CONFIG_HOME:-$HOME/.config}/waynotice/notifications.toml`.
Set `max_visible` between one and four, or change `history_limit` to retain
up to 100 entries. A history limit of zero disables history. In `[[rules]]`,
match `app` (desktop entry or app name), `category`, or `urgency`, and
set `timeout_ms`, `visibility`, or `group`. All selectors in a rule must
match. Later rules override earlier settings. A rule timeout of zero keeps
the popup until dismissal, and `history-only` sends a notification directly
to history. Reload to use changed rules for new notifications.

## Session startup

Use one notification daemon per session bus. To switch to Waynotice, stop and
remove the startup entry for the current notifier, such as Mako or your desktop
shell's notifier. Stop any standalone Waynotice OSD on the same display before
starting the combined service.

To switch back, stop `waynotice.service` and restore the other notifier's
startup entry. You can still use Waynotice's standalone OSD.

Run this from your graphical session to start the installed user service.

```sh
systemctl --user daemon-reload
systemctl --user import-environment WAYLAND_DISPLAY
systemctl --user start waynotice.service
```

For automatic startup, start `waynotice.service` after the compositor has
exported its Wayland display to the systemd user manager. The service follows
`graphical-session.target`. [Hyprland systemd setup][hyprland-systemd]

**Niri**

```kdl
spawn-at-startup "systemctl" "--user" "start" "waynotice.service"
```

**Umbriel 1.1**

Add this command to the existing `autostart` list under `[general]`.

```toml
[general]
autostart = ["systemctl --user import-environment WAYLAND_DISPLAY && systemctl --user start waynotice.service"]
```

**Hyprland 0.57 (Lua)**

Add the command to your existing `hyprland.start` handler or add this handler.

```lua
hl.on("hyprland.start", function()
    hl.exec_cmd("systemctl --user import-environment WAYLAND_DISPLAY && systemctl --user start waynotice.service")
end)
```

To keep your current notifier and use Waynotice for system indicators, launch
`waynotice daemon` from the compositor's startup hook and omit
`--notifications` from the media bindings. The startup command enables the
keyboard lock indicators. Media commands can start the standalone OSD on demand.

One OSD daemon serves each Wayland display, including all the monitors attached
to that display. The packaged user service uses one imported display, and the
full notification service needs the bus name for that session. Separate
compositor sessions sharing a bus can each use a standalone OSD.

## System indicators

Media keys update the overlay in place, and it disappears when the controls
stop changing. In notification mode, prefix media commands with
`--notifications` as shown below. If the daemon is still starting or is down,
the key requests `waynotice.service` and waits for the OSD on the current
Wayland display. The service uses the display imported into your systemd user
session. A volume or brightness change still takes effect if the service cannot
start.

The examples below use the Fedora RPM path, `/usr/bin/waynotice`. For a local
install, use the full path to `~/.local/bin/waynotice` instead. Use key repeat
for stepped changes and one action per press for speaker and microphone mute.

### Niri

Merge these keys into your existing `binds` block.

```kdl
binds {
    XF86AudioRaiseVolume allow-when-locked=true { spawn "/usr/bin/waynotice" "--notifications" "--output-volume" "raise"; }
    XF86AudioLowerVolume allow-when-locked=true { spawn "/usr/bin/waynotice" "--notifications" "--output-volume" "lower"; }
    XF86AudioMute allow-when-locked=true repeat=false { spawn "/usr/bin/waynotice" "--notifications" "--output-volume" "mute-toggle"; }
    XF86AudioMicMute allow-when-locked=true repeat=false { spawn "/usr/bin/waynotice" "--notifications" "--input-volume" "mute-toggle"; }
    XF86MonBrightnessUp allow-when-locked=true { spawn "/usr/bin/waynotice" "--notifications" "--brightness" "raise"; }
    XF86MonBrightnessDown allow-when-locked=true { spawn "/usr/bin/waynotice" "--notifications" "--brightness" "lower"; }
    XF86KbdBrightnessUp allow-when-locked=true { spawn "/usr/bin/waynotice" "--notifications" "--keyboard-brightness" "raise"; }
    XF86KbdBrightnessDown allow-when-locked=true { spawn "/usr/bin/waynotice" "--notifications" "--keyboard-brightness" "lower"; }
}
```

Some keyboard layouts leave the Scroll Lock LED unchanged. If you use Scroll
Lock as a toggle, add `scrolllock:mod3` to the comma-separated `options` in
Niri's `input.keyboard.xkb` settings.

### Umbriel 1.1

Merge the keys into your existing `[keybinds]` table.

```toml
[keybinds]
"XF86AudioRaiseVolume" = "spawn /usr/bin/waynotice --notifications --output-volume raise"
"XF86AudioLowerVolume" = "spawn /usr/bin/waynotice --notifications --output-volume lower"
"XF86AudioMute" = { action = "spawn /usr/bin/waynotice --notifications --output-volume mute-toggle", repeat = false }
"XF86AudioMicMute" = { action = "spawn /usr/bin/waynotice --notifications --input-volume mute-toggle", repeat = false }
"XF86MonBrightnessUp" = "spawn /usr/bin/waynotice --notifications --brightness raise"
"XF86MonBrightnessDown" = "spawn /usr/bin/waynotice --notifications --brightness lower"
"XF86KbdBrightnessUp" = "spawn /usr/bin/waynotice --notifications --keyboard-brightness raise"
"XF86KbdBrightnessDown" = "spawn /usr/bin/waynotice --notifications --keyboard-brightness lower"
```

To allow a media key while locked, use a table with `allow_when_locked = true`.
Retain `repeat = false` for mute. [Umbriel keybinds][umbriel-keybinds]

### Hyprland 0.57 (Lua)

```lua
local notice = "/usr/bin/waynotice --notifications "
local repeat_key = { repeating = true }

hl.bind("XF86AudioRaiseVolume", hl.dsp.exec_cmd(notice .. "--output-volume raise"), repeat_key)
hl.bind("XF86AudioLowerVolume", hl.dsp.exec_cmd(notice .. "--output-volume lower"), repeat_key)
hl.bind("XF86AudioMute", hl.dsp.exec_cmd(notice .. "--output-volume mute-toggle"))
hl.bind("XF86AudioMicMute", hl.dsp.exec_cmd(notice .. "--input-volume mute-toggle"))
hl.bind("XF86MonBrightnessUp", hl.dsp.exec_cmd(notice .. "--brightness raise"), repeat_key)
hl.bind("XF86MonBrightnessDown", hl.dsp.exec_cmd(notice .. "--brightness lower"), repeat_key)
hl.bind("XF86KbdBrightnessUp", hl.dsp.exec_cmd(notice .. "--keyboard-brightness raise"), repeat_key)
hl.bind("XF86KbdBrightnessDown", hl.dsp.exec_cmd(notice .. "--keyboard-brightness lower"), repeat_key)
```

Set `locked = true` on a media binding to allow it while locked. [Hyprland bind flags][hyprland-bind-flags]

Raising or lowering the volume changes it by five percentage points, up to
100%, and unmutes the output first if needed. The microphone key toggles the
default input's mute state. The compositor controls which overlays are visible
while locked. Media changes can still take effect when the overlay is hidden.

[hyprland-systemd]: https://wiki.hypr.land/0.57.0/configuring/extra/systemd/
[hyprland-bind-flags]: https://wiki.hypr.land/0.57.0/configuring/core/binds/flags/
[umbriel-keybinds]: https://github.com/noctalia-dev/umbriel/blob/v1.1.0/docs/user/keybinds.md

## OSD appearance

Waynotice follows your session's GTK 4 theme and font by default. To customize it,
copy the installed `config.example.toml` to
`${XDG_CONFIG_HOME:-$HOME/.config}/waynotice/config.toml`. Waynotice uses the default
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
Rust and the native libraries needed to build Waynotice.

```sh
just check
just test
just run
```

The recipes reuse image layers and keep Cargo downloads and build outputs in
`target/podman/`. `just run` builds a debug executable in Podman and starts
the daemon in your Wayland session. Stop any running daemon in that session
before trying a new build. Pass Waynotice arguments after `just run`, for example
`just run --help`.

Running Waynotice requires GTK 4, `gtk4-layer-shell` 1.3 or newer, a Wayland
compositor with layer shell, and a private `XDG_RUNTIME_DIR`. Use Fedora 45
or a host with compatible runtime libraries. Install the backends for the
controls you use.

- WirePlumber's `wpctl` controls the default audio output and microphone.
- `brightnessctl` controls built-in displays and keyboard backlights. On
  systems without a built-in backlight, Waynotice uses `ddcutil` for the first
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
`~/.local/bin/waynotice`. The settings examples and Nord OSD theme are installed
under `${XDG_DATA_HOME:-$HOME/.local/share}/waynotice/examples/`. The service is
installed under `${XDG_DATA_HOME:-$HOME/.local/share}/systemd/user/`. Use an
absolute path for `XDG_DATA_HOME` to override the default.

If you're upgrading from Volt, install Waynotice and stop the Volt daemon
before switching your Niri startup command and key bindings to `waynotice`.
Update any layer rules that match the `volt` namespace to match `waynotice`.
Waynotice reads your existing `volt/config.toml` and resolves its relative theme
paths from that directory until you create `waynotice/config.toml` in the same
configuration root. If you move the configuration, move any relative theme
files with it. If `theme` points to an old installed example with an absolute
path, update it to the Waynotice example before removing Volt. Once you have
switched over, run `just uninstall` from your previous Volt checkout to remove
its local binary and examples.

To remove a local install, remove any Waynotice startup line and key bindings
you added to Niri, then stop `waynotice.service` or the standalone OSD daemon.
Run `just uninstall` to remove the executable, service, and bundled examples,
then run `systemctl --user daemon-reload`. Your configuration is kept.

## Fedora RPM

Waynotice is available through the [wayland-utils COPR](https://copr.fedorainfracloud.org/coprs/washkinazy/wayland-utils/)
for Fedora 45 and Rawhide on x86_64.

```sh
sudo dnf copr enable washkinazy/wayland-utils
sudo dnf install waynotice
```

The RPM installs `/usr/bin/waynotice` and puts the example settings and Nord theme
under `/usr/share/waynotice/`. If your Niri bindings point to
`~/.local/bin/waynotice`, update them to `/usr/bin/waynotice` and remove the local
install before starting the packaged user service. Remove the RPM with
`sudo dnf remove waynotice`. If you're switching from this project's Volt RPM,
remove the old `volt` package after updating your session commands and any
theme path under `/usr/share/volt/`. See [release and COPR setup](packaging/COPR.md).
