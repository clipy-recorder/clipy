# Pointer, clicks and keys on Wayland: findings

Part of clipy-recorder/clipy#727, Milestone 4. The issue asks for findings before anything is
built. Short version: the **pointer position** is available, the **clicks** are not, unless we
add an opt-in path. A first Wayland release should ship without click markers, as the issue
allows.

## Why the X11 approach doesn't carry over

On X11, `cursor_track.rs` is meant to read clicks and keys with XInput2 raw events or XRecord.
On Wayland the compositor sends input only to the focused client, and no protocol lets an app
watch input meant for other apps. XWayland doesn't change this: XInput2 under XWayland only
sees input sent to X clients, so clicks in native Wayland windows (most apps on GNOME and KDE)
are invisible. That is why `pick_backend()` never picks X11 in a Wayland session, even when
`DISPLAY` is set.

## Pointer position: the ScreenCast portal (works)

With `cursor_mode = metadata` the portal leaves the pointer out of the pixels and attaches
`SPA_META_Cursor` to each buffer: the position (relative to the shared surface), the hotspot,
and a bitmap whenever the shape changes. `linux_wayland.rs` asks for it and puts the position
in `WaylandFrame::cursor`. Buffers that carry only a pointer move (no new pixels) re-send the
last picture with the new position, so the cursor track keeps moving on a still screen.

| Desktop | Cursor modes offered | Result |
| --- | --- | --- |
| GNOME (mutter) | hidden, embedded, metadata | position available |
| KDE Plasma (KWin) | hidden, embedded, metadata | position available |
| wlroots (sway etc., xdg-desktop-portal-wlr 0.7) | hidden, embedded | pointer painted into the video; no position, so no zoom-to-pointer. Seen live in the headless test: `AvailableCursorModes = Hidden \| Embedded`. |

Where metadata isn't offered, the backend falls back to embedded (`cursor_is_metadata()` returns
false) so the pointer still shows in the recording.

## Clicks: the options

### 1. Portals: none fits

- **InputCapture** (in xdg-desktop-portal 1.18, as shipped by Ubuntu 24.04; used by Input Leap / Deskflow): the app gets input
  only after the pointer crosses a barrier the app set up, and while captured the input **no
  longer reaches local apps**. That is the opposite of watching clicks while the user works.
- **RemoteDesktop** (with `ConnectToEIS`): lets an app *send* input, never receive it.
- **GlobalShortcuts**: key combinations only, no mouse buttons, and only combinations the user
  confirmed. Useful for start/stop (see below), not for clicks.

The portal spec has no "observe input passively" mode today.

### 2. libei: same wall

libei is the library behind RemoteDesktop (sender contexts) and InputCapture (receiver contexts).
A receiver context is handed out only through InputCapture, so it has the same limitation:
captured input is taken away from the desktop.

### 3. Opt-in evdev, mouse only (feasible, with warnings)

Reading `/dev/input/event*` works on every compositor, but needs access:

- **The `input` group** gives access to every input device, keyboards included, for every user
  and session. That makes the app a keylogger. Don't recommend it.
- **A udev rule for pointer devices only**, e.g.
  `SUBSYSTEM=="input", ENV{ID_INPUT_MOUSE}=="1", TAG+="uaccess"` (and the same for
  `ID_INPUT_TOUCHPAD`), gives the user at the active seat read access to mice and touchpads
  only, not keyboards, and is dropped when they switch away. Installing it needs root once
  (the .deb could ship it disabled and the app could explain how to turn it on).

evdev gives button presses with timestamps, but not *where* the pointer is on screen (mice report
relative motion; touchpads report pad coordinates). The position would come from the ScreenCast
cursor metadata at the moment of the click, so this path only works on GNOME and KDE, the
desktops with metadata. Clicks would line up with the frame timeline on `CLOCK_MONOTONIC`
(evdev timestamps can be switched to it with `EVIOCSCLOCKID`).

What it would need: a setting off by default, a clear warning ("Clipy will be able to see every
mouse click on this computer while it runs"), a check that only pointer devices are opened, no
keyboard devices ever, and no Flatpak build of this path (the sandbox has no `/dev/input`).

### 4. Desktop-specific hooks

- **GNOME Shell extension**: an extension runs inside the compositor and could report clicks over
  D-Bus. It must be installed and enabled separately, and needs updating for each GNOME release.
- **KWin script / effect**: similar on KDE, through KWin's scripting API.
- **sway / Hyprland IPC**: their event streams report window and workspace changes, not clicks.

Each covers one desktop, needs extra installation, and must be maintained per release.

## Keys (Escape to stop, Control for Flare)

- **Start/stop**: `capture/linux_global_shortcuts.rs` binds one shortcut through the
  GlobalShortcuts portal (as of writing: KDE Plasma 5.27+, GNOME 48+, Hyprland; not wlroots' portal) and sends
  `Activated`/`Deactivated` events on a channel. Where `global_shortcuts_available()` is false
  (sway, older desktops), start/stop stays in the tray menu. Checked live in the headless test:
  the wlr portal has no GlobalShortcuts backend and `PortalShortcut::bind` returns a clear error
  pointing at the tray menu. A desktop that has one (KDE, GNOME 48+) wasn't available here, so
  the bind and activation path itself is **untested**.
- **Escape to stop**: a bare Escape can't be bound globally without taking Escape away from every
  app. Use the start/stop shortcut or the tray.
- **Control held for Flare**: the portal sends `Deactivated` on release (KDE does), so a bound
  combination could work as hold-to-flare. A bare Control can't be bound.

## Recommendation

1. First Wayland release: portal capture with cursor metadata where offered (pointer track and
   zoom on GNOME/KDE), the pointer painted in elsewhere, **no click markers**, start/stop through
   GlobalShortcuts with the tray as fallback.
2. Later, if click markers on Wayland are wanted: the opt-in, pointer-only evdev path above (udev
   `uaccess` rule plus cursor metadata), on GNOME and KDE only.
3. Watch the portal spec: a passive or accessibility-oriented input mode would replace option 3.
