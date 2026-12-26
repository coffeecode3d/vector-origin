# Vector Origin

A working project to bring Denial's **Vector5** browser interface to **Brave Origin**'s Chromium engine.

Vector5's UI is drawn by a GPUI app (`apps/vector-origin`, forked from the
Denial `apps/vector5` source on the phone). Firefox was only ever the engine
and page surface behind that UI. Here Brave Origin takes Firefox's place.

## Install on Arch (pacman repository)

Prebuilt packages for aarch64 phones and x86_64 are published in a pacman
repository served from GitHub Releases. One command adds the repository to
pacman and installs Vector Origin:

```sh
curl -fsSL --retry 3 https://raw.githubusercontent.com/coffeecode3d/vector-origin/main/tools/install.sh | sudo sh
```

It writes `/etc/pacman.d/vector-origin.conf` (`Server =
https://github.com/coffeecode3d/vector-origin/releases/download/repo-aarch64`
or `repo-x86_64`, `SigLevel = Optional TrustAll`), adds its `Include` to
`/etc/pacman.conf` once, syncs pacman and installs `vector-origin`. From then
on `vector-origin` appears in `pacman -Ss` and updates with the engine releases
through `sudo pacman -Syu`. The package is unsigned; it is fetched over HTTPS
from this repository's GitHub Releases.

The package installs `/usr/lib/vector-origin/vector-origin`, the desktop entry
and icon, and the pinned Brave Origin release under
`/usr/lib/vector-origin/brave-origin/` (about 180 MB compressed).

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
- **Page + bar layering**: the page sits below the bar on its own backing
  strip, so content (and video tops) never run behind the bar. When the bar
  hides on scroll, the bar and the page surface slide up together: the page
  keeps one fixed viewport height and its subsurface is only moved, never
  resized, so Chromium does not reflow/repaint the page during transitions.
  Immersive full-viewport video/canvas pages (YouTube Shorts, reels,
  full-screen players, full-screen maps) report themselves via the injected
  page script and lay out to the exact room below the bar, so their bottoms
  are not cut off and the bar stays put. The page's Wayland input region goes
  empty while a sheet/menu covers it.
- **Lists**: bookmarks (`bookmarks.json`), history (`history.json`),
  downloads (CDP download events into `~/Downloads`, with progress and
  cancel), passwords (`passwords.json`, form capture prompt + autofill), and
  extensions (reads installed `Default/Extensions` manifests, resolves
  `_MSG_*` localized names such as Bitwarden, opens the extension popup or
  options page in a new tab).
- **Playback fix**: Chromium's Wayland screen reported a dummy 1920x1080
  desktop while the window was the phone's portrait size; YouTube's
  picture-in-picture heuristic saw a tiny window and paused playback after
  ~0.3 s. A document-start shim keeps `screen` metrics in step with the
  window, so Shorts keep playing after swipes and normal videos stay playing
  after play/pause. (Debugged by tracing YouTube's `pauseVideo` stack via
  CDP.)
- **Settings/About** now reads `Vector Origin 0.6.0` / `Engine: Brave
  Origin · Chromium 159` instead of Firefox.
- Swipe-to-close tab cards (threshold/flick + spring-back); tapping outside
  the bottom menu sheet dismisses it. Consecutive swipes work: a card gesture
  that catches a post-fling touch (GPUI emits its opening `Started` with a
  zero delta) now starts the swipe instead of being ignored, so closing one
  tab no longer blocks the next until the grid is reopened.
- **Engine updates (Vector5-style)**: `apps/vector-origin/brave-origin/`
  mirrors Vector5's `firefox/` setup:
  - `RELEASE` pins the Brave Origin version and both SHA-256s.
  - `update [VERSION]` asks GitHub for Brave's newest release, downloads and
    verifies both aarch64/x86_64 zips, runs `assemble` (permissions/sandbox),
    runs `check` on the host architecture, and writes `RELEASE`.
  - `.github/workflows/update-brave-origin.yml` runs it every six hours: a
    same-series fix commits `RELEASE` itself, a new series opens an issue to
    try on a phone first, matching Vector5's `update-firefox` workflow.
  - `apps/vector-origin/packaging/PKGBUILD` and `install` bundle the pinned
    Brave Origin under `/usr/lib/vector-origin/brave-origin`, and
    `brave_program()` runs the engine beside the binary, like Vector5's
    `firefox/firefox`.
  - Verified: running `brave-origin/update` on the phone moved `RELEASE`
    from 1.101.63 to 1.101.68 with both checksums, and the staging package
    install produced `/usr/lib/vector-origin/{vector-origin,brave-origin/}`.
  - `.github/workflows/publish.yml` builds x86_64 and aarch64 packages on
    GitHub's native runners for every push to `main`, and refreshes the
    `repo-x86_64` / `repo-aarch64` GitHub Releases. `tools/build-package`
    stages the same layout as `packaging/install`, packs a `.pkg.tar.zst`
    without needing Arch's makepkg, and writes `vector-origin.db` and
    `vector-origin.files`; `apps/vector-origin/brave-origin/update` is
    followed by the publish workflow from the update workflow. GPUI
    (`denialwm/gpui` main, which now carries the Denial status-bar insets
    commit) is cloned beside the build where `apps/vector-origin/Cargo.toml`'s
    relative path expects it; `Cargo.lock` is kept in step with it.
  - The package's `pkgver` is `0.6.0.<Brave Origin version>`, and CI uses the
    workflow run number as `pkgrel`, so every publish (a new engine release or
    an app change) is a newer package that `pacman -Syu` picks up. The app
    prefers the bundled engine beside its binary and otherwise falls back to
    the managed `/opt/vector-origin-engine` or system `brave-origin-bin`.
- **Small performance pass**: the fit-detection script no longer polls every
  video/canvas every 400 ms on busy pages (bounded checks while loading, then
  a low-frequency capped scan), removing steady layout reads while scrolling
  heavy feeds.
- **Google sign-in works**: Chromium exposes `navigator.webdriver = true` when
  launched with `--remote-debugging-port=0` (and shows an unsupported-flag
  infobar for the blink-feature workaround), and Google's sign-in rejects
  pages with automation signals or a replaced `Screen.prototype`/
  `Navigator.prototype`. The engine now picks a real free port for DevTools,
  supplies matching User-Agent Client Hints metadata
  (`navigator.userAgentData`), and applies the YouTube screen-metrics shim
  only on YouTube (not on Google accounts). `navigator.webdriver` is false
  natively with its original getter and no infobar; tested with a throwaway
  Google account id — it moves past the browser check.
- **True HTML5 fullscreen**: the page script reports `fullscreenchange` from
  the top frame; the app toggles its own window fullscreen, hides the bar and
  gives the page the whole screen. `page.rs` now tracks Chromium's fullscreen
  state, stops cropping the top toolbar in fullscreen, and configures the page
  to the full rect, so Chromium's viewport stays exact on entry and exit
  (previously a fullscreen session could leave the viewport taller than its
  display rect, scaling every page, cutting tops and causing constant scroll
  lag). Hardware Back/Escape leaves fullscreen. On phones the page also
  remembers the pre-fullscreen window viewport height and clamps any
  post-fullscreen window-height growth to it, so a compositor configure quirk
  can never enlarge the page past the screen again.
- Verified live on the Pixel 7 Pro: loading `https://example.org/`, tapping
  its Learn More link to iana.org with the address bar following, opening a
  new tab from the tabs grid, loading Wikipedia from a suggestion, tab
  previews, switching tabs, YouTube Shorts autoplay after swipes, normal
  YouTube play/resume staying playing, opening Bitwarden from Extensions,
  and the About screen. The app launches from the launcher entry
  `org.denialwm.VectorOrigin.desktop`.

### Engine refresh and Vector5 parity (26 December)

- **GPUI updated**: the status-bar insets commit (`f81e0d2`) is in upstream
  `denialwm/gpui` main; Vector Origin now builds against GPUI main
  (`55932858`) with a refreshed `Cargo.lock`, and CI clones upstream GPUI
  directly. The `-6` package was verified on the Pixel 7 Pro.
- **System updates installed** on the phone: Denial `0.7.12`, Droidloom
  `0.1.0-74`, Vector5 `2026.12.25.r37-1` and the December Phonewave packages.
  The kernel stays `7.3.7+`: upstream moved to `perpetua/v7.4`, which is not in
  `phonewave-boot`'s signed list for cheetah yet (cheetah boot images are still
  unpublished).
- **Bar stuck hidden fix**: a page scroll no longer leaves the top bar gone
  after navigation. The injected script reports its real scroll state on load
  and pageshow, and the engine resets the bar on `Page.frameNavigated` and
  `Page.navigatedWithinDocument` (SPA route changes).
- **Portable shortcuts**: `sites.rs` / `shortcuts.rs` / `home.rs` replace the
  fixed suggestion grid with editable shortcuts (up to 16): right-click or
  long-press for Edit / Move / Remove, Add tile, persistent `shortcuts.json`,
  icons fetched from touch icon or favicon and resized to 128 px, with letter
  tiles until an icon arrives.
- **Custom search engines**: settings can add, edit and remove search engines
  with a `%s` URL template; they are persisted in `settings.json` and used by
  address-bar searches. Existing search history, closed-tab undo and lists are
  kept.
- **Still to port for full Vector5 scope**: web apps (`Add to home` / standalone
  app windows), extension popups as a floating overlay, website rights and
  screen-share picker, wide-window tab strip / tab dragging between windows /
  settings and lists as tabs, desktop Picture-in-Picture, notice animations and
  the phone loading ring.

Still to do / known limits:

- Private tabs are not isolated in a separate Chromium context yet.
- Bookmarks/history/passwords are stored in local JSON files rather than
  Chromium's native profile stores; extension management is list + open
  (not install/remove).
- No favicon fetching (cards use site defaults); permissions/site dialogs
  and file pickers are not wired to Vector sheets yet.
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
