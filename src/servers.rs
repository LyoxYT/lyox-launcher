//! The Servers page: public servers of AmericasM (https://americasm.tech), a separate multiplayer
//! program for Windows. Lyox shows the list and hands the chosen server to the installed AmericasM.
//! Server owners write the texts, so they are shortened, cleaned and only shown as plain text.

use eframe::egui;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const SITE: &str = "https://americasm.tech";
const LIST_URL: &str = "https://americasm.tech/v1/directory";
const MAX_LIST_BYTES: u64 = 4 * 1024 * 1024;
const OFFLINE: &str = "Could not reach americasm.tech. Check your connection, then press Refresh.";
const BAD_ANSWER: &str = "americasm.tech did not answer with a server list. Try Refresh later.";

struct Server { id: String, name: String, description: String, tags: String, players: u64, places: u64, whitelisted: bool }
type Answer = Result<Vec<Server>, &'static str>;

#[derive(Default)]
pub struct Servers {
    list: Option<Vec<Server>>,
    loaded_at: Option<Instant>,
    error: Option<&'static str>,
    pending: Option<Receiver<Answer>>,
    installed: bool,
    search: String,
}

impl Servers {
    /// The page was opened: a list younger than a minute is shown again without a request.
    pub fn open(&mut self) {
        self.installed = installed();
        if self.error.is_some() || !self.loaded_at.is_some_and(|at| at.elapsed() < Duration::from_secs(60)) { self.refresh(); }
    }
    fn refresh(&mut self) {
        self.installed = installed();
        if self.pending.is_some() { return; }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || { let _ = tx.send(fetch()); });
        self.pending = Some(rx);
    }
    fn collect(&mut self) {
        let Some(answer) = self.pending.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.pending = None;
        match answer {
            Ok(list) => { self.list = Some(list); self.loaded_at = Some(Instant::now()); self.error = None; }
            Err(error) => self.error = Some(error),
        }
    }

    /// Draws the page. Returns a line for the status bar when a button was used.
    pub fn page(&mut self, ui: &mut egui::Ui, game_running: bool) -> Option<String> {
        self.collect();
        let mut status = None;
        ui.heading("Multiplayer servers");
        ui.label("Public servers of AmericasM. Join opens AmericasM, which starts the game and connects by itself, with its own runner and settings instead of your fork package.");
        ui.add_space(8.0);
        if !self.installed {
            ui.group(|ui| {
                ui.label("AmericasM is not installed. It is a separate program; Lyox does not include or download it.");
                if ui.button("Open AmericasM website").clicked() {
                    status = Some(match webbrowser::open(SITE) {
                        Ok(()) => "Opened americasm.tech in your browser".into(),
                        Err(error) => format!("Could not open browser: {error}"),
                    });
                }
            });
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search servers"));
            if ui.add_enabled(self.pending.is_none(), egui::Button::new("Refresh")).clicked() { self.refresh(); }
            if self.pending.is_some() { ui.label("Loading servers..."); }
        });
        if let Some(error) = self.error { ui.label(error); }
        ui.separator();
        let Some(list) = &self.list else { return status };
        let search = self.search.to_lowercase();
        let shown: Vec<&Server> = list.iter().filter(|server| server.matches(&search)).collect();
        ui.label(if list.is_empty() { "No public servers are online right now.".into() }
            else if shown.is_empty() { "No servers match your search.".into() }
            else { format!("{} of {} server(s)", shown.len(), list.len()) });
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for server in shown {
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let join = ui.add_enabled(self.installed && !game_running, egui::Button::new("Join"))
                                .on_disabled_hover_text(if game_running { "Stop the game first" } else { "AmericasM is not installed" });
                            if join.clicked() {
                                status = Some(match join_server(&server.id) {
                                    Ok(()) => format!("Opening AmericasM for {}", server.name),
                                    Err(error) => format!("Could not open AmericasM: {error}"),
                                });
                            }
                            ui.label(format!("{} / {} players", server.players, server.places));
                            if server.places > 0 && server.players >= server.places { ui.label("FULL"); }
                            if server.whitelisted { ui.label("WHITELIST"); }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(egui::RichText::new(&server.name).strong()).truncate());
                            });
                        });
                    });
                    if !server.description.is_empty() { ui.label(&server.description); }
                    if !server.tags.is_empty() { ui.small(&server.tags); }
                });
                ui.add_space(4.0);
            }
        });
        status
    }
}

impl Server {
    fn matches(&self, lowercase_search: &str) -> bool {
        let text = format!("{} {} {}", self.name, self.tags, self.description).to_lowercase();
        lowercase_search.split_whitespace().all(|word| text.contains(word))
    }
}

/// `cta:` and 32 lowercase hex digits. Nothing else may go into the link.
fn is_server_id(id: &str) -> bool {
    id.strip_prefix("cta:").is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}
/// One plain line: no control characters, none that hide or reorder text, at most `max` letters.
fn clean(text: &str, max: usize) -> String {
    let text: String = text.chars()
        .map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .filter(|c| !matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        .collect();
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max { line } else { line.chars().take(max).chain("...".chars()).collect() }
}
/// Fullest servers first. Entries that are not well formed are left out.
fn parse(body: &[u8]) -> Answer {
    let entries: Vec<serde_json::Value> = serde_json::from_slice(body).map_err(|_| BAD_ANSWER)?;
    let mut list: Vec<Server> = entries.iter().filter_map(|entry| {
        let id = entry["server_id"].as_str().filter(|id| is_server_id(id))?;
        let name = clean(entry["name"].as_str()?, 70);
        let tags: Vec<String> = entry["tags"].as_array().into_iter().flatten().filter_map(|tag| tag.as_str())
            .map(|tag| clean(tag, 24)).filter(|tag| !tag.is_empty()).take(6).collect();
        (!name.is_empty()).then(|| Server {
            id: id.into(), name, tags: tags.join("  |  "),
            description: clean(entry["description"].as_str().unwrap_or(""), 160),
            players: entry["players"].as_u64().unwrap_or(0),
            places: entry["max_players"].as_u64().unwrap_or(0),
            whitelisted: entry["whitelisted"].as_bool().unwrap_or(false),
        })
    }).take(500).collect();
    list.sort_by_key(|server| std::cmp::Reverse(server.players));
    Ok(list)
}

/// A program that comes with Windows, by its full path.
fn system_program(name: &str) -> PathBuf {
    std::env::var_os("SystemRoot").map(|root| Path::new(&root).join("System32").join(name)).unwrap_or_else(|| name.into())
}
/// Uses the curl of Windows 10 and 11, so Lyox needs no HTTP library. Only Lyox's name and version are sent.
fn fetch() -> Answer {
    let mut cmd = Command::new(system_program("curl.exe"));
    cmd.args(["-q", "--silent", "--fail", "--proto", "=https", "--max-time", "20", "--max-filesize"])
        .arg(MAX_LIST_BYTES.to_string())
        .args(["--user-agent", concat!("Lyox-Launcher/", env!("CARGO_PKG_VERSION")), LIST_URL])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    crate::prepare_child_command(&mut cmd);
    let mut child = cmd.spawn().map_err(|_| OFFLINE)?;
    let mut body = Vec::new();
    // Dropping the pipe after the limit ends curl, should it ever send more.
    if let Some(stdout) = child.stdout.take() { let _ = stdout.take(MAX_LIST_BYTES + 1).read_to_end(&mut body); }
    match child.wait().ok().and_then(|exit| exit.code()) {
        Some(0) if body.len() as u64 <= MAX_LIST_BYTES => parse(&body),
        Some(0 | 22 | 23 | 63) => Err(BAD_ANSWER),
        _ => Err(OFFLINE),
    }
}

/// Opens `americasm://connect/<id>` the way Windows opens any link.
fn join_server(id: &str) -> Result<(), String> {
    if !is_server_id(id) { return Err("unknown server".into()); }
    let mut cmd = Command::new(system_program("rundll32.exe"));
    cmd.arg("url.dll,FileProtocolHandler").arg(format!("americasm://connect/{id}"));
    crate::prepare_child_command(&mut cmd);
    cmd.spawn().map(|_| ()).map_err(|error| error.to_string())
}

/// The program in a link command such as `"C:\Games\AmericasM.exe" --connect-uri "%1"`.
fn program_of(command: &str) -> Option<&Path> {
    let program = match command.trim().strip_prefix('"') {
        Some(rest) => rest.split_once('"')?.0,
        None => command.split_whitespace().next()?,
    };
    (!program.is_empty()).then(|| Path::new(program))
}
fn installed() -> bool {
    link_command().as_deref().and_then(program_of).is_some_and(Path::is_file)
}
/// What Windows runs for `americasm://` links.
#[cfg(windows)]
fn link_command() -> Option<String> {
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(key: isize, sub_key: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut u16, size: *mut u32) -> i32;
    }
    const HKEY_CLASSES_ROOT: isize = 0x8000_0000_u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 2;
    let key: Vec<u16> = "americasm\\shell\\open\\command\0".encode_utf16().collect();
    let mut data = [0_u16; 2048];
    let mut size = std::mem::size_of_val(&data) as u32;
    let result = unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key.as_ptr(), std::ptr::null(), RRF_RT_REG_SZ, std::ptr::null_mut(), data.as_mut_ptr(), &mut size) };
    if result != 0 { return None; }
    let end = data.iter().position(|&unit| unit == 0)?;
    Some(String::from_utf16_lossy(&data[..end]))
}
#[cfg(not(windows))]
fn link_command() -> Option<String> { None }
