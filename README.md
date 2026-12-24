# Twilight

Website: https://monyasau.github.io/twilight/

Twilight switches Windows between light mode and dark mode at two times of day
that you choose: light mode at 07:00 and dark mode at 19:00 by default.

It is a single small executable that lives in the notification area. It applies
the right theme, then sleeps until the next switch — it does not poll, and it
never talks to the network.

```
Tray menu
─────────────────────────────
Twilight — Dark mode until 07:00
─────────────────────────────
✓ Automatic switching
  Settings…
✓ Start with Windows
─────────────────────────────
  Quit
```

## What it does

- On startup, applies light or dark mode for the current time, then arms a single
  timer for the next switch. Nothing runs in between.
- Recalculates when the clock moves, when the time zone or daylight saving rules
  change, and after the machine wakes from sleep.
- Reads and writes the same settings Windows itself uses — the app theme and the
  Windows theme — so the toggles in Settings → Personalization stay in step. The
  two are set independently, so they can differ.
- Needs no administrator rights and writes nothing outside your own user profile.

There is no dashboard, no account, no telemetry, and no network access of any
kind.

## Install

Download `TwilightSetup.exe` from the [latest release](../../releases/latest) and
run it. It installs Twilight for the current user only: no administrator rights,
no elevation prompt, nothing else to download. The wizard offers to start
Twilight with Windows and to add a desktop shortcut.

To install for every user on the machine, run `TwilightSetup.exe /ALLUSERS` from
an elevated command prompt.

Uninstall it from Settings → Apps. That removes the program, its shortcut and the
startup entry; your settings in `%APPDATA%\Twilight` are left behind, so
reinstalling keeps them.

If you would rather not install anything, download `twilight.exe` instead and run
it from wherever you keep it. It is one file, statically linked, with no runtime
to add, and it runs on Windows 10 and 11 (x64).

Either way, right-click the tray icon and choose **Start with Windows** if the
installer did not already do it.

## Times

The defaults are light mode at 07:00 and dark mode at 19:00, so Twilight works
without any configuration. On a first run the settings window opens once, with
those defaults filled in, in case you want to change them.

Times are local, written as 24-hour `HH:MM`. They may be given in either order:
set light mode to `19:00` and dark mode to `07:00` if you prefer to have the
light theme overnight. The two times must differ, since there would otherwise be
nothing to switch between.

The tray icon shows what is happening:

| Status | Meaning |
| --- | --- |
| `Twilight — Light mode until 19:00` | Light mode is applied; dark mode starts at 19:00 |
| `Twilight — Dark mode until 07:00` | Dark mode is applied; light mode starts at 07:00 |
| `Twilight — automatic switching is off` | Switching is paused from the menu |

## Settings

Settings live in `%APPDATA%\Twilight\twilight.ini`:

```ini
# Twilight settings. Times are local, in 24-hour HH:MM.
light_at = 07:00
dark_at = 19:00
enabled = true
# What each phase applies. "apps" is the app theme, "system" the
# Windows theme; each is light or dark, so the two may differ.
light_apps = light
light_system = light
dark_apps = dark
dark_system = dark
```

You can edit the file directly; Twilight reads it at startup.

The settings window opens on the day itself: a strip showing when light mode runs
and when dark mode does, a marker where the clock has got to, and each switch time
as a grip you can drag along it. The arrow keys move the selected grip, up and down
swap between the two, and holding shift moves a minute at a time instead of a
quarter of an hour. The strip reads its times the way a clock face does, `7:00 AM`
and `7:00 PM` rather than `07:00` and `19:00`. The times are repeated as fields
underneath, which stay in 24-hour `HH:MM` and are the exact way to set them.

**Preview** lends the theme to the desktop so you can see what you are choosing,
trading the two phases back and forth each time it is pressed; whatever was in
force goes back when the window closes, so nothing is committed until you save.
Ticking **Choose app and Windows themes separately** reveals the app and Windows
theme for each phase, which is the only part of the window most people never need.
The box is already ticked when the file asks for a split.

By default each phase applies the same theme to everything, so applications and
Windows switch together. They need not: `apps` and `system` are chosen separately
for each phase, so the two can disagree — dark applications with a light taskbar,
for instance, and the taskbar following the schedule:

```ini
light_apps = light
light_system = light
dark_apps = dark
dark_system = light
```

Each of the four values is `light` or `dark`. A value that is missing or
unrecognised leaves that setting at its default, which is the phase itself.

## Building

You need Windows and the Rust stable toolchain with the MSVC target:

```powershell
git clone https://github.com/monyasau/twilight.git
cd twilight
cargo build --release
```

The result is `target\release\twilight.exe`. The icon is compiled into the
executable by `build.rs`, which uses the Windows SDK's `rc.exe`; if that is not
present the build still succeeds, just without the icon.

Run the tests, which cover the schedule and the settings format:

```powershell
cargo test
```

The release profile is tuned for size — link-time optimisation, a single codegen
unit, `panic = "abort"`, symbols stripped, and a statically linked C runtime — so
the executable is a self-contained file of roughly 280 KB.

### Building the installer

Install [Inno Setup 6](https://jrsoftware.org/isinfo.php), then build the
executable first and the installer second:

```powershell
cargo build --release
iscc installer\twilight.iss
```

That produces `dist\TwilightSetup.exe`. The installer takes its version from the
executable it packages, so it can never disagree with the build it ships, and it
refuses to compile if `target\release\twilight.exe` is missing.

## How it works

```
src/
  schedule.rs     which theme is current, and when the next change is due
  config.rs       the settings file
  platform/
    theme.rs      the light/dark preference and its notification
    registry.rs   a small wrapper over the per-user registry
    autostart.rs  the "start with Windows" entry
    tray.rs       the notification area icon and its menu
    settings.rs   the settings window
    win32.rs      the clock, single instance, error dialogs
  main.rs         the executable
installer/
  twilight.iss    the Inno Setup script for TwilightSetup.exe
```

Everything except `platform/` and `main.rs` is plain Rust with no Windows
dependencies, which is what makes the scheduling rules straightforward to test.

The schedule is expressed purely as seconds since local midnight, so it needs no
dates and no time zones: the timer is armed for the number of seconds until the
next switch point, and the whole thing is worked out again whenever the timer
fires, the clock or time zone changes, or the machine wakes up.

The theme itself is two `REG_DWORD` values under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`, followed by
a broadcast of `WM_SETTINGCHANGE` with `ImmersiveColorSet`, which is how the
Settings app asks running applications to re-read their colours.

## Licence

MIT — see [LICENSE](LICENSE).
