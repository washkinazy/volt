# Waynotice

Waynotice shows desktop notifications and click-through indicators for volume,
mute, brightness, and keyboard locks on Wayland.

## Desktop notifications

Waynotice owns the standard desktop notification bus name and runs the system
indicators in the same daemon. App popups and the history panel follow your
active GTK theme.

When replacing Mako, stop `wm-mako.service` and any standalone Waynotice or
Volt OSD daemon before starting the notification service.

```sh
systemctl --user daemon-reload
systemctl --user start waynotice.service
```

Replace the Mako and standalone OSD startup entries in Niri with this line.
Use the Waynotice media key bindings below.

```kdl
spawn-at-startup "systemctl" "--user" "start" "waynotice.service"
```

To return to Mako, stop `waynotice.service`, start `wm-mako.service`, and restore
Mako and the standalone OSD startup entries. Remove `--notifications` from
your media key commands.

Up to four popups appear at the top right of the focused display. Left-click
a popup to run its default action, or right-click to dismiss it. Notifications
can also include action buttons. Normal notifications default to six seconds
and low urgency to two seconds. Both respect an explicit app timeout.
Critical notifications default to two seconds even when an app requests
another timeout.

Left-click the Waynotice bell in Rail to open or close history. It shows the
last 50 notifications, grouped by app. Use **Clear** at the bottom to empty
the history. The panel stays open when the pointer moves away. Click outside
the panel or press Escape to dismiss it. The outside click is used for dismissal.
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

## System indicators in Niri

Media keys update the overlay in place, and it disappears when the controls
stop changing. In notification mode, prefix media commands with
`--notifications` as shown below. If the daemon is still starting or is down,
the key requests `waynotice.service` and waits for the OSD on the current
Wayland display. The service uses the display imported into your systemd user
session. A volume or brightness change still takes effect if the service cannot
start.

For a standalone OSD alongside another notification daemon, start
`waynotice daemon` at login to see keyboard lock changes. Omit the
`--notifications` flag from the media bindings to start the standalone OSD
on demand. Run `waynotice --help` to see all commands.

Waynotice runs one OSD daemon per Wayland display. Starting a second standalone
daemon leaves the existing instance running. To switch modes on that display,
stop the existing daemon before starting the notification service. The
notification service also requires ownership of the session's notification
bus name.

Merge these keys into your existing `binds` block. The example uses a local
install. For the Fedora RPM, use `/usr/bin/waynotice`.

```kdl
binds {
    XF86AudioRaiseVolume allow-when-locked=true { spawn "~/.local/bin/waynotice" "--notifications" "--output-volume" "raise"; }
    XF86AudioLowerVolume allow-when-locked=true { spawn "~/.local/bin/waynotice" "--notifications" "--output-volume" "lower"; }
    XF86AudioMute allow-when-locked=true { spawn "~/.local/bin/waynotice" "--notifications" "--output-volume" "mute-toggle"; }
    XF86AudioMicMute allow-when-locked=true { spawn "~/.local/bin/waynotice" "--notifications" "--input-volume" "mute-toggle"; }
    XF86MonBrightnessUp allow-when-locked=true { spawn "~/.local/bin/waynotice" "--notifications" "--brightness" "raise"; }
    XF86MonBrightnessDown allow-when-locked=true { spawn "~/.local/bin/waynotice" "--notifications" "--brightness" "lower"; }
    XF86KbdBrightnessUp allow-when-locked=true { spawn "~/.local/bin/waynotice" "--notifications" "--keyboard-brightness" "raise"; }
    XF86KbdBrightnessDown allow-when-locked=true { spawn "~/.local/bin/waynotice" "--notifications" "--keyboard-brightness" "lower"; }
}
```

Raising or lowering the volume changes it by five percentage points, up to
100%, and unmutes the output first if needed. The microphone key toggles the
default input's mute state. Niri controls overlay visibility while locked.
Media changes can still take effect when the overlay is hidden.

Some keyboard layouts leave the Scroll Lock LED unchanged. If you use Scroll
Lock as a toggle, add `scrolllock:mod3` to the comma-separated `options` in
Niri's `input.keyboard.xkb` settings.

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
