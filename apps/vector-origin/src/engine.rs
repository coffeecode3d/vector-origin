//! The Firefox that draws the pages: started with the browser, told what to
//! open over a Unix socket, one JSON object per line each way. The other end
//! is browser/denial/content/window.js in our Firefox.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::net::{TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use denial_look_gpui::Icon;
use gpui::SharedString;
use serde_json::{Value, json};

use crate::cdp::Cdp;
use crate::picker::Pick;
use crate::tabs::{Tab, data_directory};

/// What Firefox says of its tabs.
pub enum Event {
    /// How much of the top of the browser's window is its own UI, in surface
    /// units; the page area is cropped there.
    Chrome(f32),
    Location {
        tab: i64,
        url: String,
        /// The extension whose page it is.
        site: Option<String>,
        back: bool,
        forward: bool,
    },
    /// What a tab shows is in a file, as rows of RGBA.
    Preview {
        tab: i64,
        path: PathBuf,
        width: u32,
        height: u32,
    },
    Title {
        tab: i64,
        title: String,
    },
    Loading {
        tab: i64,
        on: bool,
    },
    /// The selected tab can be seen.
    Shown(i64),
    /// A page opened a tab of its own.
    Opened {
        tab: i64,
        from: Option<i64>,
        /// An extension's, for the tab it is over.
        popup: bool,
        /// It is for later.
        behind: bool,
    },
    /// A page closed its tab.
    Closed(i64),
    /// Firefox or an extension wants it shown.
    Front(i64),
    /// A tab's process died: its page has to load again.
    Gone(i64),
    Settings(Settings),
    /// What was typed is no address: this was searched for.
    Searched(String),
    /// The browsing data is deleted.
    Cleared,
    /// A page or Firefox asks something, or asks it otherwise.
    Ask(Box<Ask>),
    /// It needs no answer any more.
    Unask(i64),
    /// The page takes the whole screen, or gives it back.
    Fullscreen(bool),
    /// What a list has in it now.
    List(List, Vec<Entry>),
    /// A list is to be looked at.
    ShowList(List),
    Open {
        url: String,
        how: How,
    },
    /// For the clipboard.
    Copy(String),
    /// A file or an address another app opens.
    Launch(String),
    /// Whether a tab's page is a bookmark.
    Starred {
        tab: i64,
        on: bool,
    },
    /// A page is an immersive full-viewport surface (Shorts, a full-screen
    /// video or map canvas), so it lays out to the room below the bar instead
    /// of running under it.
    Fit {
        tab: i64,
        fit: bool,
    },
    /// What is looked for in a tab's page is there `of` times, and the one
    /// shown is the `at`th.
    Found {
        tab: i64,
        at: i64,
        of: i64,
    },
    /// Something happened: its text and its button, which `Engine::noticed`
    /// tells Firefox of.
    Notice {
        id: i64,
        text: SharedString,
        button: Option<SharedString>,
    },
    /// A finger scrolled a tab's page on, which has the bar go `away`, or
    /// back.
    Scrolled {
        tab: i64,
        away: bool,
    },
    /// The icon found for a shortcut's website.
    SiteIcon {
        url: String,
        png: Vec<u8>,
        inset: bool,
    },
    /// A tab's page is drawn at the greater height it was given.
    Grown(i64),
    /// Firefox is gone.
    Stopped,
}

#[derive(Clone)]
pub struct SearchEngine {
    pub name: SharedString,
    pub url: Option<SharedString>,
}

/// The settings, which Vector Origin keeps.
pub struct Settings {
    pub engines: Vec<SearchEngine>,
    pub engine: SharedString,
    /// Strict tracking protection.
    pub strict: bool,
    pub https_only: bool,
    pub version: SharedString,
}

/// What Firefox keeps and we show as a list. See content/lists.js.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Bookmarks,
    History,
    Downloads,
    Passwords,
    Extensions,
}

impl List {
    const ALL: [Self; 5] = [
        Self::Bookmarks,
        Self::History,
        Self::Downloads,
        Self::Passwords,
        Self::Extensions,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Bookmarks => "bookmarks",
            Self::History => "history",
            Self::Downloads => "downloads",
            Self::Passwords => "passwords",
            Self::Extensions => "extensions",
        }
    }

    fn from(name: &Value) -> Option<Self> {
        Self::ALL.into_iter().find(|list| name == list.name())
    }
}

/// A row of a list.
#[derive(Clone, Default)]
pub struct Entry {
    pub id: i64,
    pub title: SharedString,
    pub detail: SharedString,
    pub icon: Option<Icon>,
    /// What stands at its end.
    pub end: Option<Icon>,
    /// How far it is, 0 to 1.
    pub progress: Option<f32>,
    /// Over the ones after it, and no row itself.
    pub heading: bool,
}

/// Where an address opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Here,
    NewTab,
    Private,
    /// A new tab beside this one, brought into sight.
    NewTabFront,
}

/// A question for the person. See content/asks.js.
#[derive(Clone, Default)]
pub struct Ask {
    pub id: i64,
    /// The tab it is asked at, or none: wherever they are.
    pub tab: Option<i64>,
    pub title: SharedString,
    pub text: SharedString,
    /// One of these. Without buttons a tap on one is the answer.
    pub options: Vec<Choice>,
    pub chosen: Option<i64>,
    pub fields: Vec<Field>,
    /// A day, a time or a color, which is the first of the answer's fields.
    pub pick: Option<Pick>,
    /// It is for the field of the page that is typed in, which keeps the
    /// keyboard.
    pub in_field: bool,
    pub check: Option<(SharedString, bool)>,
    /// The one that agrees is first. One without a label is OK, or Cancel.
    pub buttons: Vec<Option<SharedString>>,
}

impl Ask {
    /// It is only a list.
    pub fn is_plain(&self) -> bool {
        self.title.is_empty() && self.text.is_empty() && self.fields.is_empty()
    }
}

#[derive(Clone, Default)]
pub struct Choice {
    pub label: SharedString,
    pub value: i64,
    pub icon: Option<Icon>,
    /// Over the ones after it, and no choice itself.
    pub heading: bool,
    pub disabled: bool,
}

#[derive(Clone)]
pub struct Field {
    pub label: SharedString,
    pub value: String,
    pub secret: bool,
}

/// What the person said. Neither a button nor an option: they turned away.
pub struct Answer {
    pub button: Option<usize>,
    pub option: Option<i64>,
    pub fields: Vec<String>,
    pub check: bool,
}

/// Closing it closes Firefox: it leaves when its socket does.
pub struct Engine {
    requests: Sender<Value>,
    directory: PathBuf,
    /// How many previews were asked for: each has a file of its own.
    previews: Cell<u64>,
    /// Closed once Firefox is gone.
    running: async_channel::Receiver<()>,
}

/// The sockets of this browser, in the session's runtime directory, which is
/// the user's alone.
pub struct Sockets {
    directory: PathBuf,
}

impl Sockets {
    pub fn new() -> io::Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
        // One browser runs at a time: what is there is a dead one's.
        let directory = PathBuf::from(runtime).join("vector-origin");
        match std::fs::remove_dir_all(&directory) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        std::fs::create_dir(&directory)?;
        Ok(Self { directory })
    }

    /// The display Firefox opens its window on.
    pub fn display(&self) -> PathBuf {
        self.directory.join("wayland")
    }

    fn control(&self) -> PathBuf {
        self.directory.join("control")
    }
}

impl Engine {
    /// Starts Brave Origin on the display at `sockets`, its pages a `phone`'s
    /// or a computer's. `page_height` is the height of the page area in
    /// surface units, used to work out how much of Chromium's window is its
    /// own chrome.
    pub fn start(
        sockets: &Sockets,
        phone: bool,
        events: async_channel::Sender<Event>,
        page_height: f32,
    ) -> io::Result<Self> {
        let (child, profile, engine_version, debug_port) = launch_brave(sockets, phone)?;
        let (requests, wanted) = channel::<Value>();
        let (gone, running) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || {
                match Backend::new(
                    wanted,
                    events.clone(),
                    child,
                    profile,
                    phone,
                    page_height,
                    engine_version,
                    debug_port,
                ) {
                    Ok(mut backend) => backend.run(),
                    Err(error) => {
                        let _ = events.send_blocking(Event::Stopped);
                        eprintln!("vector-origin: Brave: {error}");
                    }
                }
                drop(gone);
            })?;
        Ok(Self {
            requests,
            directory: sockets.directory.clone(),
            previews: Cell::new(0),
            running,
        })
    }

    /// Has Brave leave, and waits until it has.
    pub async fn leave(self) {
        let Self {
            requests, running, ..
        } = self;
        drop(requests);
        let _ = running.recv().await;
    }

    /// Opens an address in a tab, or looks the words up. Makes the tab if it
    /// is new.
    pub fn load(&self, tab: &Tab, text: &str) {
        self.send(json!({
            "cmd": "load",
            "tab": tab.id,
            "text": text,
            "private": tab.private,
            "desktop": tab.desktop,
        }));
    }

    /// Has a tab ask for the pages of a computer, or of a phone.
    pub fn desktop(&self, tab: i64, on: bool) {
        self.send(json!({ "cmd": "desktop", "tab": tab, "value": on }));
    }

    /// Offers what can be done with the address of a tab's page.
    pub fn share(&self, tab: i64) {
        self.send(json!({ "cmd": "share", "tab": tab }));
    }

    /// Looks for the icon of a website shortcut: `Event::SiteIcon`.
    pub fn site_icon(&self, url: &str) {
        self.send(json!({ "cmd": "siteIcon", "url": url }));
    }

    /// Finds `text` in a tab's page: `Event::Found`. Again with the same text
    /// goes on to the next, or the one before. No text ends it.
    pub fn find(&self, tab: i64, text: &str, before: bool) {
        self.send(json!({ "cmd": "find", "tab": tab, "text": text, "before": before }));
    }

    /// The tab on screen, or none; the others rest.
    pub fn select(&self, tab: Option<i64>) {
        self.send(json!({ "cmd": "select", "tab": tab }));
    }

    pub fn close(&self, tab: i64) {
        self.send(json!({ "cmd": "close", "tab": tab }));
    }

    pub fn back(&self, tab: i64) {
        self.send(json!({ "cmd": "back", "tab": tab }));
    }

    pub fn forward(&self, tab: i64) {
        self.send(json!({ "cmd": "forward", "tab": tab }));
    }

    /// Asks for `Event::Preview`, at `scale` of the screen's resolution.
    pub fn preview(&self, tab: i64, scale: f32) {
        let number = self.previews.get();
        self.previews.set(number + 1);
        let path = self.directory.join(format!("preview-{number}"));
        self.send(json!({ "cmd": "preview", "tab": tab, "path": path, "scale": scale }));
    }

    /// Makes a tab's page a step larger or smaller, or as it is.
    pub fn zoom(&self, tab: i64, by: i32) {
        self.send(json!({ "cmd": "zoom", "tab": tab, "value": by }));
    }

    pub fn reload(&self, tab: i64) {
        self.send(json!({ "cmd": "reload", "tab": tab }));
    }

    pub fn stop(&self, tab: i64) {
        self.send(json!({ "cmd": "stop", "tab": tab }));
    }

    /// Asks for `Event::Settings`.
    pub fn ask_settings(&self) {
        self.send(json!({ "cmd": "settings" }));
    }

    /// Changes a setting; the settings come back as they are then.
    pub fn set(&self, name: &str, value: impl Into<Value>) {
        self.send(json!({ "cmd": "set", "name": name, "value": value.into() }));
    }

    /// Adds a custom search engine and makes it the default.
    pub fn add_engine(&self, name: &str, url: &str) {
        self.send(json!({ "cmd": "addEngine", "name": name, "url": url }));
    }

    /// Updates an existing custom search engine.
    pub fn edit_engine(&self, was: &str, name: &str, url: &str) {
        self.send(json!({ "cmd": "editEngine", "name": name, "url": url, "was": was }));
    }

    /// Removes a custom search engine.
    pub fn remove_engine(&self, name: &str) {
        self.send(json!({ "cmd": "removeEngine", "name": name }));
    }

    /// Shows a list with `text` in its rows, and follows it: `Event::List`.
    /// None is followed after `None`.
    pub fn list(&self, list: Option<List>, text: &str) {
        self.send(json!({ "cmd": "list", "list": list.map(List::name), "text": text }));
    }

    /// A tap on a row of the list, or on what is at its end.
    pub fn row(&self, id: i64, end: bool) {
        let action = if end { "end" } else { "open" };
        self.send(json!({ "cmd": "row", "id": id, "action": action }));
    }

    /// Makes a tab's page a bookmark, or none any more.
    pub fn star(&self, tab: i64) {
        self.send(json!({ "cmd": "star", "tab": tab }));
    }

    /// A notice's button.
    pub fn noticed(&self, id: i64) {
        self.send(json!({ "cmd": "noticed", "id": id }));
    }

    /// Nobody looks at the browser: the system shows the notice.
    pub fn alert(&self, id: i64) {
        self.send(json!({ "cmd": "alert", "id": id }));
    }

    /// A tab is closed for now, or is not after all.
    pub fn hold(&self, tab: i64, on: bool) {
        self.send(json!({ "cmd": "hold", "tab": tab, "value": on }));
    }

    /// Has the page give the screen back.
    pub fn leave_fullscreen(&self) {
        self.send(json!({ "cmd": "leaveFullscreen" }));
    }

    pub fn answer(&self, id: i64, answer: Answer) {
        self.send(json!({
            "cmd": "answer",
            "id": id,
            "button": answer.button,
            "option": answer.option,
            "fields": answer.fields,
            "check": answer.check,
        }));
    }

    /// Deletes cookies, site data, caches and history.
    pub fn clear(&self) {
        self.send(json!({ "cmd": "clear" }));
    }

    fn send(&self, request: Value) {
        let _ = self.requests.send(request);
    }
}

/// What Brave Origin says of itself: the Chromium major and the Brave release.
fn engine_version_of(program: &Path) -> Option<(String, String)> {
    let output = Command::new(program).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let token = text
        .split_whitespace()
        .rev()
        .find(|token| token.contains('.') && token.chars().any(|c| c.is_ascii_digit()))?;
    let parts: Vec<&str> = token.trim_end_matches(',').split('.').collect();
    if parts.len() >= 4 {
        Some((parts[0].to_owned(), parts[1..].join(".")))
    } else {
        Some(("159".to_owned(), token.to_owned()))
    }
}

fn release_key(release: &str) -> Vec<u64> {
    let mut parts: Vec<u64> = release
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect();
    while parts.len() < 3 {
        parts.push(0);
    }
    parts
}

struct EngineBinary {
    program: PathBuf,
    label: String,
}

/// The newest Brave Origin we have: an engine the update timer installed under
/// `/opt/vector-origin-engine`, or the system package, whichever is newer.
fn brave_program() -> io::Result<EngineBinary> {
    let mut candidates = Vec::new();
    if let Some(program) = std::env::var_os("VECTOR_ORIGIN_BRAVE") {
        candidates.push(PathBuf::from(program));
    } else if let Some(bundled) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("brave-origin/brave-origin")))
        .filter(|program| program.exists())
    {
        // A packaged Vector Origin runs the engine beside it, as Vector5 did
        // with its Firefox.
        candidates.push(bundled);
    } else {
        candidates.push(PathBuf::from("/opt/vector-origin-engine/current/brave-origin"));
        candidates.push(PathBuf::from("/usr/bin/brave-origin"));
        candidates.push(PathBuf::from("/opt/brave-origin-bin/brave-origin"));
    }
    let mut best: Option<(PathBuf, String, String, Vec<u64>)> = None;
    for candidate in &candidates {
        if !candidate.exists() {
            continue;
        }
        let (chromium, release) = engine_version_of(candidate).unwrap_or_default();
        let key = if release.is_empty() {
            Vec::new()
        } else {
            release_key(&release)
        };
        let better = best.as_ref().is_none_or(|(_, _, _, best_key)| key > *best_key);
        if better {
            best = Some((candidate.clone(), chromium, release, key));
        }
    }
    let Some((program, chromium, release, _)) = best else {
        return Err(io::Error::other("Brave Origin is not installed"));
    };
    let label = if release.is_empty() {
        "Brave Origin · Chromium 159".to_owned()
    } else if chromium.is_empty() {
        format!("Brave Origin {release}")
    } else {
        format!("Brave Origin {release} · Chromium {chromium}")
    };
    Ok(EngineBinary { program, label })
}

/// Starts Brave Origin on our private display, with an isolated profile and
/// remote debugging. The profile is marked as past Brave Origin's first-run
/// page, so the window is the normal Chromium window from the first frame.
fn launch_brave(sockets: &Sockets, _phone: bool) -> io::Result<(Child, PathBuf, String, u16)> {
    let data = data_directory()?;
    std::fs::create_dir_all(&data)?;
    let profile = data.join("brave-profile");
    std::fs::create_dir_all(&profile)?;
    let local_state = profile.join("Local State");
    let mut state: Value = std::fs::read(&local_state)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if state["brave"]["origin"]["free_tier_accepted"].as_bool() != Some(true) {
        state["brave"]["origin"]["free_tier_accepted"] = json!(true);
        std::fs::write(&local_state, serde_json::to_vec(&state)?)?;
    }
    // No Chromium translation bubble over the page: our window is the whole
    // browser interface.
    let prefs_dir = profile.join("Default");
    std::fs::create_dir_all(&prefs_dir)?;
    let prefs_path = prefs_dir.join("Preferences");
    let mut prefs: Value = std::fs::read(&prefs_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if prefs["translate"]["enabled"].as_bool() != Some(false) {
        prefs["translate"]["enabled"] = json!(false);
        std::fs::write(&prefs_path, serde_json::to_vec(&prefs)?)?;
    }
    let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));
    let engine = brave_program()?;
    let program = engine.program.clone();
    let log = std::fs::File::create(data.join("brave.log"))?;
    let log_err = log.try_clone()?;
    // A fixed local port, not 0: Chromium treats --remote-debugging-port=0
    // as an automation session and exposes navigator.webdriver = true, which
    // makes Google refuse to sign in. Pick a free port ourselves instead.
    let debug_port = {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.local_addr()?.port()
    };
    let mut command = Command::new(&program);
    command
        .arg("--ozone-platform=wayland")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--remote-debugging-port={debug_port}"))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-background-networking")
        .arg("--disable-features=Translate,TranslateUI")
        .arg("--noerrdialogs")
        .arg("--disable-infobars")
        .arg("about:blank")
        .env("WAYLAND_DISPLAY", sockets.display())
        .env("GDK_BACKEND", "wayland")
        .env("NO_AT_BRIDGE", "1")
        .env_remove("DISPLAY")
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    command
        .spawn()
        .map(|child| (child, profile, engine.label, debug_port))
        .map_err(|error| io::Error::other(format!("{}: {error}", program.display())))
}

fn devtools_path(port: u16) -> io::Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_millis(800)))?;
    stream.set_write_timeout(Some(Duration::from_millis(800)))?;
    write!(
        stream,
        "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if !line.contains(" 200") {
        return Err(io::Error::other(format!(
            "DevTools HTTP: {}",
            line.trim()
        )));
    }
    let mut length = 0usize;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::Error::other("DevTools HTTP ended early"));
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|error| io::Error::other(format!("DevTools version: {error}")))?;
    let ws = value["webSocketDebuggerUrl"]
        .as_str()
        .ok_or_else(|| io::Error::other("DevTools offered no browser socket"))?;
    let url = url::Url::parse(ws).map_err(io::Error::other)?;
    Ok(url.path().to_owned())
}

fn connect_browser(child: &mut Child, port: u16) -> io::Result<Cdp> {
    let start = Instant::now();
    loop {
        if let Ok(path) = devtools_path(port)
            && let Ok(cdp) = Cdp::connect(port, &path)
        {
            return Ok(cdp);
        }
        if let Some(status) = child.try_wait()? {
            return Err(io::Error::other(format!(
                "Brave left before DevTools was ready: {status}"
            )));
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("Brave did not open DevTools in time"));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

const MOBILE_UA: &str = "Mozilla/5.0 (Linux; Android 16; Pixel 7 Pro) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Mobile Safari/537.36";
const DESKTOP_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";
const SCROLL_JS: &str = r#"
(() => {
  const css = `
    ::-webkit-scrollbar { width: 4px !important; height: 4px !important; background: transparent !important; }
    ::-webkit-scrollbar-thumb { background: rgba(128, 128, 128, 0.45) !important; border-radius: 4px !important; }
    ::-webkit-scrollbar-track { background: transparent !important; }
    ::-webkit-scrollbar-corner { background: transparent !important; }
    html { scrollbar-width: thin; scrollbar-color: rgba(128, 128, 128, 0.45) transparent; }
  `;
  const addStyle = () => {
    if (!document.documentElement || document.getElementById('__denial_css')) return;
    const style = document.createElement('style');
    style.id = '__denial_css';
    style.textContent = css;
    (document.head || document.documentElement).appendChild(style);
  };
  if (document.documentElement) addStyle();
  document.addEventListener('DOMContentLoaded', addStyle, { once: true });

  let last = window.scrollY || 0;
  let away = false;
  const announce = (now) => {
    if (now !== away) {
      away = now;
      if (window.__denial) {
        window.__denial(JSON.stringify({ event: 'scroll', away }));
      }
    }
  };
  // Tell the window where a fresh document is: at its top the bar belongs on
  // screen, even when the previous page left it hidden.
  const syncScroll = () => {
    last = window.scrollY || 0;
    announce(last > 40);
  };
  if (document.readyState === 'loading') {
    announce(false);
    document.addEventListener('DOMContentLoaded', syncScroll, { once: true });
  } else {
    syncScroll();
  }
  window.addEventListener('pageshow', syncScroll);
  window.addEventListener('scroll', () => {
    if (window.top !== window) return;
    const y = window.scrollY || 0;
    const d = y - last;
    if (Math.abs(d) < 8) return;
    last = y;
    let now = d > 0 && y > 40;
    announce(now);
  }, { passive: true });

  // An immersive page with a viewport-filling video or canvas (Shorts,
  // reels, a full-screen player or map) should lay out in the room below our
  // bar rather than extending below the screen edge.
  let lastFit = null;
  const measureFit = () => {
    const vw = window.innerWidth || 1;
    const vh = window.innerHeight || 1;
    let seen = 0;
    for (const el of document.querySelectorAll('video, canvas')) {
      if (++seen > 8) break;
      const r = el.getBoundingClientRect();
      if (r.width >= vw * 0.65 && r.height >= vh * 0.55) return true;
    }
    return false;
  };
  const reportFit = () => {
    if (window.top !== window) return;
    const fit = measureFit();
    if (fit === lastFit || !window.__denial) return;
    lastFit = fit;
    window.__denial(JSON.stringify({ event: 'fit', fit }));
  };
  document.addEventListener('DOMContentLoaded', reportFit, { once: true });
  window.addEventListener('load', reportFit, { once: true });
  window.addEventListener('resize', reportFit, { passive: true });
  // Look again while late media appears, then settle to a cheap periodic
  // check; checking layout of every video/canvas on a busy feed is not free.
  for (const ms of [120, 320, 750, 1600, 3200]) setTimeout(reportFit, ms);
  setInterval(reportFit, 2000);

  // A site entering fullscreen (a video, a game, an image viewer) becomes
  // our window's fullscreen too; the browser's own chrome is gone.
  let lastFull = null;
  const reportFull = () => {
    if (window.top !== window) return;
    const on = !!(document.fullscreenElement || document.webkitFullscreenElement);
    if (on === lastFull || !window.__denial) return;
    lastFull = on;
    window.__denial(JSON.stringify({ event: 'fullscreen', on }));
  };
  document.addEventListener('fullscreenchange', reportFull);
  document.addEventListener('webkitfullscreenchange', reportFull);
  document.addEventListener('DOMContentLoaded', reportFull, { once: true });
  window.addEventListener('load', reportFull, { once: true });
  window.addEventListener('pagehide', () => {
    if (lastFull && window.__denial) {
      lastFull = false;
      window.__denial(JSON.stringify({ event: 'fullscreen', on: false }));
    }
  });
})();
"#;

/// Chromium's Wayland screen reports a fixed landscape desktop size, while
/// its window is the phone's portrait screen. Sites that compare the window's
/// area with the screen's (YouTube's picture-in-picture detector) then believe
/// the page is in a tiny picture-in-picture window and pause playback. Keep
/// the screen metrics in step with the window they belong to.
const SCREEN_JS: &str = r#"
(() => {
  // YouTube's picture-in-picture heuristic compares the window area with the
  // screen area. Chromium's Wayland screen here reports a bogus desktop size,
  // so only on YouTube do we make the screen follow the window. Keep this off
  // Google's sign-in pages (and other sites): Google's anti-automation check
  // notices a replaced Screen.prototype and rejects sign-in.
  try {
    const host = location.hostname.toLowerCase();
    const video = host === 'youtube.com' || host.endsWith('.youtube.com')
      || host === 'youtu.be' || host.endsWith('.youtu.be');
    if (video) {
      const width = () => Math.round(Math.max(window.innerWidth || 0, window.outerWidth || 0));
      const height = () => Math.round(Math.max(window.innerHeight || 0, window.outerHeight || 0));
      const props = {
        width,
        height,
        availWidth: width,
        availHeight: height,
        availLeft: () => 0,
        availTop: () => 0,
      };
      for (const [key, get] of Object.entries(props)) {
        try {
          Object.defineProperty(Screen.prototype, key, {
            configurable: true,
            enumerable: true,
            get,
          });
        } catch {}
      }
    }
  } catch {}
})();
"#;


struct KnownTarget {
    id: String,
    title: String,
    url: String,
    tab: Option<i64>,
    session: Option<String>,
    attaching: bool,
    enabled: bool,
    main_frame: Option<String>,
    loading: bool,
    desktop: bool,
    can_back: bool,
    can_forward: bool,
    dialog: Option<i64>,
}

struct HistoryRetry {
    at: Instant,
    tries: u8,
    session: String,
    tab: i64,
    url: String,
}

#[derive(Clone)]
struct SavedPage {
    url: String,
    title: String,
    at: u64,
}

#[derive(Clone)]
struct SavedPassword {
    site: String,
    username: String,
    password: String,
}

#[derive(Clone)]
struct DownloadRecord {
    guid: String,
    name: String,
    url: String,
    path: String,
    received: u64,
    total: u64,
    state: String,
}

#[derive(Clone)]
enum ListAction {
    None,
    Bookmark { index: usize },
    History { index: usize },
    Password { index: usize },
    Download { index: usize },
    Extension { url: String },
}

enum PendingAnswer {
    JsDialog { session: String },
    BookmarkMenu { index: usize, url: String, title: String },
    BookmarkRename { index: usize },
    SavePassword { site: String, username: String, password: String },
}

enum Pending {
    InitialTargets,
    CreatedTab { tab: i64 },
    Attach { target: String, tab: Option<i64> },
    HistoryForLocation { tab: i64, url: String, session: String, tries: u8 },
    HistoryMove { tab: i64, forward: bool },
    Screenshot { tab: i64, path: PathBuf },
    EvalFind { tab: i64 },
    ChromeProbe,
}

#[derive(Clone)]
struct SearchEngineState {
    name: String,
    /// None for one built in; the template for a custom one.
    url: Option<String>,
}

struct SettingsState {
    engines: Vec<SearchEngineState>,
    engine: String,
    strict: bool,
    https_only: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            engines: [
                ("Google", None),
                ("Brave Search", None),
                ("DuckDuckGo", None),
                ("Bing", None),
            ]
            .into_iter()
            .map(|(name, url)| SearchEngineState {
                name: name.to_owned(),
                url: url.map(str::to_owned),
            })
            .collect(),
            engine: "Google".to_owned(),
            strict: false,
            https_only: false,
        }
    }
}

impl SettingsState {
    fn load(data_dir: &Path) -> Self {
        let mut settings = Self::default();
        let Ok(text) = std::fs::read_to_string(data_dir.join("settings.json")) else {
            return settings;
        };
        let Ok(saved) = serde_json::from_str::<Value>(&text) else {
            return settings;
        };
        if let Some(custom) = saved["engines"].as_array() {
            for engine in custom {
                let (Some(name), Some(url)) = (engine["name"].as_str(), engine["url"].as_str()) else {
                    continue;
                };
                if engine["custom"] == true && !name.trim().is_empty() && url.contains("%s") {
                    settings.engines.push(SearchEngineState {
                        name: name.to_owned(),
                        url: Some(url.to_owned()),
                    });
                }
            }
        }
        if let Some(engine) = saved["engine"].as_str()
            && settings.engines.iter().any(|entry| entry.name == engine)
        {
            settings.engine = engine.to_owned();
        }
        settings.strict = saved["strict"].as_bool().unwrap_or(false);
        settings.https_only = saved["httpsOnly"].as_bool().unwrap_or(false);
        settings
    }

    fn save(&self, data_dir: &Path) {
        let custom: Vec<Value> = self
            .engines
            .iter()
            .filter(|entry| entry.url.is_some())
            .map(|entry| {
                json!({
                    "custom": true,
                    "name": entry.name,
                    "url": entry.url,
                })
            })
            .collect();
        let value = json!({
            "engines": custom,
            "engine": self.engine,
            "strict": self.strict,
            "httpsOnly": self.https_only,
        });
        let _ = std::fs::write(
            data_dir.join("settings.json"),
            serde_json::to_string_pretty(&value).unwrap_or_default(),
        );
    }

    fn template(&self) -> &str {
        let Some(entry) = self.engines.iter().find(|entry| entry.name == self.engine) else {
            return "https://www.google.com/search?q=%s";
        };
        match entry.url.as_deref() {
            Some(url) => url,
            None => match self.engine.as_str() {
                "Brave Search" => "https://search.brave.com/search?q=%s",
                "DuckDuckGo" => "https://duckduckgo.com/?q=%s",
                "Bing" => "https://www.bing.com/search?q=%s",
                _ => "https://www.google.com/search?q=%s",
            },
        }
    }
}

/// Finds a website's icon over HTTPS: its touch icon, or its favicon, made
/// small enough to keep with a shortcut.
fn fetch_site_icon(url: &str) -> Option<(Vec<u8>, bool)> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let origin = match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    };
    let candidates = [
        ("/apple-touch-icon.png", false),
        ("/apple-touch-icon-precomposed.png", false),
        ("/favicon.ico", true),
    ];
    for (path, inset) in candidates {
        let fetched = Command::new("curl")
            .args([
                "-fsSL", "--max-time", "8", "--max-filesize", "2097152",
                "-A", MOBILE_UA,
            ])
            .arg(format!("{origin}{path}"))
            .stderr(Stdio::null())
            .output();
        let Ok(output) = fetched else { continue };
        if !output.status.success() || output.stdout.is_empty() {
            continue;
        }
        let Ok(image) = image::load_from_memory(&output.stdout) else {
            continue;
        };
        let resized = image.resize(128, 128, image::imageops::FilterType::Lanczos3);
        let mut png = Vec::new();
        if resized
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .is_ok()
            && !png.is_empty()
        {
            return Some((png, inset));
        }
    }
    None
}

struct Backend {
    cdp: Cdp,
    child: Child,
    wanted: Receiver<Value>,
    events: async_channel::Sender<Event>,
    phone: bool,
    page_height: f32,
    targets: HashMap<String, KnownTarget>,
    tabs: HashMap<i64, String>,
    sessions: HashMap<String, String>,
    unbound: VecDeque<String>,
    creating: VecDeque<i64>,
    pending: HashMap<i64, Pending>,
    history_retries: Vec<HistoryRetry>,
    waiting: Vec<Value>,
    pending_nav: HashMap<i64, String>,
    tab_desktop: HashMap<i64, bool>,
    tab_private: HashMap<i64, bool>,
    closing: HashSet<String>,
    next_negative: i64,
    next_ask: i64,
    asks: HashMap<i64, PendingAnswer>,
    engine_version: String,
    settings: SettingsState,
    chrome_probed: bool,
    chrome_sent: bool,
    active_tab: Option<i64>,
    shown_due: Vec<(Instant, i64)>,
    initial_done: bool,
    data_dir: PathBuf,
    downloads_dir: PathBuf,
    bookmarks: Vec<SavedPage>,
    history: Vec<SavedPage>,
    passwords: Vec<SavedPassword>,
    downloads: Vec<DownloadRecord>,
    listed: Option<List>,
    list_text: String,
    list_items: Vec<ListAction>,
}


/// A manifest string with `__MSG_key__` placeholders looked up in the
/// extension's default locale, as Chromium itself displays them.
fn localized(folder: &Path, manifest: &Value, raw: &str) -> String {
    let Some(key) = raw
        .strip_prefix("__MSG_")
        .and_then(|rest| rest.strip_suffix("__"))
    else {
        return raw.to_owned();
    };
    let locale = manifest["default_locale"].as_str().unwrap_or("en");
    for name in [locale, "en", "en_US"] {
        let path = folder.join("_locales").join(name).join("messages.json");
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(messages) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if let Some(text) = messages
            .get(key)
            .and_then(|entry| entry["message"].as_str())
        {
            return text.to_owned();
        }
        if let Some(found) = messages.as_object().and_then(|map| {
            map.iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .and_then(|(_, entry)| entry["message"].as_str())
        }) {
            return found.to_owned();
        }
    }
    manifest["short_name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or(raw)
        .to_owned()
}

fn save_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, serde_json::to_vec(value).unwrap_or_default());
}

fn save_json_private(path: &Path, value: &Value) {
    save_json(path, value);
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

fn load_bookmarks(path: &Path) -> Vec<SavedPage> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let Ok(rows) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    rows.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(SavedPage {
                url: row["url"].as_str()?.to_owned(),
                title: row["title"].as_str().unwrap_or_default().to_owned(),
                at: 0,
            })
        })
        .collect()
}

fn load_history(path: &Path) -> Vec<SavedPage> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let Ok(rows) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    rows.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(SavedPage {
                url: row["url"].as_str()?.to_owned(),
                title: row["title"].as_str().unwrap_or_default().to_owned(),
                at: row["at"].as_u64().unwrap_or(0),
            })
        })
        .collect()
}

fn load_passwords(path: &Path) -> Vec<SavedPassword> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let Ok(rows) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    rows.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(SavedPassword {
                site: row["site"].as_str()?.to_owned(),
                username: row["username"].as_str().unwrap_or_default().to_owned(),
                password: row["password"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

fn short_address(url: &str) -> String {
    let mut text = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    text = text.strip_prefix("www.").unwrap_or(text);
    text.trim_end_matches('/').to_owned()
}

impl Backend {
    fn new(
        wanted: Receiver<Value>,
        events: async_channel::Sender<Event>,
        mut child: Child,
        profile: PathBuf,
        phone: bool,
        page_height: f32,
        engine_version: String,
        debug_port: u16,
    ) -> io::Result<Self> {
        let cdp = match connect_browser(&mut child, debug_port) {
            Ok(cdp) => cdp,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let data_dir = profile
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let _ = std::fs::create_dir_all(&data_dir);
        let bookmarks = load_bookmarks(&data_dir.join("bookmarks.json"));
        let history = load_history(&data_dir.join("history.json"));
        let passwords = load_passwords(&data_dir.join("passwords.json"));
        let downloads_dir = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.clone())
            .join("Downloads");
        let _ = std::fs::create_dir_all(&downloads_dir);
        let mut backend = Self {
            cdp,
            child,
            wanted,
            events,
            phone,
            page_height,
            targets: HashMap::new(),
            tabs: HashMap::new(),
            sessions: HashMap::new(),
            unbound: VecDeque::new(),
            creating: VecDeque::new(),
            pending: HashMap::new(),
            history_retries: Vec::new(),
            waiting: Vec::new(),
            pending_nav: HashMap::new(),
            tab_desktop: HashMap::new(),
            tab_private: HashMap::new(),
            closing: HashSet::new(),
            next_negative: -1,
            next_ask: 1,
            asks: HashMap::new(),
            engine_version,
            settings: SettingsState::load(&data_dir),
            chrome_probed: false,
            chrome_sent: false,
            active_tab: None,
            shown_due: Vec::new(),
            initial_done: false,
            data_dir,
            downloads_dir,
            bookmarks,
            history,
            passwords,
            downloads: Vec::new(),
            listed: None,
            list_text: String::new(),
            list_items: Vec::new(),
        };
        let _ = backend.cdp.send(
            "Browser.setDownloadBehavior",
            json!({
                "behavior": "allow",
                "downloadPath": backend.downloads_dir.to_string_lossy(),
                "eventsEnabled": true,
            }),
            None,
        );
        if let Ok(id) = backend.cdp.send("Target.getTargets", json!({}), None) {
            backend.pending.insert(id, Pending::InitialTargets);
        }
        Ok(backend)
    }

    fn send_cmd(&mut self, method: &str, params: Value, session: Option<&str>) -> Option<i64> {
        match self.cdp.send(method, params, session) {
            Ok(id) => Some(id),
            Err(error) => {
                eprintln!("vector-origin: CDP {method}: {error}");
                None
            }
        }
    }

    fn run(mut self) {
        loop {
            loop {
                match self.wanted.try_recv() {
                    Ok(request) => {
                        if self.initial_done {
                            self.command(request);
                        } else {
                            self.waiting.push(request);
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        self.shutdown();
                        return;
                    }
                }
            }
            let timeout = if self.shown_due.is_empty() {
                Duration::from_millis(20)
            } else {
                Duration::from_millis(4)
            };
            if let Some(message) = self.cdp.try_recv(timeout) {
                self.message(message);
            }
            let now = Instant::now();
            let mut retries = Vec::new();
            self.history_retries.retain(|retry| {
                if retry.at <= now {
                    retries.push((retry.session.clone(), retry.tab, retry.url.clone(), retry.tries));
                    false
                } else {
                    true
                }
            });
            for (session, tab, url, tries) in retries {
                if let Some(id) = self.send_cmd("Page.getNavigationHistory", json!({}), Some(&session)) {
                    self.pending.insert(id, Pending::HistoryForLocation { tab, url, session, tries });
                }
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                eprintln!("vector-origin: Brave left: {status}");
                let _ = self.events.send_blocking(Event::Stopped);
                return;
            }
            let now = Instant::now();
            let mut due = Vec::new();
            self.shown_due.retain(|(at, tab)| {
                if *at <= now {
                    due.push(*tab);
                    false
                } else {
                    true
                }
            });
            for tab in due {
                if self.active_tab == Some(tab) {
                    let _ = self.events.send_blocking(Event::Shown(tab));
                }
            }
        }
    }

    fn shutdown(&mut self) {
        // Ask Chromium to put its profile down cleanly, then make sure it is
        // gone before telling the window it may close.
        let _ = self.cdp.send("Browser.close", json!({}), None);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = self.events.send_blocking(Event::Stopped);
    }

    fn send_event(&mut self, event: Event) {
        let mut extra = Vec::new();
        match &event {
            Event::Location { tab, url, .. } => {
                if url.starts_with("http://") || url.starts_with("https://") {
                    let title = self
                        .tabs
                        .get(tab)
                        .and_then(|target| self.targets.get(target))
                        .map(|target| target.title.clone())
                        .unwrap_or_default();
                    if !self.tab_private.get(tab).copied().unwrap_or(false) {
                        self.record_visit(url, &title);
                    }
                    let on = self.bookmark_index(url).is_some();
                    extra.push(Event::Starred { tab: *tab, on });
                }
            }
            Event::Title { tab, title } => {
                if let Some(url) = self
                    .tabs
                    .get(tab)
                    .and_then(|target| self.targets.get(target))
                    .map(|target| target.url.clone())
                {
                    self.update_history_title(&url, title);
                }
            }
            _ => {}
        }
        let _ = self.events.send_blocking(event);
        for event in extra {
            let _ = self.events.send_blocking(event);
        }
    }

    fn bookmark_index(&self, url: &str) -> Option<usize> {
        self.bookmarks.iter().position(|page| page.url == url)
    }

    fn record_visit(&mut self, url: &str, title: &str) {
        if self.tab_history_private(url) {
            return;
        }
        let entry = SavedPage {
            url: url.to_owned(),
            title: title.to_owned(),
            at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|t| t.as_secs())
                .unwrap_or(0),
        };
        self.history.retain(|page| page.url != url);
        self.history.insert(0, entry);
        self.history.truncate(500);
        self.save_history();
    }

    fn tab_history_private(&self, _url: &str) -> bool {
        // A private tab is checked by its target in session_event; this hook
        // stays false for now and private visits are filtered there.
        false
    }

    fn update_history_title(&mut self, url: &str, title: &str) {
        if title.is_empty() {
            return;
        }
        if let Some(page) = self.history.iter_mut().find(|page| page.url == url) {
            if page.title != title {
                page.title = title.to_owned();
                self.save_history();
            }
        }
        if let Some(page) = self.bookmarks.iter_mut().find(|page| page.url == url) {
            if page.title.is_empty() {
                page.title = title.to_owned();
                self.save_bookmarks();
            }
        }
    }

    fn save_bookmarks(&self) {
        let rows: Vec<Value> = self
            .bookmarks
            .iter()
            .map(|page| json!({ "url": page.url, "title": page.title }))
            .collect();
        save_json(&self.data_dir.join("bookmarks.json"), &Value::Array(rows));
    }

    fn save_history(&self) {
        let rows: Vec<Value> = self
            .history
            .iter()
            .map(|page| json!({ "url": page.url, "title": page.title, "at": page.at }))
            .collect();
        save_json(&self.data_dir.join("history.json"), &Value::Array(rows));
    }

    fn save_passwords(&self) {
        let rows: Vec<Value> = self
            .passwords
            .iter()
            .map(|entry| {
                json!({
                    "site": entry.site,
                    "username": entry.username,
                    "password": entry.password,
                })
            })
            .collect();
        save_json_private(&self.data_dir.join("passwords.json"), &Value::Array(rows));
    }

    fn refresh_list(&mut self) {
        if let Some(list) = self.listed {
            let text = self.list_text.clone();
            self.send_list(list, &text);
        }
    }

    fn new_document_script(&self) -> String {
        let creds: Vec<Value> = self
            .passwords
            .iter()
            .map(|entry| {
                json!({
                    "site": entry.site,
                    "username": entry.username,
                    "password": entry.password,
                })
            })
            .collect();
        let creds = serde_json::to_string(&creds).unwrap_or_else(|_| "[]".into());
        let autofill = format!(
            r#"
(() => {{
  const creds = {creds};
  const fill = () => {{
    const pw = document.querySelector('input[type=password]');
    if (!pw) return;
    const host = location.hostname;
    const entry = creds.find(c => host === c.site || host.endsWith('.' + c.site));
    if (!entry) return;
    const form = pw.form || document;
    const user = form.querySelector('input[type=text], input[type=email], input[type=tel], input:not([type])');
    if (user && !user.value) {{
      user.value = entry.username;
      user.dispatchEvent(new Event('input', {{ bubbles: true }}));
    }}
    if (!pw.value) {{
      pw.value = entry.password;
      pw.dispatchEvent(new Event('input', {{ bubbles: true }}));
    }}
  }};
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', fill, {{ once: true }});
  else fill();
  setTimeout(fill, 700);
  document.addEventListener('submit', () => {{
    const pw = document.querySelector('input[type=password]');
    if (!pw || !pw.value) return;
    const form = pw.form || pw.closest('form') || document;
    const user = form.querySelector('input[type=text], input[type=email], input[type=tel], input:not([type])');
    if (window.__denial) window.__denial(JSON.stringify({{
      event: 'login',
      site: location.hostname,
      username: user ? user.value : '',
      password: pw.value
    }}));
  }}, true);
}})();
"#
        );
        format!("{SCREEN_JS}
{SCROLL_JS}
{autofill}")
    }

    fn send_list(&mut self, list: List, text: &str) {
        let query = text.trim().to_lowercase();
        let matches = |a: &str, b: &str| {
            query.is_empty()
                || a.to_lowercase().contains(&query)
                || b.to_lowercase().contains(&query)
        };
        let mut rows = Vec::new();
        let mut actions = Vec::new();
        match list {
            List::Bookmarks => {
                for (index, page) in self.bookmarks.iter().enumerate() {
                    let title = if page.title.trim().is_empty() {
                        short_address(&page.url)
                    } else {
                        page.title.clone()
                    };
                    let detail = short_address(&page.url);
                    if !matches(&title, &detail) {
                        continue;
                    }
                    rows.push(Entry {
                        id: rows.len() as i64,
                        title: title.into(),
                        detail: detail.into(),
                        icon: Some(Icon::Star),
                        end: Some(Icon::More),
                        progress: None,
                        heading: false,
                    });
                    actions.push(ListAction::Bookmark { index });
                }
            }
            List::History => {
                let mut body = Vec::new();
                for (index, page) in self.history.iter().enumerate() {
                    let title = if page.title.trim().is_empty() {
                        short_address(&page.url)
                    } else {
                        page.title.clone()
                    };
                    let detail = short_address(&page.url);
                    if !matches(&title, &detail) {
                        continue;
                    }
                    body.push((
                        Entry {
                            id: 0,
                            title: title.into(),
                            detail: detail.into(),
                            icon: Some(Icon::Recent),
                            end: Some(Icon::Close),
                            progress: None,
                            heading: false,
                        },
                        ListAction::History { index },
                    ));
                }
                if !body.is_empty() {
                    rows.push(Entry {
                        id: 0,
                        title: SharedString::from("Recent"),
                        detail: SharedString::default(),
                        icon: None,
                        end: None,
                        progress: None,
                        heading: true,
                    });
                    actions.push(ListAction::None);
                    for (entry, action) in body {
                        rows.push(Entry {
                            id: rows.len() as i64,
                            ..entry
                        });
                        actions.push(action);
                    }
                }
            }
            List::Downloads => {
                for (index, download) in self.downloads.iter().enumerate() {
                    let state = match download.state.as_str() {
                        "completed" => "Downloaded",
                        "canceled" => "Canceled",
                        _ => "Downloading",
                    };
                    let detail = format!("{state} · {}", short_address(&download.url));
                    if !matches(&download.name, &detail) {
                        continue;
                    }
                    let progress = if download.total > 0 && download.state == "inProgress" {
                        Some((download.received as f32 / download.total as f32).clamp(0.0, 1.0))
                    } else {
                        None
                    };
                    rows.push(Entry {
                        id: rows.len() as i64,
                        title: download.name.clone().into(),
                        detail: detail.into(),
                        icon: Some(Icon::File),
                        end: Some(Icon::Close),
                        progress,
                        heading: false,
                    });
                    actions.push(ListAction::Download { index });
                }
            }
            List::Passwords => {
                for (index, entry) in self.passwords.iter().enumerate() {
                    if !matches(&entry.site, &entry.username) {
                        continue;
                    }
                    rows.push(Entry {
                        id: rows.len() as i64,
                        title: entry.site.clone().into(),
                        detail: entry.username.clone().into(),
                        icon: Some(Icon::Key),
                        end: Some(Icon::Close),
                        progress: None,
                        heading: false,
                    });
                    actions.push(ListAction::Password { index });
                }
            }
            List::Extensions => {
                // Chromium user extensions installed in the profile.
                let root = self.data_dir.join("brave-profile/Default/Extensions");
                let mut found = Vec::new();
                if let Ok(dirs) = std::fs::read_dir(&root) {
                    for dir in dirs.flatten() {
                        if !dir.file_type().is_ok_and(|t| t.is_dir()) {
                            continue;
                        }
                        let id = dir.file_name().to_string_lossy().into_owned();
                        if let Ok(versions) = std::fs::read_dir(dir.path()) {
                            for version in versions.flatten() {
                                let folder = version.path();
                                let manifest = folder.join("manifest.json");
                                let Ok(bytes) = std::fs::read(&manifest) else {
                                    continue;
                                };
                                let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
                                    continue;
                                };
                                let raw = value["name"].as_str().unwrap_or("Extension").to_owned();
                                let name = localized(&folder, &value, &raw);
                                let version = value["version"].as_str().unwrap_or("").to_owned();
                                let page = value["action"]["default_popup"]
                                    .as_str()
                                    .or_else(|| value["browser_action"]["default_popup"].as_str())
                                    .or_else(|| value["options_ui"]["page"].as_str())
                                    .or_else(|| value["options_page"].as_str());
                                let url = match page {
                                    Some(page) => format!(
                                        "chrome-extension://{id}/{}",
                                        page.trim_start_matches('/')
                                    ),
                                    None => format!("chrome://extensions/?id={id}"),
                                };
                                found.push((name, version, url));
                                break;
                            }
                        }
                    }
                }
                for (name, version, url) in found {
                    if !matches(&name, &version) {
                        continue;
                    }
                    rows.push(Entry {
                        id: rows.len() as i64,
                        title: name.into(),
                        detail: version.into(),
                        icon: Some(Icon::Extension),
                        end: None,
                        progress: None,
                        heading: false,
                    });
                    actions.push(ListAction::Extension { url });
                }
            }
        }
        self.listed = Some(list);
        self.list_text = text.to_owned();
        self.list_items = actions;
        self.send_event(Event::List(list, rows));
    }

    fn attach_target(&mut self, target_id: &str, tab: Option<i64>) {
        if let Some(tab) = tab {
            if self.tabs.contains_key(&tab) && self.tabs.get(&tab).map(String::as_str) != Some(target_id) {
                return;
            }
            self.bind_tab(tab, target_id.to_owned());
        }
        let Some(target) = self.targets.get_mut(target_id) else {
            return;
        };
        if let Some(tab) = tab {
            target.tab = Some(tab);
        }
        if target.session.is_some() {
            if let Some(tab) = tab {
                self.flush_nav(tab);
            }
            return;
        }
        if target.attaching {
            return;
        }
        target.attaching = true;
        let Some(id) = self.send_cmd(
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
            None,
        ) else {
            return;
        };
        self.pending.insert(
            id,
            Pending::Attach {
                target: target_id.to_owned(),
                tab,
            },
        );
    }

    fn add_target(&mut self, info: &Value, tab: Option<i64>) -> Option<String> {
        let target_id = info["targetId"].as_str()?.to_owned();
        if info["type"].as_str() != Some("page") {
            return None;
        }
        if !self.targets.contains_key(&target_id) {
            self.targets.insert(
                target_id.clone(),
                KnownTarget {
                    id: target_id.clone(),
                    title: info["title"].as_str().unwrap_or_default().to_owned(),
                    url: info["url"].as_str().unwrap_or_default().to_owned(),
                    tab,
                    session: None,
                    attaching: false,
                    enabled: false,
                    main_frame: None,
                    loading: false,
                    desktop: false,
                    can_back: false,
                    can_forward: false,
                    dialog: None,
                },
            );
        }
        if let Some(tab) = tab {
            self.bind_tab(tab, target_id.clone());
        }
        self.attach_target(&target_id, tab);
        Some(target_id)
    }

    fn bind_tab(&mut self, tab: i64, target_id: String) {
        if let Some(old) = self.tabs.remove(&tab)
            && old != target_id
            && let Some(target) = self.targets.get_mut(&old)
            && target.tab == Some(tab)
        {
            target.tab = None;
        }
        self.tabs.insert(tab, target_id.clone());
        self.unbound.retain(|id| id != &target_id);
        if let Some(target) = self.targets.get_mut(&target_id) {
            target.tab = Some(tab);
        }
        self.flush_nav(tab);
    }

    fn flush_nav(&mut self, tab: i64) {
        let Some(url) = self.pending_nav.remove(&tab) else {
            return;
        };
        let Some(target_id) = self.tabs.get(&tab).cloned() else {
            self.pending_nav.insert(tab, url);
            return;
        };
        let Some(session) = self.targets.get(&target_id).and_then(|t| t.session.clone()) else {
            self.pending_nav.insert(tab, url);
            return;
        };
        let desktop = self.tab_desktop.get(&tab).copied().unwrap_or(false);
        if let Some(target) = self.targets.get_mut(&target_id) {
            target.desktop = desktop;
        }
        self.send_user_agent(&session, desktop);
        self.send_cmd(
            "Page.navigate",
            json!({ "url": url }),
            Some(&session),
        );
    }

    fn send_user_agent(&mut self, session: &str, desktop: bool) {
        let mobile = self.phone && !desktop;
        let ua = if mobile { MOBILE_UA } else { DESKTOP_UA };
        let brands = json!([
            { "brand": "Not_A Brand", "version": "24" },
            { "brand": "Chromium", "version": "159" },
            { "brand": "Google Chrome", "version": "159" }
        ]);
        let full_versions = json!([
            { "brand": "Not_A Brand", "version": "24.0.0.0" },
            { "brand": "Chromium", "version": "159.0.0.0" },
            { "brand": "Google Chrome", "version": "159.0.0.0" }
        ]);
        let metadata = if mobile {
            json!({
                "brands": brands,
                "fullVersionList": full_versions,
                "fullVersion": "159.0.0.0",
                "platform": "Android",
                "platformVersion": "16",
                "architecture": "",
                "model": "Pixel 7 Pro",
                "mobile": true,
                "bitness": "",
                "wow64": false
            })
        } else {
            json!({
                "brands": brands,
                "fullVersionList": full_versions,
                "fullVersion": "159.0.0.0",
                "platform": "Linux",
                "platformVersion": "",
                "architecture": "x86_64",
                "model": "",
                "mobile": false,
                "bitness": "64",
                "wow64": false
            })
        };
        self.send_cmd(
            "Emulation.setUserAgentOverride",
            json!({
                "userAgent": ua,
                "acceptLanguage": "en-US,en;q=0.9",
                "platform": if mobile { "Linux armv8l" } else { "Linux x86_64" },
                "userAgentMetadata": metadata
            }),
            Some(session),
        );
        if mobile {
            self.send_cmd(
                "Emulation.setTouchEmulationEnabled",
                json!({ "enabled": true, "maxTouchPoints": 5 }),
                Some(session),
            );
        }
    }

    fn enable_session(&mut self, session: &str, target_id: &str) {
        let desktop = self.targets.get(target_id).map(|t| t.desktop).unwrap_or(false);
        let _ = desktop;
        self.send_cmd("Page.enable", json!({}), Some(session));
        self.send_cmd("Runtime.enable", json!({}), Some(session));
        self.send_cmd("Network.enable", json!({}), Some(session));
        self.send_cmd("Runtime.addBinding", json!({ "name": "__denial" }), Some(session));
        let script = self.new_document_script();
        self.send_cmd(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": script }),
            Some(session),
        );
        self.send_user_agent(session, false);
        if let Some(target) = self.targets.get_mut(target_id) {
            target.enabled = true;
        }
        if !self.chrome_probed {
            self.chrome_probed = true;
            if let Some(id) = self.send_cmd(
                "Runtime.evaluate",
                json!({ "expression": "window.innerHeight", "returnByValue": true }),
                Some(session),
            ) {
                self.pending.insert(id, Pending::ChromeProbe);
            }
        }
    }

    fn resolve_url(&self, text: &str) -> (String, bool) {
        let text = text.trim();
        if text.is_empty() {
            return ("about:blank".into(), false);
        }
        if let Ok(url) = url::Url::parse(text) {
            if matches!(
                url.scheme(),
                "http" | "https" | "file" | "about" | "data" | "ftp"
                    | "chrome-extension" | "chrome" | "brave"
            ) {
                return (url.to_string(), false);
            }
        }
        if !text.contains(char::is_whitespace)
            && (text.contains('.') || text.starts_with("localhost") || text.contains(':'))
        {
            if let Ok(url) = url::Url::parse(&format!("https://{text}")) {
                if url.host_str().is_some() {
                    return (url.to_string(), false);
                }
            }
        }
        let query: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
        let url = self.settings.template().replace("%s", &query);
        (url, true)
    }

    fn command(&mut self, request: Value) {
        let cmd = request["cmd"].as_str().unwrap_or_default().to_owned();
        match cmd.as_str() {
            "siteIcon" => {
                let url = request["url"].as_str().unwrap_or_default().to_owned();
                if url.is_empty() {
                    return;
                }
                let events = self.events.clone();
                std::thread::spawn(move || {
                    if let Some((png, inset)) = fetch_site_icon(&url) {
                        let _ = events.send_blocking(Event::SiteIcon { url, png, inset });
                    }
                });
            }
            "load" => {
                let tab = request["tab"].as_i64().unwrap_or(1);
                let text = request["text"].as_str().unwrap_or_default().to_owned();
                let private = request["private"] == true;
                let desktop = request["desktop"] == true;
                self.tab_private.insert(tab, private);
                self.tab_desktop.insert(tab, desktop);
                let (url, searched) = self.resolve_url(&text);
                if searched {
                    self.send_event(Event::Searched(text.clone()));
                }
                if self.tabs.contains_key(&tab) {
                    self.pending_nav.insert(tab, url);
                    self.flush_nav(tab);
                } else if let Some(target) = self.unbound.pop_front() {
                    self.bind_tab(tab, target);
                    self.pending_nav.insert(tab, url);
                    self.flush_nav(tab);
                } else {
                    self.pending_nav.insert(tab, url);
                    self.creating.push_back(tab);
                    let background = self.active_tab != Some(tab);
                    if let Some(id) = self.send_cmd(
                        "Target.createTarget",
                        json!({ "url": "about:blank", "newWindow": false, "background": background }),
                        None,
                    ) {
                        self.pending.insert(id, Pending::CreatedTab { tab });
                    }
                }
            }
            "select" => {
                let Some(tab) = request["tab"].as_i64() else {
                    return;
                };
                if !self.tabs.contains_key(&tab)
                    && let Some(target) = self.unbound.pop_front()
                {
                    self.bind_tab(tab, target);
                }
                self.active_tab = Some(tab);
                if let Some(target_id) = self.tabs.get(&tab).cloned() {
                    self.send_cmd("Target.activateTarget", json!({ "targetId": target_id }), None);
                    let when = Instant::now() + Duration::from_millis(32);
                    self.shown_due.push((when, tab));
                }
            }
            "close" => {
                let Some(tab) = request["tab"].as_i64() else {
                    return;
                };
                self.pending_nav.remove(&tab);
                self.tab_desktop.remove(&tab);
                self.tab_private.remove(&tab);
                if let Some(target_id) = self.tabs.remove(&tab) {
                    self.closing.insert(target_id.clone());
                    if let Some(target) = self.targets.get_mut(&target_id) {
                        target.tab = None;
                    }
                    self.send_cmd("Target.closeTarget", json!({ "targetId": target_id }), None);
                }
            }
            "back" | "forward" => {
                let Some(tab) = request["tab"].as_i64() else {
                    return;
                };
                let forward = cmd == "forward";
                if let Some(target_id) = self.tabs.get(&tab).cloned()
                    && let Some(session) = self.targets.get(&target_id).and_then(|t| t.session.clone())
                    && let Some(id) = self.send_cmd("Page.getNavigationHistory", json!({}), Some(&session))
                {
                    self.pending.insert(id, Pending::HistoryMove { tab, forward });
                }
            }
            "reload" | "stop" => {
                let Some(tab) = request["tab"].as_i64() else {
                    return;
                };
                if let Some(target_id) = self.tabs.get(&tab).cloned()
                    && let Some(session) = self.targets.get(&target_id).and_then(|t| t.session.clone())
                {
                    if cmd == "reload" {
                        self.send_cmd("Page.reload", json!({ "ignoreCache": false }), Some(&session));
                    } else {
                        self.send_cmd("Page.stopLoading", json!({}), Some(&session));
                    }
                }
            }
            "preview" => {
                let Some(tab) = request["tab"].as_i64() else {
                    return;
                };
                let path = PathBuf::from(request["path"].as_str().unwrap_or_default());
                if let Some(target_id) = self.tabs.get(&tab).cloned()
                    && let Some(session) = self.targets.get(&target_id).and_then(|t| t.session.clone())
                    && let Some(id) = self.send_cmd(
                        "Page.captureScreenshot",
                        json!({ "format": "jpeg", "quality": 72, "fromSurface": true, "captureBeyondViewport": false }),
                        Some(&session),
                    )
                {
                    self.pending.insert(id, Pending::Screenshot { tab, path });
                }
            }
            "find" => {
                let Some(tab) = request["tab"].as_i64() else {
                    return;
                };
                let text = request["text"].as_str().unwrap_or_default();
                if text.is_empty() {
                    return;
                }
                let before = request["before"] == true;
                if let Some(target_id) = self.tabs.get(&tab).cloned()
                    && let Some(session) = self.targets.get(&target_id).and_then(|t| t.session.clone())
                {
                    let expression = format!(
                        "window.find({}, false, {}, true)",
                        serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into()),
                        before
                    );
                    if let Some(id) = self.send_cmd(
                        "Runtime.evaluate",
                        json!({ "expression": expression, "returnByValue": true }),
                        Some(&session),
                    ) {
                        self.pending.insert(id, Pending::EvalFind { tab });
                    }
                }
            }
            "desktop" => {
                let Some(tab) = request["tab"].as_i64() else {
                    return;
                };
                let on = request["value"] == true;
                self.tab_desktop.insert(tab, on);
                if let Some(target_id) = self.tabs.get(&tab).cloned()
                    && let Some(session) = self.targets.get(&target_id).and_then(|t| t.session.clone())
                {
                    if let Some(target) = self.targets.get_mut(&target_id) {
                        target.desktop = on;
                    }
                    self.send_user_agent(&session, on);
                    self.send_cmd("Page.reload", json!({ "ignoreCache": false }), Some(&session));
                }
            }
            "star" => {
                let Some(tab) = request["tab"].as_i64() else {
                    return;
                };
                let Some((url, title)) = self.tabs.get(&tab).and_then(|target_id| {
                    self.targets
                        .get(target_id)
                        .map(|target| (target.url.clone(), target.title.clone()))
                }) else {
                    return;
                };
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return;
                }
                let on = if let Some(index) = self.bookmark_index(&url) {
                    self.bookmarks.remove(index);
                    false
                } else {
                    self.bookmarks.insert(
                        0,
                        SavedPage {
                            url: url.clone(),
                            title: if title.is_empty() {
                                short_address(&url)
                            } else {
                                title
                            },
                            at: 0,
                        },
                    );
                    true
                };
                self.save_bookmarks();
                if self.listed == Some(List::Bookmarks) {
                    self.refresh_list();
                }
                self.send_event(Event::Starred { tab, on });
            }
            "settings" => self.send_settings(),
            "set" => {
                let name = request["name"].as_str().unwrap_or_default();
                let value = &request["value"];
                match name {
                    "engine" => {
                        if let Some(engine) = value.as_str()
                            && self.settings.engines.iter().any(|entry| entry.name == engine)
                        {
                            self.settings.engine = engine.to_owned();
                        }
                    }
                    "strict" => self.settings.strict = value == true,
                    "httpsOnly" => self.settings.https_only = value == true,
                    _ => {}
                }
                self.save_settings();
                self.send_settings();
            }
            "addEngine" => {
                let name = request["name"].as_str().unwrap_or_default().trim().to_owned();
                let url = request["url"].as_str().unwrap_or_default().trim().to_owned();
                if !name.is_empty()
                    && url.contains("%s")
                    && !self.settings.engines.iter().any(|entry| entry.name == name)
                {
                    self.settings.engines.push(SearchEngineState {
                        name: name.clone(),
                        url: Some(url),
                    });
                    self.settings.engine = name;
                    self.save_settings();
                }
                self.send_settings();
            }
            "editEngine" => {
                let was = request["was"].as_str().unwrap_or_default().to_owned();
                let name = request["name"].as_str().unwrap_or_default().trim().to_owned();
                let url = request["url"].as_str().unwrap_or_default().trim().to_owned();
                if !name.is_empty()
                    && url.contains("%s")
                    && !self
                        .settings
                        .engines
                        .iter()
                        .any(|entry| entry.name == name && entry.name != was)
                    && let Some(entry) = self
                        .settings
                        .engines
                        .iter_mut()
                        .find(|entry| entry.name == was && entry.url.is_some())
                {
                    entry.name = name.clone();
                    entry.url = Some(url);
                    if self.settings.engine == was {
                        self.settings.engine = name;
                    }
                    self.save_settings();
                }
                self.send_settings();
            }
            "removeEngine" => {
                let name = request["name"].as_str().unwrap_or_default().to_owned();
                if self
                    .settings
                    .engines
                    .iter()
                    .any(|entry| entry.name == name && entry.url.is_some())
                {
                    self.settings.engines.retain(|entry| entry.name != name);
                    if self.settings.engine == name {
                        self.settings.engine = "Google".to_owned();
                    }
                    self.save_settings();
                }
                self.send_settings();
            }
            "list" => {
                let list_name = request["list"].as_str();
                let list = list_name.and_then(|name| List::from(&json!(name)));
                if let Some(list) = list {
                    let text = request["text"].as_str().unwrap_or_default().to_owned();
                    self.send_list(list, &text);
                }
            }
            "row" => {
                let Some(id) = request["id"].as_i64() else {
                    return;
                };
                let action = request["action"].as_str().unwrap_or("open").to_owned();
                let Some(item) = self.list_items.get(id as usize).cloned() else {
                    return;
                };
                match item {
                    ListAction::None => {}
                    ListAction::Bookmark { index } => {
                        let Some(page) = self.bookmarks.get(index).cloned() else {
                            return;
                        };
                        if action == "open" {
                            self.send_event(Event::Open {
                                url: page.url,
                                how: How::Here,
                            });
                        } else {
                            let title = if page.title.trim().is_empty() {
                                short_address(&page.url)
                            } else {
                                page.title.clone()
                            };
                            let ask_id = self.next_ask;
                            self.next_ask += 1;
                            let ask = Ask {
                                id: ask_id,
                                tab: None,
                                title: title.clone().into(),
                                text: short_address(&page.url).into(),
                                options: vec![
                                    Choice { label: "Open in new tab".into(), value: 0, icon: Some(Icon::Plus), heading: false, disabled: false },
                                    Choice { label: "Open in private tab".into(), value: 1, icon: Some(Icon::Private), heading: false, disabled: false },
                                    Choice { label: "Copy link".into(), value: 2, icon: Some(Icon::Copy), heading: false, disabled: false },
                                    Choice { label: "Rename".into(), value: 3, icon: Some(Icon::New), heading: false, disabled: false },
                                    Choice { label: "Delete".into(), value: 4, icon: Some(Icon::Delete), heading: false, disabled: false },
                                ],
                                chosen: None,
                                fields: Vec::new(),
                                pick: None,
                                in_field: false,
                                check: None,
                                buttons: Vec::new(),
                            };
                            self.asks.insert(
                                ask_id,
                                PendingAnswer::BookmarkMenu {
                                    index,
                                    url: page.url.clone(),
                                    title,
                                },
                            );
                            self.send_event(Event::Ask(Box::new(ask)));
                        }
                    }
                    ListAction::History { index } => {
                        let Some(page) = self.history.get(index).cloned() else {
                            return;
                        };
                        if action == "open" {
                            self.send_event(Event::Open {
                                url: page.url,
                                how: How::Here,
                            });
                        } else {
                            self.history.remove(index);
                            self.save_history();
                            self.refresh_list();
                        }
                    }
                    ListAction::Password { index } => {
                        let Some(entry) = self.passwords.get(index).cloned() else {
                            return;
                        };
                        if action == "open" {
                            self.send_event(Event::Copy(entry.password));
                        } else {
                            self.passwords.remove(index);
                            self.save_passwords();
                            self.refresh_list();
                        }
                    }
                    ListAction::Download { index } => {
                        let Some(download) = self.downloads.get(index).cloned() else {
                            return;
                        };
                        if action == "open" {
                            if download.state == "completed" && !download.path.is_empty() {
                                self.send_event(Event::Launch(download.path));
                            }
                        } else {
                            if download.state == "inProgress" {
                                self.send_cmd(
                                    "Browser.cancelDownload",
                                    json!({ "guid": download.guid }),
                                    None,
                                );
                            }
                            self.downloads.retain(|one| one.guid != download.guid);
                            self.refresh_list();
                        }
                    }
                    ListAction::Extension { url } => {
                        if action == "open" {
                            self.send_event(Event::Open {
                                url,
                                how: How::NewTabFront,
                            });
                        }
                    }
                }
            }
            "answer" => {
                let Some(id) = request["id"].as_i64() else {
                    return;
                };
                let Some(pending) = self.asks.remove(&id) else {
                    return;
                };
                let accept = request["button"].as_i64() == Some(0);
                let first_field = request["fields"]
                    .as_array()
                    .and_then(|fields| fields.first())
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                match pending {
                    PendingAnswer::JsDialog { session } => {
                        self.send_cmd(
                            "Page.handleJavaScriptDialog",
                            json!({ "accept": accept, "promptText": first_field }),
                            Some(&session),
                        );
                    }
                    PendingAnswer::BookmarkMenu { index, url, title } => {
                        if let Some(option) = request["option"].as_i64() {
                            match option {
                                0 => self.send_event(Event::Open { url, how: How::NewTab }),
                                1 => self.send_event(Event::Open { url, how: How::Private }),
                                2 => self.send_event(Event::Copy(url)),
                                3 => {
                                    let ask_id = self.next_ask;
                                    self.next_ask += 1;
                                    let ask = Ask {
                                        id: ask_id,
                                        tab: None,
                                        title: "Rename".into(),
                                        text: String::new().into(),
                                        options: Vec::new(),
                                        chosen: None,
                                        fields: vec![Field {
                                            label: "Name".into(),
                                            value: title,
                                            secret: false,
                                        }],
                                        pick: None,
                                        in_field: true,
                                        check: None,
                                        buttons: vec![None, None],
                                    };
                                    self.asks
                                        .insert(ask_id, PendingAnswer::BookmarkRename { index });
                                    self.send_event(Event::Ask(Box::new(ask)));
                                }
                                4 => {
                                    if index < self.bookmarks.len() {
                                        self.bookmarks.remove(index);
                                        self.save_bookmarks();
                                        if self.listed == Some(List::Bookmarks) {
                                            self.refresh_list();
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    PendingAnswer::BookmarkRename { index } => {
                        if accept && !first_field.trim().is_empty() {
                            if let Some(page) = self.bookmarks.get_mut(index) {
                                page.title = first_field.trim().to_owned();
                                self.save_bookmarks();
                                if self.listed == Some(List::Bookmarks) {
                                    self.refresh_list();
                                }
                            }
                        }
                    }
                    PendingAnswer::SavePassword {
                        site,
                        username,
                        password,
                    } => {
                        if accept {
                            self.passwords.retain(|entry| {
                                !(entry.site == site && entry.username == username)
                            });
                            self.passwords.insert(
                                0,
                                SavedPassword {
                                    site,
                                    username,
                                    password,
                                },
                            );
                            self.save_passwords();
                            if self.listed == Some(List::Passwords) {
                                self.refresh_list();
                            }
                            let sessions: Vec<String> = self
                                .targets
                                .values()
                                .filter_map(|target| target.session.clone())
                                .collect();
                            let script = self.new_document_script();
                            for session in sessions {
                                self.send_cmd(
                                    "Page.addScriptToEvaluateOnNewDocument",
                                    json!({ "source": script }),
                                    Some(&session),
                                );
                            }
                        }
                    }
                }
                self.send_event(Event::Unask(id));
            }
            "clear" => {
                let sessions: Vec<String> = self
                    .targets
                    .values()
                    .filter_map(|target| target.session.clone())
                    .collect();
                for session in sessions {
                    self.send_cmd("Network.clearBrowserCookies", json!({}), Some(&session));
                    self.send_cmd("Network.clearBrowserCache", json!({}), Some(&session));
                }
                self.history.clear();
                self.save_history();
                self.downloads.clear();
                self.refresh_list();
                self.send_event(Event::Cleared);
            }
            "leaveFullscreen" => {
                let sessions: Vec<String> = self
                    .targets
                    .values()
                    .filter_map(|target| target.session.clone())
                    .collect();
                for session in sessions {
                    self.send_cmd(
                        "Runtime.evaluate",
                        json!({ "expression": "document.exitFullscreen && document.exitFullscreen()" }),
                        Some(&session),
                    );
                }
            }
            "hold" | "share" | "zoom" | "noticed" | "alert" => {}
            _ => {}
        }
    }

    fn save_settings(&self) {
        self.settings.save(&self.data_dir);
    }

    fn send_settings(&mut self) {
        self.send_event(Event::Settings(Settings {
            engines: self
                .settings
                .engines
                .iter()
                .map(|engine| SearchEngine {
                    name: SharedString::from(engine.name.clone()),
                    url: engine.url.as_deref().map(SharedString::from),
                })
                .collect(),
            engine: SharedString::from(self.settings.engine.clone()),
            strict: self.settings.strict,
            https_only: self.settings.https_only,
            version: SharedString::from(self.engine_version.clone()),
        }));
    }

    fn message(&mut self, message: Value) {
        if let Some(id) = message["id"].as_i64() {
            let pending = self.pending.remove(&id);
            let error = message.get("error").is_some();
            self.response(pending, &message["result"], error);
            return;
        }
        let Some(method) = message["method"].as_str().map(str::to_owned) else {
            return;
        };
        let params = &message["params"];
        let session = message["sessionId"].as_str().map(str::to_owned);
        match method.as_str() {
            "Target.targetCreated" => {
                let info = &params["targetInfo"];
                if info["type"].as_str() != Some("page") {
                    return;
                }
                let target_id = info["targetId"].as_str().unwrap_or_default().to_owned();
                if target_id.is_empty() || self.targets.contains_key(&target_id) {
                    return;
                }
                if let Some(tab) = self.creating.pop_front() {
                    self.add_target(info, Some(tab));
                } else if let Some(opener) = info["openerId"].as_str() {
                    let from = self.targets.get(opener).and_then(|t| t.tab);
                    let tab = self.next_negative;
                    self.next_negative -= 1;
                    self.send_event(Event::Opened {
                        tab,
                        from,
                        popup: false,
                        behind: false,
                    });
                    self.add_target(info, Some(tab));
                } else if self.unbound.is_empty() && self.initial_done {
                    if let Some(target) = self.add_target(info, None) {
                        self.unbound.push_back(target);
                    }
                }
            }
            "Target.targetInfoChanged" => {
                let info = &params["targetInfo"];
                if info["type"].as_str() != Some("page") {
                    return;
                }
                let Some(target_id) = info["targetId"].as_str().map(str::to_owned) else {
                    return;
                };
                let title = info["title"].as_str().unwrap_or_default().to_owned();
                let url = info["url"].as_str().unwrap_or_default().to_owned();
                let mut send_title = None;
                if let Some(target) = self.targets.get_mut(&target_id) {
                    if target.title != title && !title.is_empty() {
                        target.title = title.clone();
                        send_title = target.tab.map(|tab| (tab, title));
                    }
                    target.url = url;
                }
                if let Some((tab, title)) = send_title {
                    self.send_event(Event::Title { tab, title });
                }
            }
            "Target.targetDestroyed" => {
                let Some(target_id) = params["targetId"].as_str().map(str::to_owned) else {
                    return;
                };
                let target = self.targets.remove(&target_id);
                if let Some(target) = target {
                    if let Some(session) = &target.session {
                        self.sessions.remove(session);
                    }
                    if let Some(tab) = target.tab {
                        self.tabs.remove(&tab);
                        if !self.closing.remove(&target_id) {
                            self.send_event(Event::Closed(tab));
                        }
                    } else {
                        self.closing.remove(&target_id);
                    }
                }
            }
            "Browser.downloadWillBegin" => {
                let guid = params["guid"].as_str().unwrap_or_default().to_owned();
                if guid.is_empty() {
                    return;
                }
                let name = params["suggestedFilename"].as_str().unwrap_or("download").to_owned();
                let url = params["url"].as_str().unwrap_or_default().to_owned();
                let path = self.downloads_dir.join(&name);
                self.downloads.retain(|download| download.guid != guid);
                self.downloads.insert(
                    0,
                    DownloadRecord {
                        guid,
                        name,
                        url,
                        path: path.to_string_lossy().into_owned(),
                        received: 0,
                        total: 0,
                        state: "inProgress".into(),
                    },
                );
                if self.listed == Some(List::Downloads) {
                    self.refresh_list();
                }
            }
            "Browser.downloadProgress" => {
                let guid = params["guid"].as_str().unwrap_or_default().to_owned();
                let state = params["state"].as_str().unwrap_or("inProgress").to_owned();
                let received = params["receivedBytes"].as_u64().unwrap_or(0);
                let total = params["totalBytes"].as_u64().unwrap_or(0);
                if let Some(download) = self.downloads.iter_mut().find(|download| download.guid == guid) {
                    download.received = received;
                    download.total = total;
                    download.state = state;
                    if let Some(path) = params["filePath"].as_str() {
                        download.path = path.to_owned();
                    }
                }
                if self.listed == Some(List::Downloads) {
                    self.refresh_list();
                }
            }
            "Target.targetCrashed" => {
                let Some(target_id) = params["targetId"].as_str().map(str::to_owned) else {
                    return;
                };
                let tab = self.targets.get(&target_id).and_then(|t| t.tab);
                if let Some(tab) = tab {
                    self.tabs.remove(&tab);
                    if let Some(target) = self.targets.get_mut(&target_id) {
                        target.tab = None;
                        target.session = None;
                    }
                    self.send_event(Event::Gone(tab));
                }
            }
            _ => {
                let Some(session) = session else {
                    return;
                };
                let Some(target_id) = self.sessions.get(&session).cloned() else {
                    return;
                };
                self.session_event(&session, &target_id, method.as_str(), params);
            }
        }
    }

    fn response(&mut self, pending: Option<Pending>, result: &Value, error: bool) {
        let Some(pending) = pending else {
            return;
        };

        if error {
            match pending {
                Pending::ChromeProbe => {
                    if !self.chrome_sent {
                        self.chrome_sent = true;
                        self.send_event(Event::Chrome(82.0));
                    }
                }
                Pending::Attach { target, .. } => {
                    if let Some(target) = self.targets.get_mut(&target) {
                        target.attaching = false;
                    }
                    let _ = target;
                }
                Pending::HistoryForLocation { tab, url, session, tries } if tries < 6 => {
                    self.history_retries.push(HistoryRetry {
                        at: Instant::now() + Duration::from_millis(120),
                        tries: tries + 1,
                        session,
                        tab,
                        url,
                    });
                }
                _ => {}
            }
            return;
        }
        match pending {
            Pending::InitialTargets => {
                let infos = result["targetInfos"].as_array().cloned().unwrap_or_default();
                for info in &infos {
                    if info["type"].as_str() == Some("page") {
                        if let Some(target_id) = self.add_target(info, None) {
                            if !self.unbound.contains(&target_id) {
                                self.unbound.push_back(target_id);
                            }
                        }
                    }
                }
                self.initial_done = true;
                self.send_cmd("Target.setDiscoverTargets", json!({ "discover": true }), None);
                let waiting = std::mem::take(&mut self.waiting);
                for request in waiting {
                    self.command(request);
                }
            }
            Pending::CreatedTab { tab } => {
                if let Some(target_id) = result["targetId"].as_str().map(str::to_owned) {
                    if self.creating.iter().position(|t| *t == tab).is_some() {
                        self.creating.retain(|t| *t != tab);
                    }
                    if !self.tabs.contains_key(&tab) {
                        if self.targets.contains_key(&target_id) {
                            self.bind_tab(tab, target_id);
                        } else {
                            let info = json!({ "targetId": target_id, "type": "page", "title": "", "url": "about:blank" });
                            self.add_target(&info, Some(tab));
                        }
                    }
                    self.flush_nav(tab);
                }
            }
            Pending::Attach { target, tab } => {
                let Some(session_id) = result["sessionId"].as_str().map(str::to_owned) else {
                    if let Some(target) = self.targets.get_mut(&target) {
                        target.attaching = false;
                    }
                    return;
                };
                // Events can come as soon as the domains are enabled, so map
                // the session first; the target's `session` field stays empty
                // until Page.enable and friends have gone out, or a pending
                // navigation would race ahead of them.
                self.sessions.insert(session_id.clone(), target.clone());
                if let Some(known) = self.targets.get_mut(&target) {
                    known.attaching = false;
                    if let Some(tab) = tab {
                        known.tab = Some(tab);
                    }
                }
                if let Some(tab) = tab {
                    self.bind_tab(tab, target.clone());
                }
                self.enable_session(&session_id, &target);
                if let Some(known) = self.targets.get_mut(&target) {
                    known.session = Some(session_id.clone());
                }
                if let Some(tab) = self.targets.get(&target).and_then(|known| known.tab) {
                    if self.active_tab == Some(tab) {
                        self.send_cmd("Target.activateTarget", json!({ "targetId": target }), None);
                    }
                    self.flush_nav(tab);
                }
            }
            Pending::HistoryForLocation { tab, url: wanted, .. } => {
                let entries = result["entries"].as_array();
                let index = result["currentIndex"].as_u64().unwrap_or(0) as usize;
                let url = entries
                    .and_then(|entries| entries.get(index))
                    .and_then(|entry| entry["url"].as_str())
                    .map(str::to_owned)
                    .unwrap_or(wanted);
                let len = entries.map(Vec::len).unwrap_or(1);
                let back = index > 0;
                let forward = index + 1 < len;
                if let Some(target_id) = self.tabs.get(&tab).cloned()
                    && let Some(target) = self.targets.get_mut(&target_id)
                {
                    target.can_back = back;
                    target.can_forward = forward;
                }
                self.send_event(Event::Location {
                    tab,
                    url,
                    site: None,
                    back,
                    forward,
                });
            }
            Pending::HistoryMove { tab, forward } => {
                let entries = result["entries"].as_array();
                let index = result["currentIndex"].as_u64().unwrap_or(0) as usize;
                let next = if forward { index + 1 } else { index.wrapping_sub(1) };
                if let Some(entry) = entries.and_then(|entries| entries.get(next))
                    && let Some(entry_id) = entry["id"].as_i64()
                    && let Some(target_id) = self.tabs.get(&tab).cloned()
                    && let Some(session) = self.targets.get(&target_id).and_then(|t| t.session.clone())
                {
                    self.send_cmd(
                        "Page.navigateToHistoryEntry",
                        json!({ "entryId": entry_id }),
                        Some(&session),
                    );
                }
            }
            Pending::Screenshot { tab, path } => {
                if let Some(data) = result["data"].as_str() {
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) {
                        if let Ok(image) = image::load_from_memory(&bytes) {
                            let rgba = image.to_rgba8();
                            let (width, height) = rgba.dimensions();
                            let new_width = ((width as f32 * 0.5).round() as u32).max(1);
                            let new_height = ((height as f32 * new_width as f32 / width.max(1) as f32).round() as u32).max(1);
                            let small = if new_width < width {
                                image::imageops::resize(&rgba, new_width, new_height, image::imageops::FilterType::Triangle)
                            } else {
                                rgba
                            };
                            let (width, height) = small.dimensions();
                            if std::fs::write(&path, small.as_raw()).is_ok() {
                                self.send_event(Event::Preview { tab, path, width, height });
                            }
                        }
                    }
                }
            }
            Pending::EvalFind { tab } => {
                let found = result["result"]["value"].as_bool().unwrap_or(false);
                self.send_event(Event::Found {
                    tab,
                    at: if found { 1 } else { 0 },
                    of: if found { 1 } else { 0 },
                });
            }
            Pending::ChromeProbe => {
                if !self.chrome_sent {
                    self.chrome_sent = true;
                    let inner = result["result"]["value"].as_f64().unwrap_or(0.0) as f32;
                    let chrome = (self.page_height - inner).clamp(0.0, 250.0);
                    let chrome = if chrome > 1.0 { chrome } else { 82.0 };
                    self.send_event(Event::Chrome(chrome));
                }
            }
        }
    }

    fn session_event(&mut self, session: &str, target_id: &str, method: &str, params: &Value) {
        let tab = self.targets.get(target_id).and_then(|t| t.tab);
        match method {
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                if let Some(parent) = frame["parentId"].as_str()
                    && !parent.is_empty()
                {
                    return;
                }
                let url = frame["url"].as_str().unwrap_or_default().to_owned();
                let mut flags = (false, false);
                if let Some(target) = self.targets.get_mut(target_id) {
                    target.main_frame = frame["id"].as_str().map(str::to_owned);
                    target.url = url.clone();
                    flags = (target.can_back, target.can_forward);
                }
                if let Some(tab) = tab {
                    // Tell the window at once so the address bar never lags
                    // behind the page; the history query corrects the arrows.
                    self.send_event(Event::Location {
                        tab,
                        url: url.clone(),
                        site: None,
                        back: flags.0,
                        forward: flags.1,
                    });
                    // A new document starts at its top, so bring the bar back
                    // even when the page before it was scrolled down.
                    self.send_event(Event::Scrolled { tab, away: false });
                    if let Some(id) = self.send_cmd("Page.getNavigationHistory", json!({}), Some(session)) {
                        self.pending.insert(id, Pending::HistoryForLocation {
                            tab,
                            url,
                            session: session.to_owned(),
                            tries: 0,
                        });
                    }
                }
            }
            "Page.navigatedWithinDocument" => {
                let url = params["url"].as_str().unwrap_or_default().to_owned();
                let mut flags = (false, false);
                if let Some(target) = self.targets.get_mut(target_id) {
                    target.url = url.clone();
                    flags = (target.can_back, target.can_forward);
                }
                if let Some(tab) = tab {
                    self.send_event(Event::Location {
                        tab,
                        url: url.clone(),
                        site: None,
                        back: flags.0,
                        forward: flags.1,
                    });
                    self.send_event(Event::Scrolled { tab, away: false });
                    if let Some(id) = self.send_cmd("Page.getNavigationHistory", json!({}), Some(session)) {
                        self.pending.insert(id, Pending::HistoryForLocation {
                            tab,
                            url,
                            session: session.to_owned(),
                            tries: 0,
                        });
                    }
                }
            }
            "Page.frameStartedLoading" => {
                let frame = params["frameId"].as_str();
                let main = self.targets.get(target_id).and_then(|t| t.main_frame.clone());
                if main.is_none() || frame == main.as_deref() {
                    if let Some(target) = self.targets.get_mut(target_id) {
                        if target.main_frame.is_none() {
                            target.main_frame = frame.map(str::to_owned);
                        }
                        if target.loading {
                            return;
                        }
                        target.loading = true;
                    }
                    if let Some(tab) = tab {
                        self.send_event(Event::Loading { tab, on: true });
                    }
                }
            }
            "Page.frameStoppedLoading" => {
                let frame = params["frameId"].as_str();
                let main = self.targets.get(target_id).and_then(|t| t.main_frame.clone());
                if main.is_none() || frame == main.as_deref() {
                    if let Some(target) = self.targets.get_mut(target_id) {
                        if !target.loading {
                            return;
                        }
                        target.loading = false;
                    }
                    if let Some(tab) = tab {
                        self.send_event(Event::Loading { tab, on: false });
                        let url = self.targets.get(target_id).map(|t| t.url.clone()).unwrap_or_default();
                        if let Some(id) = self.send_cmd("Page.getNavigationHistory", json!({}), Some(session)) {
                            self.pending.insert(id, Pending::HistoryForLocation {
                                tab,
                                url,
                                session: session.to_owned(),
                                tries: 0,
                            });
                        }
                    }
                }
            }
            "Page.frameResized" => {
                if let Some(tab) = tab {
                    self.send_event(Event::Grown(tab));
                }
            }
            "Page.javascriptDialogOpening" => {
                let kind = params["type"].as_str().unwrap_or("alert").to_owned();
                let message = params["message"].as_str().unwrap_or_default().to_owned();
                let url = params["url"].as_str().unwrap_or_default();
                let title = url::Url::parse(url)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned))
                    .unwrap_or_default();
                let id = self.next_ask;
                self.next_ask += 1;
                let mut fields = Vec::new();
                let buttons = match kind.as_str() {
                    "prompt" => {
                        fields.push(Field {
                            label: SharedString::from(""),
                            value: params["defaultPrompt"].as_str().unwrap_or_default().to_owned(),
                            secret: false,
                        });
                        vec![None, None]
                    }
                    "confirm" => vec![None, None],
                    _ => vec![None],
                };
                let ask = Ask {
                    id,
                    tab,
                    title: SharedString::from(title),
                    text: SharedString::from(message),
                    options: Vec::new(),
                    chosen: None,
                    fields,
                    pick: None,
                    in_field: kind == "prompt",
                    check: None,
                    buttons,
                };
                self.asks.insert(
                    id,
                    PendingAnswer::JsDialog {
                        session: session.to_owned(),
                    },
                );
                if let Some(target) = self.targets.get_mut(target_id) {
                    target.dialog = Some(id);
                }
                self.send_event(Event::Ask(Box::new(ask)));
            }
            "Page.javascriptDialogClosed" => {
                if let Some(id) = self.targets.get_mut(target_id).and_then(|t| t.dialog.take()) {
                    self.asks.remove(&id);
                    self.send_event(Event::Unask(id));
                }
            }
            "Runtime.bindingCalled" => {
                if params["name"].as_str() == Some("__denial") {
                    if let Ok(payload) = serde_json::from_str::<Value>(params["payload"].as_str().unwrap_or_default()) {
                        match payload["event"].as_str() {
                            Some("scroll") => {
                                if let Some(tab) = tab {
                                    self.send_event(Event::Scrolled {
                                        tab,
                                        away: payload["away"].as_bool().unwrap_or(false),
                                    });
                                }
                            }
                            Some("fit") => {
                                if let Some(tab) = tab {
                                    self.send_event(Event::Fit {
                                        tab,
                                        fit: payload["fit"].as_bool().unwrap_or(false),
                                    });
                                }
                            }
                            Some("fullscreen") => {
                                if let Some(tab) = tab
                                    && (self.active_tab.is_none() || self.active_tab == Some(tab))
                                {
                                    self.send_event(Event::Fullscreen(
                                        payload["on"].as_bool().unwrap_or(false),
                                    ));
                                }
                            }
                            Some("login") => {
                                let site = payload["site"].as_str().unwrap_or_default().trim().to_owned();
                                let username = payload["username"].as_str().unwrap_or_default().to_owned();
                                let password = payload["password"].as_str().unwrap_or_default().to_owned();
                                if site.is_empty() || password.is_empty() {
                                    return;
                                }
                                let already = self.passwords.iter().any(|entry| {
                                    entry.site == site
                                        && entry.username == username
                                        && entry.password == password
                                });
                                if already {
                                    return;
                                }
                                let ask_id = self.next_ask;
                                self.next_ask += 1;
                                let text = if username.is_empty() {
                                    "Save password for this site?".to_owned()
                                } else {
                                    format!("Save password for {username}?")
                                };
                                let ask = Ask {
                                    id: ask_id,
                                    tab,
                                    title: site.clone().into(),
                                    text: text.into(),
                                    options: Vec::new(),
                                    chosen: None,
                                    fields: Vec::new(),
                                    pick: None,
                                    in_field: false,
                                    check: None,
                                    buttons: vec![Some("Save".into()), Some("Not now".into())],
                                };
                                self.asks.insert(
                                    ask_id,
                                    PendingAnswer::SavePassword {
                                        site,
                                        username,
                                        password,
                                    },
                                );
                                self.send_event(Event::Ask(Box::new(ask)));
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
