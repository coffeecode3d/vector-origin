# Vector Origin

A working project to bring Denial's **Vector5** browser interface to **Brave Origin**'s Chromium engine.

Vector5's UI is drawn by a GPUI app (`apps/vector-origin`, forked from the
Denial `apps/vector5` source on the phone). Firefox was only ever the engine
and page surface behind that UI. Here Brave Origin takes Firefox's place.

## Why Brave Origin

Gecko does not get along with the Pixel 7 Pro's hardware; even after all the
Vector5 tuning it is barely tolerable next to Brave Origin / Chromium-based
browsers, which run smoothly on the same phone.

## Current shape (target architecture)

- **UI**: the Vector5 GPUI interface (home, address bar, tabs grid with hero
  zoom, menu/tray sheet, lists, settings, dialogs, suggestions) using
  `denial-look` and `denial-look-gpui`.
- **Engine**: Brave Origin (`/usr/bin/brave-origin`, Chromium 159 here),
  launched by our app on a private Wayland socket from the existing
  `page.rs` proxy. Brave's window is reparented as a subsurface of our GPUI
  window, exactly like Firefox's window was.
- **Control**: Chrome DevTools Protocol over WebSocket (remote debugging
  on a loopback port from an isolated profile) instead of Vector5's Firefox
  chrome JS socket. Tabs, navigation, history, bookmarks, downloads,
  settings/clear-data, previews and dialogs are translated to and from the
  browser's existing `Event`/command protocol.
- **Browser chrome**: Brave Origin still draws its own tab strip/address bar
  in its surface. That needs to be hidden — options evaluated: `--app`
  (ignored/overridden by Brave Origin startup here), viewport-cropping the
  proxied wl_surface, or offset + cover.

## Progress (24 December)

- Forked the Vector5 GPUI app and `denial-look*` libraries into this
  workspace as `apps/vector-origin`; renamed the instance bus, data and
  socket directories to `org.denialwm.VectorOrigin` / `vector-origin` so
  it can coexist with Vector5.
- **Vector UI now fully replaces Brave's own interface.** Brave Origin runs
  as a normal Chromium window on our private Wayland socket, with an
  isolated profile (`~/.local/share/vector-origin/brave-profile`) seeded
  with `brave.origin.free_tier_accepted` and Translate disabled. Its own
  tab strip, toolbar and titlebar are cropped out of the composited surface
  through `wp_viewport` (`page.rs`), while our GPUI window draws the whole
  Vector5 interface. Touch/pointer Y coordinates are offset by the cropped
  chrome height so they line up with Chromium's page.
- **Real CDP engine** (`src/cdp.rs` + `src/engine.rs`): raw blocking
  loopback WebSocket to Chromium's DevTools endpoint. Supports typed
  addresses/searches, navigation, loading/title/location events, mobile
  Chrome UA + touch emulation, back/forward/reload/stop, new tabs and tab
  switching (`Target.activateTarget`), closing tabs, tab previews via
  `Page.captureScreenshot`, scroll direction reporting to hide/show the
  Vector bar, JS alert/confirm/prompt sheets, find, desktop-site UA toggle,
  clear data, settings, and basic lists. Brave is closed cleanly via
  `Browser.close` when the window closes.
- Verified live on the Pixel 7 Pro: loading `https://example.org/`, tapping
  its Learn More link to iana.org with the address bar following, opening a
  new tab from the tabs grid, loading Wikipedia from a suggestion, tab
  previews, and switching back to the first tab. The app launches from the
  launcher entry `org.denialwm.VectorOrigin.desktop`.

Still to do / known limits:

- Lists (bookmarks/history/downloads/passwords/extensions) return empty for
  now; bookmarks/star state is in-memory; zoom/find counts are basic;
  private tabs are not isolated in a separate Chromium context yet.
- No favicon fetching (cards use site defaults); permissions/site dialogs
  and file pickers not wired to Vector sheets yet.
- Extra smoothing animations and fine polish on top of Vector5's existing
  transitions are still to come.

## Research notes (Pixel 7 Pro, 2026-12-24)

Phone reachable on Wi-Fi `192.168.5.180` (root SSH, key auth). Denial
session runs as user `coffee`; Wayland display `wayland-1`;
`XDG_RUNTIME_DIR=/run/user/1000`.

Brave Origin 159.1.101.63 works with:

```sh
sudo -u coffee -H env \
  XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 \
  DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus \
  setsid /usr/bin/brave-origin \
    --user-data-dir=/tmp/brave-probe \
    --remote-debugging-port=9225 \
    --no-first-run --no-default-browser-check \
    --ozone-platform=wayland
```

- `/json/version`: `Chrome/159.0.8154.59`.
- Brave Origin ignores command-line URL / `--app=` on a fresh launch and
  opens `chrome://brave-origin-startup/` as its only target. CDP
  `PUT /json/new?<url>` works (creates a target; in test it opened another
  toplevel and minimized the startup one — verify `Target.createTarget`
  behaviour and close startup targets from the engine).
- `denialctl windows` revealed the toplevels and titles.
- The startup window shows Chromium's own tab strip + omnibox as normal.
- `grim` works for screenshots as `coffee` with `WAYLAND_DISPLAY=wayland-1`.
- Phone disk `/` has ~13 GB free; host disk is nearly full (762 MB), so
  release builds run on the phone with
  `CARGO_TARGET_DIR=/home/coffee/gpui/target` (reuses the cached GPUI
  build). Project is synced to the same path on both machines:
  `/home/coffee/Documents/Default Project/vector-origin`.

## Build

Host (source edits):

```sh
ROOT="$HOME/Documents/Default Project/vector-origin"
tar -C "$ROOT" -cf - . | ssh root@192.168.5.180 \
  'tar -C "/home/coffee/Documents/Default Project/vector-origin" -xf - && \
   chown -R coffee:coffee "/home/coffee/Documents/Default Project/vector-origin"'
```

On the phone:

```sh
sudo -u coffee -H env CARGO_TARGET_DIR=/home/coffee/gpui/target \
  bash -c 'cd "/home/coffee/Documents/Default Project/vector-origin" && cargo build --release -p vector-origin'
```

## Attribution / license

Vector5 UI and `denial-look*` libraries are from Denial's `denial-apps`
(GPL-3.0-or-later), © Denial / Doctor Logix. See `LICENSE.md`. This is a
modified build and must carry its own branding (Denial™ / the logo / wordmark
are Doctor Logix trademarks).
