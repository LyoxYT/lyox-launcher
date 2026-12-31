#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod servers;

use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};
#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn prepare_child_command(cmd: &mut Command) { cmd.creation_flags(CREATE_NO_WINDOW); }
#[cfg(target_os = "linux")]
fn prepare_child_command(cmd: &mut Command) { use std::os::unix::process::CommandExt; cmd.process_group(0); }
#[cfg(not(any(windows, target_os = "linux")))]
fn prepare_child_command(_: &mut Command) {}

#[cfg(target_os = "linux")]
unsafe extern "C" { fn kill(pid: i32, signal: i32) -> i32; }
#[cfg(target_os = "linux")]
fn terminate_child(child: &mut Child) -> std::io::Result<()> {
    if unsafe { kill(-(child.id() as i32), 15) } == 0 { Ok(()) } else { child.kill() }
}
#[cfg(not(target_os = "linux"))]
fn terminate_child(child: &mut Child) -> std::io::Result<()> { child.kill() }
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Config {
    larp_dir: String,
    game_dir: String,
    proton_path: String,
    #[serde(alias = "saves_dir")]
    data_dir: String,
    profile: String,
    skip_intro: bool,
    resolution: String,
    frame_rate: String,
    upscaler: String,
    upscaler_mode: String,
    texture_detail: String,
    stream_budget_mb: String,
    discord_enabled: bool,
    discord_client_id: String,
    discord_details: String,
    discord_state: String,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            larp_dir: String::new(), game_dir: String::new(), proton_path: String::new(), data_dir: default_data_dir(),
            profile: "series-s".into(), skip_intro: false, resolution: String::new(),
            frame_rate: String::new(), upscaler: String::new(), upscaler_mode: String::new(),
            texture_detail: String::new(), stream_budget_mb: String::new(),
            discord_enabled: false, discord_client_id: String::new(),
            discord_details: "Playing in Lyox Launcher".into(), discord_state: "In game".into(),
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Page { Home, Saves, Graphics, Discord, Servers, Credits, Settings }
#[derive(Clone)]
struct PresenceSettings { client_id: String, details: String, state: String }
enum PresenceCommand { Show(PresenceSettings), Clear, Shutdown }
struct App {
    config: Config,
    page: Page,
    status: String,
    saves: Vec<PathBuf>,
    selected: Option<PathBuf>,
    child: Option<Child>,
    log_rx: Receiver<String>,
    logs: Vec<String>,
    presence_tx: mpsc::Sender<PresenceCommand>,
    presence_rx: Receiver<String>,
    presence_status: String,
    servers: servers::Servers,
}

#[cfg(windows)]
fn config_path() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
        .join("LyoxLauncher").join("config.json")
}
#[cfg(not(windows))]
fn config_path() -> PathBuf {
    let root = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    root.join("LyoxLauncher").join("config.json")
}
fn default_data_dir() -> String {
    #[cfg(target_os = "linux")]
    {
        let root = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share")));
        return root.map(|path| path.join("larp").join("data").to_string_lossy().into_owned()).unwrap_or_default();
    }
    #[cfg(not(target_os = "linux"))]
    { String::new() }
}
fn app_data_dir() -> PathBuf { config_path().parent().unwrap_or(Path::new(".")).to_path_buf() }
fn path_exists(s: &str) -> bool { !s.trim().is_empty() && Path::new(s.trim()).exists() }

// LARP_DATA_DIR is the parent of the title directory, 7952987A. Accept a
// data root, the title directory itself, or any folder below that title dir.
fn larp_data_root(s: &str) -> PathBuf {
    let selected = PathBuf::from(s.trim());
    let mut node = Some(selected.as_path());
    while let Some(path) = node {
        if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("7952987A")) {
            return path.parent().map(PathBuf::from).unwrap_or(selected);
        }
        node = path.parent();
    }
    selected
}
fn utf16z(bytes: &[u8]) -> String {
    let words: Vec<u16> = bytes.chunks_exact(2).take_while(|c| c[0] != 0 || c[1] != 0)
        .map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&words)
}
fn asav_summary(path: &Path) -> Option<String> {
    let b = fs::read(path).ok()?;
    if b.len() < 0x170 || &b[0..4] != b"ASAV" { return None; }
    let title = utf16z(&b[0x28..0x128]);
    let slot = utf16z(&b[0x128..0x150]);
    let progress = f32::from_le_bytes(b[0x158..0x15c].try_into().ok()?);
    let unix_time = u32::from_le_bytes(b[0x20..0x24].try_into().ok()?);
    Some(format!("{} | {} | {:.1}% | time {}", slot, title, progress, unix_time))
}

fn spawn_presence_worker() -> (mpsc::Sender<PresenceCommand>, Receiver<String>) {
    let (command_tx, command_rx) = mpsc::channel::<PresenceCommand>();
    let (status_tx, status_rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let mut client: Option<DiscordIpcClient> = None;
        while let Ok(command) = command_rx.recv() {
            match command {
                PresenceCommand::Show(settings) => {
                    if let Some(mut old) = client.take() { let _ = old.clear_activity(); let _ = old.close(); }
                    let mut next = DiscordIpcClient::new(settings.client_id);
                    let result = next.connect().and_then(|_| next.set_activity(
                        activity::Activity::new().details(&settings.details).state(&settings.state)
                    ));
                    match result {
                        Ok(()) => { client = Some(next); let _ = status_tx.send("Discord Rich Presence is active".into()); }
                        Err(error) => { let _ = next.close(); let _ = status_tx.send(format!("Discord connection failed: {error}")); }
                    }
                }
                PresenceCommand::Clear => {
                    if let Some(mut active) = client.take() { let _ = active.clear_activity(); let _ = active.close(); }
                    let _ = status_tx.send("Discord Rich Presence cleared".into());
                }
                PresenceCommand::Shutdown => {
                    if let Some(mut active) = client.take() { let _ = active.clear_activity(); let _ = active.close(); }
                    break;
                }
            }
        }
    });
    (command_tx, status_rx)
}

impl Default for App {
    fn default() -> Self {
        let mut config: Config = fs::read_to_string(config_path()).ok()
            .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if config.discord_details.trim().is_empty() || config.discord_details == "Playing LarpCity" {
            config.discord_details = "Playing in Lyox Launcher".into();
        }
        let (_tx, log_rx) = mpsc::channel();
        let (presence_tx, presence_rx) = spawn_presence_worker();
        let mut app = Self {
            config, page: Page::Home, status: "Ready".into(), saves: Vec::new(),
            selected: None, child: None, log_rx, logs: Vec::new(), presence_tx, presence_rx,
            presence_status: "Presence is not connected".into(), servers: Default::default(),
        };
        app.refresh_saves();
        app
    }
}
impl Drop for App {
    fn drop(&mut self) { let _ = self.presence_tx.send(PresenceCommand::Shutdown); }
}
impl App {
    fn window_chrome(ctx: &egui::Context) {
        egui::TopBottomPanel::top("window_chrome")
            .exact_height(40.0)
            .frame(egui::Frame::none()
                .fill(egui::Color32::from_rgb(10, 10, 16))
                .inner_margin(egui::Margin { left: 16.0, right: 8.0, top: 5.0, bottom: 5.0 }))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Lx").size(17.0).strong().color(egui::Color32::from_rgb(190, 178, 255)));
                    ui.label(egui::RichText::new("Lyox Launcher").size(12.0).strong().color(egui::Color32::from_rgb(224, 222, 237)));

                    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                    let drag_width = (ui.available_width() - 112.0).max(0.0);
                    let (_, drag_response) = ui.allocate_exact_size(
                        egui::vec2(drag_width, ui.available_height()),
                        egui::Sense::click_and_drag(),
                    );
                    if drag_response.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    if drag_response.double_clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    }
                    let control = |ui: &mut egui::Ui, glyph: &str, fill: egui::Color32, color: egui::Color32| {
                        ui.add_sized([32.0, 29.0], egui::Button::new(
                            egui::RichText::new(glyph).size(16.0).color(color),
                        ).fill(fill).stroke(egui::Stroke::NONE))
                    };
                    let maximize_glyph = if maximized { "❐" } else { "□" };
                    if control(ui, "−", egui::Color32::from_rgb(29, 29, 42), egui::Color32::from_rgb(219, 217, 233)).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    if control(ui, maximize_glyph, egui::Color32::from_rgb(29, 29, 42), egui::Color32::from_rgb(219, 217, 233)).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    }
                    if control(ui, "×", egui::Color32::from_rgb(137, 48, 65), egui::Color32::WHITE).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
    }

    fn log(&mut self, message: impl Into<String>) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let line = format!("[{secs}] {}", message.into());
        self.logs.push(line.clone());
        if self.logs.len() > 600 { self.logs.remove(0); }
        let file = app_data_dir().join("launcher.log");
        if let Some(parent) = file.parent() { let _ = fs::create_dir_all(parent); }
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(file) { let _ = writeln!(f, "{line}"); }
    }
    fn save_config(&mut self) {
        let path = config_path();
        if let Some(parent) = path.parent() { let _ = fs::create_dir_all(parent); }
        self.status = match serde_json::to_string_pretty(&self.config) {
            Ok(text) => match fs::write(path, text) { Ok(()) => "Settings saved".into(), Err(e) => format!("Could not save settings: {e}") },
            Err(e) => format!("Could not encode settings: {e}"),
        };
    }
    fn refresh_saves(&mut self) {
        let selected = self.config.data_dir.trim();
        if selected.is_empty() {
            self.saves.clear();
            self.selected = None;
            return;
        }
        let mut queue = vec![PathBuf::from(selected)];
        let mut found = Vec::new();
        while let Some(dir) = queue.pop() {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    // `is_dir` follows symlinks. Skipping symlinked directories
                    // avoids loops and keeps a save scan inside the selected tree.
                    if entry.file_type().is_ok_and(|kind| kind.is_dir()) { queue.push(path); }
                    else if path.file_name().is_some_and(|n| n == "0") && asav_summary(&path).is_some() { found.push(path); }
                }
            }
        }
        found.sort();
        self.saves = found;
        if self.selected.as_ref().is_some_and(|path| !self.saves.contains(path)) {
            self.selected = None;
        }
    }
    fn set_env_if_selected(cmd: &mut Command, key: &str, value: &str) {
        if !value.is_empty() && value != "default" { cmd.env(key, value); }
    }
    fn launch(&mut self) {
        if self.child.is_some() { self.status = "The game is already running".into(); return; }
        if !path_exists(&self.config.larp_dir) || !path_exists(&self.config.game_dir) {
            self.status = "Choose valid runtime and game folders in Installation".into();
            self.log(self.status.clone()); return;
        }
        let root = PathBuf::from(self.config.larp_dir.trim());
        let runtime = if cfg!(target_os = "linux") { root.join("linux").join("run.sh") }
            else { root.join("bin").join("larp.exe") };
        let game = PathBuf::from(self.config.game_dir.trim()).join("game_scarlett_master.exe");
        if !runtime.is_file() || !game.is_file() {
            self.status = format!("Required file missing: {} or {}", runtime.display(), game.display());
            self.log(self.status.clone()); return;
        }
        let profile = self.config.profile.clone();
        let data = if self.config.data_dir.trim().is_empty() { String::new() }
            else { larp_data_root(&self.config.data_dir).display().to_string() };
        let mut cmd = if cfg!(target_os = "linux") {
            let mut command = Command::new("bash");
            command.current_dir(&root).arg(&runtime).arg(&game).args(["--console", profile.as_str()]);
            command
        } else {
            let mut command = Command::new(&runtime);
            command.current_dir(&root).arg("run").arg(&game).args(["--execute", "--console", profile.as_str()]);
            command
        };
        cmd.env("LARP_DATA_DIR", &data)
            .env("LARP_SKIP_INTRO", if self.config.skip_intro { "1" } else { "0" })
            .stdout(Stdio::piped()).stderr(Stdio::piped());
        if cfg!(target_os = "linux") && !self.config.proton_path.trim().is_empty() {
            cmd.env("PROTONPATH", self.config.proton_path.trim());
        }
        Self::set_env_if_selected(&mut cmd, "LARP_RESOLUTION", &self.config.resolution);
        Self::set_env_if_selected(&mut cmd, "LARP_FRAME_RATE", &self.config.frame_rate);
        Self::set_env_if_selected(&mut cmd, "LARP_UPSCALER", &self.config.upscaler);
        Self::set_env_if_selected(&mut cmd, "LARP_UPSCALER_SCALE", &self.config.upscaler_mode);
        Self::set_env_if_selected(&mut cmd, "LARP_TEXTURE_DETAIL", &self.config.texture_detail);
        if let Ok(mb) = self.config.stream_budget_mb.trim().parse::<u32>() {
            if (1..=1_048_576).contains(&mb) {
                if cfg!(target_os = "linux") { cmd.args(["--stream-budget", &mb.to_string()]); }
                else { cmd.args(["--stream-budget", &mb.to_string()]); }
            }
        }
        if cfg!(target_os = "linux") && self.config.skip_intro { cmd.args(["--", "-skipToIIS"]); }
        prepare_child_command(&mut cmd);

        self.log(format!("Starting {} ({profile})", runtime.display()));
        if !data.is_empty() {
            self.log(format!("Save data root requested: {data}"));
            let title_data = Path::new(&data).join("7952987A");
            for name in ["saves", "storage"] {
                self.log(format!("Save folder check: {} {}", title_data.join(name).display(), if title_data.join(name).is_dir() { "found" } else { "MISSING" }));
            }
            self.log(format!("Launcher detected {} ASAV save slot(s)", self.saves.len()));
        }
        let mut config_cmd = if cfg!(target_os = "linux") {
            let mut command = Command::new("bash");
            command.current_dir(&root).arg(&runtime).arg("--print-env").arg(&game);
            command
        } else {
            let mut command = Command::new(&runtime);
            command.current_dir(&root).arg("config");
            command
        };
        config_cmd.env("LARP_DATA_DIR", &data).stdout(Stdio::piped()).stderr(Stdio::piped());
        prepare_child_command(&mut config_cmd);
        match config_cmd.output() {
            Ok(out) => {
                for line in String::from_utf8_lossy(&out.stdout).lines() { self.log(format!("Runtime config: {line}")); }
                for line in String::from_utf8_lossy(&out.stderr).lines() { self.log(format!("Runtime config error: {line}")); }
            }
            Err(e) => self.log(format!("Could not query runtime paths: {e}")),
        }
        let (tx, rx) = mpsc::channel();
        match cmd.spawn() {
            Ok(mut child) => {
                if let Some(stdout) = child.stdout.take() {
                    let send = tx.clone();
                    thread::spawn(move || for line in BufReader::new(stdout).lines().flatten() { let _ = send.send(line); });
                }
                if let Some(stderr) = child.stderr.take() {
                    let send = tx.clone();
                    thread::spawn(move || for line in BufReader::new(stderr).lines().flatten() { let _ = send.send(format!("[stderr] {line}")); });
                }
                self.child = Some(child); self.log_rx = rx; self.status = "Game is running".into();
                self.log("Process started; output captured by Lyox");
                if self.config.discord_enabled { self.show_presence(); }
            }
            Err(e) => { self.status = format!("Launch failed: {e}"); self.log(self.status.clone()); }
        }
    }
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            match terminate_child(&mut child) {
                Ok(()) => { let _ = child.wait(); self.status = "Game process stopped".into(); self.log("Stop requested; game process terminated"); let _ = self.presence_tx.send(PresenceCommand::Clear); }
                Err(e) => { self.status = format!("Stop failed: {e}"); self.child = Some(child); }
            }
        } else { self.status = "No tracked game process is running".into(); }
    }
    fn collect_output(&mut self) {
        while let Ok(line) = self.log_rx.try_recv() { self.log(format!("LarpCity: {line}")); }
        while let Ok(line) = self.presence_rx.try_recv() { self.presence_status = line.clone(); self.log(line); }
        let outcome = if let Some(child) = self.child.as_mut() {
            match child.try_wait() { Ok(Some(s)) => Some(format!("LarpCity exited ({s})")), Err(e) => Some(format!("Could not check game process: {e}")), _ => None }
        } else { None };
        if let Some(message) = outcome { self.child = None; self.status = message.clone(); self.log(message); if self.config.discord_enabled { let _ = self.presence_tx.send(PresenceCommand::Clear); } }
    }
    fn presence_settings(&self) -> PresenceSettings {
        PresenceSettings {
            client_id: self.config.discord_client_id.trim().to_owned(),
            details: if self.config.discord_details.trim().is_empty() { "Playing in Lyox Launcher".into() } else { self.config.discord_details.trim().to_owned() },
            state: if self.config.discord_state.trim().is_empty() { "In game".into() } else { self.config.discord_state.trim().to_owned() },
        }
    }
    fn show_presence(&mut self) {
        let id = self.config.discord_client_id.trim();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
            self.presence_status = "Enter a numeric Discord Application ID first".into();
            return;
        }
        if self.presence_tx.send(PresenceCommand::Show(self.presence_settings())).is_err() {
            self.presence_status = "Discord presence worker is unavailable".into();
        } else { self.presence_status = "Connecting to Discord desktop...".into(); }
    }
    fn choose_dir(path: &mut String, title: &str) -> bool {
        if let Some(dir) = rfd::FileDialog::new().set_title(title).pick_folder() { *path = dir.display().to_string(); true } else { false }
    }
    fn save_browser(&mut self, ui: &mut egui::Ui) {
        ui.heading("Save library");
        ui.label("Choose your data folder, its 7952987A folder, or a folder inside it. Lyox scans nested ASAV slots and can back them up.");
        ui.horizontal(|ui| {
            if ui.text_edit_singleline(&mut self.config.data_dir).changed() { self.save_config(); self.refresh_saves(); }
            if ui.button("Browse").clicked() && Self::choose_dir(&mut self.config.data_dir, "Choose save data folder") { self.save_config(); self.refresh_saves(); }
            if ui.button("Refresh").clicked() { self.refresh_saves(); }
        });
        ui.separator();
        ui.label(format!("{} ASAV slot(s) detected", self.saves.len()));
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical().show(&mut cols[0], |ui| {
                if self.saves.is_empty() { ui.label("No ASAV saves found. Confirm the selected folder contains 7952987A\\saves and 7952987A\\storage."); }
                for path in self.saves.clone() {
                    let label = asav_summary(&path).unwrap_or_else(|| path.display().to_string());
                    if ui.selectable_label(self.selected.as_ref() == Some(&path), label).clicked() { self.selected = Some(path); }
                }
            });
            cols[1].heading("Save details");
            if let Some(path) = self.selected.clone() {
                cols[1].label(path.display().to_string());
                if let Some(info) = asav_summary(&path) {
                    cols[1].label(info);
                    cols[1].label(format!("ASAV container, {} bytes", fs::metadata(&path).map(|m| m.len()).unwrap_or_default()));
                    cols[1].label("The story payload is encrypted and integrity checked; Lyox will not guess at edits that could invalidate it.");
                }
                if cols[1].button("Create backup beside save").clicked() {
                    let backup = path.with_file_name(format!("{}.backup", path.file_name().unwrap_or_default().to_string_lossy()));
                    self.status = match fs::copy(&path, backup) { Ok(_) => "Save backup created".into(), Err(e) => format!("Backup failed: {e}") };
                    self.log(self.status.clone());
                }
            } else { cols[1].label("Select a detected save to inspect or back it up."); }
        });
    }
    fn discord_page(&mut self, ui: &mut egui::Ui) {
        ui.heading("Discord Rich Presence");
        ui.label("Show a custom activity on your Discord profile while a supported game fork is running.");
        ui.add_space(12.0);
        ui.checkbox(&mut self.config.discord_enabled, "Enable when launching LarpCity");
        ui.label("Discord's desktop app must be open. Create an application in the Discord Developer Portal and paste its Application ID below.");
        ui.hyperlink_to("Open Discord Developer Portal", "https://discord.com/developers/applications");
        ui.label("The application's registered name appears as the game; Details and State are the two lines shown under it.");
        ui.add_space(8.0);
        ui.label("Application ID");
        ui.add(egui::TextEdit::singleline(&mut self.config.discord_client_id).hint_text("Numeric ID from Developer Portal"));
        ui.label("Details");
        ui.add(egui::TextEdit::singleline(&mut self.config.discord_details).hint_text("Playing in Lyox Launcher").char_limit(128));
        ui.label("State");
        ui.add(egui::TextEdit::singleline(&mut self.config.discord_state).hint_text("In game").char_limit(128));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Save Discord settings").clicked() {
                self.save_config();
                if !self.config.discord_enabled { let _ = self.presence_tx.send(PresenceCommand::Clear); }
                else if self.child.is_some() { self.show_presence(); }
            }
            if ui.button("Test Presence").clicked() { self.show_presence(); }
            if ui.button("Clear Presence").clicked() { let _ = self.presence_tx.send(PresenceCommand::Clear); }
        });
        ui.add_space(8.0);
        ui.label(format!("Status: {}", self.presence_status));
    }
    fn credits_page(&mut self, ui: &mut egui::Ui) {
        ui.heading("Credits");
        ui.label("Lyox Launcher is an independent launcher for compatible VIctory-based forks.");
        ui.add_space(12.0);
        ui.group(|ui| {
            ui.label("Lyox");
            ui.label("Launcher project website");
            ui.hyperlink_to("lyox.net/Launcher", "https://lyox.net/Launcher");
            if ui.button("Open Lyox Launcher website").clicked() {
                self.status = match webbrowser::open("https://lyox.net/Launcher") {
                    Ok(()) => "Opened lyox.net/Launcher in your browser".into(),
                    Err(error) => format!("Could not open browser: {error}"),
                };
            }
        });
        ui.add_space(8.0);
        ui.label("The launcher does not include or distribute game files.");
    }
    fn graphics_page(&mut self, ui: &mut egui::Ui) {
        ui.heading("Graphics");
        ui.label("These options apply when LarpCity starts. Leave a setting on Default to keep the selected Series profile's behavior.");
        ui.add_space(12.0);
        egui::Grid::new("graphics_grid").num_columns(2).spacing([20.0, 14.0]).show(ui, |ui| {
            ui.label("Output resolution");
            egui::ComboBox::from_id_salt("resolution").selected_text(if self.config.resolution.is_empty() { "Default (profile)" } else { &self.config.resolution }).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.config.resolution, String::new(), "Default (profile)");
                for value in ["3840x2160", "2560x1440", "1920x1080", "1664x936", "1280x720"] { ui.selectable_value(&mut self.config.resolution, value.into(), value); }
            }); ui.end_row();
            ui.label("Frame-rate cap");
            egui::ComboBox::from_id_salt("fps").selected_text(if self.config.frame_rate.is_empty() { "Default" } else { &self.config.frame_rate }).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.config.frame_rate, String::new(), "Default"); for v in ["30", "40", "60"] { ui.selectable_value(&mut self.config.frame_rate, v.into(), v); }
            }); ui.end_row();
            ui.label("Upscaler");
            egui::ComboBox::from_id_salt("upscaler").selected_text(if self.config.upscaler.is_empty() { "Default" } else { &self.config.upscaler }).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.config.upscaler, String::new(), "Default");
                for (value, label) in [("dlss", "NVIDIA DLSS"), ("fsr", "AMD FSR"), ("dittosr", "DittoSR"), ("off", "Off")] { ui.selectable_value(&mut self.config.upscaler, value.into(), label); }
            }); ui.end_row();
            ui.label("Upscaler quality");
            egui::ComboBox::from_id_salt("scale").selected_text(if self.config.upscaler_mode.is_empty() { "Default" } else { &self.config.upscaler_mode }).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.config.upscaler_mode, String::new(), "Default");
                for v in ["native", "ultra quality", "quality", "balanced", "performance", "ultra performance"] { ui.selectable_value(&mut self.config.upscaler_mode, v.into(), v); }
            }); ui.end_row();
            ui.label("Texture detail");
            egui::ComboBox::from_id_salt("texture").selected_text(if self.config.texture_detail.is_empty() { "Default" } else { match self.config.texture_detail.as_str() { "0" => "Full", "1" => "1 level lower", "2" => "2 levels lower", _ => "Default" } }).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.config.texture_detail, String::new(), "Default");
                ui.selectable_value(&mut self.config.texture_detail, "0".into(), "Full");
                ui.selectable_value(&mut self.config.texture_detail, "1".into(), "1 level lower");
                ui.selectable_value(&mut self.config.texture_detail, "2".into(), "2 levels lower");
            }); ui.end_row();
            ui.label("Streaming budget (MiB)"); ui.horizontal(|ui| { ui.add(egui::TextEdit::singleline(&mut self.config.stream_budget_mb).hint_text("Default")); ui.label("Leave blank for profile default"); }); ui.end_row();
        });
        ui.add_space(18.0);
        ui.label("Lower resolutions and texture detail can reduce GPU memory use. LarpCity's supported output sizes and quality controls are used; settings take effect on the next launch.");
        if ui.button("Save graphics settings").clicked() { self.save_config(); }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.collect_output();
        ctx.request_repaint_after(Duration::from_millis(300));
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(12, 12, 19);
        visuals.window_fill = egui::Color32::from_rgb(19, 19, 29);
        visuals.selection.bg_fill = egui::Color32::from_rgb(120, 103, 232);
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(29, 29, 42);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(48, 45, 70);
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(109, 91, 220);
        ctx.set_visuals(visuals);

        if cfg!(target_os = "linux") {
            Self::window_chrome(ctx);
        }

        let accent = egui::Color32::from_rgb(169, 155, 255);
        let muted = egui::Color32::from_rgb(137, 134, 154);
        let mint = egui::Color32::from_rgb(131, 228, 206);
        egui::SidePanel::left("launcher_sidebar").exact_width(202.0).resizable(false).frame(egui::Frame::none().fill(egui::Color32::from_rgb(16, 16, 24)).inner_margin(egui::Margin::same(14.0))).show(ctx, |ui| {
            ui.add_space(8.0);
            ui.vertical(|ui| { ui.label(egui::RichText::new("LYOX").size(17.0).strong().color(egui::Color32::WHITE)); ui.label(egui::RichText::new("LAUNCHER").size(9.0).color(muted)); });
            ui.add_space(26.0); ui.label(egui::RichText::new("WORKSPACE").size(9.0).strong().color(muted)); ui.add_space(8.0);
            for (page, label) in [(Page::Home,"Overview"),(Page::Saves,"Save library"),(Page::Graphics,"Graphics"),(Page::Discord,"Discord presence"),(Page::Servers,"Servers"),(Page::Credits,"About Lyox"),(Page::Settings,"Installation")] {
                if page==Page::Servers && !cfg!(windows) { continue; } // AmericasM's game client is for Windows only.
                let selected=self.page==page; let txt=egui::RichText::new(label).size(13.0).color(if selected { egui::Color32::from_rgb(229,224,255) } else { muted });
                if ui.add_sized([ui.available_width(),39.0],egui::SelectableLabel::new(selected,txt)).clicked(){self.page=page;if page==Page::Servers{self.servers.open();}} ui.add_space(3.0);
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min),|ui|{ui.label(egui::RichText::new("Lyox Launcher  |  v0.2.1").size(10.0).color(muted));ui.separator();ui.label(egui::RichText::new(if self.child.is_some(){"GAME RUNNING"}else{"LAUNCHER READY"}).size(10.0).color(if self.child.is_some(){mint}else{muted}));});
        });        egui::TopBottomPanel::top("app_topbar").frame(egui::Frame::none().fill(egui::Color32::from_rgb(14,14,21)).inner_margin(egui::Margin {left:24.0,right:22.0,top:13.0,bottom:13.0})).show(ctx,|ui|{
            ui.horizontal(|ui|{ui.vertical(|ui|{let (title,sub)=match self.page{Page::Home=>("Overview","Your game, one click away"),Page::Saves=>("Save library","Browse and protect your save slots"),Page::Graphics=>("Graphics","Tune your next session"),Page::Discord=>("Discord presence","Customize your profile activity"),Page::Servers=>("Servers","Play with others through AmericasM"),Page::Credits=>("About Lyox","Project information and credits"),Page::Settings=>("Installation","Connect your game and runtime folders")};ui.label(egui::RichText::new(title).size(18.0).strong().color(egui::Color32::WHITE));ui.label(egui::RichText::new(sub).size(11.0).color(muted));});ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{if self.child.is_some(){if ui.add_sized([112.0,36.0],egui::Button::new(egui::RichText::new("Stop game").strong()).fill(egui::Color32::from_rgb(157,57,78))).clicked(){self.stop();}}else if ui.add_sized([112.0,36.0],egui::Button::new(egui::RichText::new("Launch").strong().color(egui::Color32::from_rgb(20,17,30))).fill(accent)).clicked(){self.launch();}ui.add_space(12.0);ui.label(egui::RichText::new(if self.child.is_some(){"RUNNING"}else{"READY"}).size(10.0).strong().color(if self.child.is_some(){mint}else{muted}));});});
        });        egui::CentralPanel::default().show(ctx, |ui| match self.page {
            Page::Home => {
                ui.add_space(20.0);
                ui.heading("Your game, one click away");
                ui.label("Launcher for VIctory-based forks such as larp and LarpCity");
                ui.add_space(20.0);
                ui.columns(2, |cols| {
                    cols[0].group(|ui| { ui.label("FORK PACKAGE"); ui.add_space(5.0); ui.label(if path_exists(&self.config.larp_dir) { "Ready" } else { "Choose a package in Settings" }); });
                    cols[1].group(|ui| { ui.label("GAME FILES"); ui.add_space(5.0); ui.label(if path_exists(&self.config.game_dir) { "Ready" } else { "Choose a game folder in Settings" }); });
                });
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.label("Launch profile");
                    egui::ComboBox::from_id_salt("profile_home").selected_text(&self.config.profile).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.config.profile, "series-s".into(), "Series S | lower GPU memory");
                        ui.selectable_value(&mut self.config.profile, "series-x".into(), "Series X | higher GPU memory");
                    });
                    if ui.button("Graphics settings").clicked() { self.page = Page::Graphics; }
                });
                ui.add_space(18.0);
                ui.group(|ui| {
                    ui.heading("Recent activity");
                    egui::ScrollArea::vertical().max_height(240.0).stick_to_bottom(true).show(ui, |ui| {
                        if self.logs.is_empty() { ui.label("Launcher messages and LarpCity process output will appear here."); }
                        for line in &self.logs { ui.monospace(line); }
                    });
                });
            }
            Page::Saves => self.save_browser(ui),
            Page::Graphics => self.graphics_page(ui),
            Page::Discord => self.discord_page(ui),
            Page::Servers => if let Some(status) = self.servers.page(ui, self.child.is_some()) { self.status = status; },
            Page::Credits => self.credits_page(ui),
            Page::Settings => {
                ui.add_space(14.0); ui.heading("Installation settings");
                ui.label("Choose each folder once; Lyox saves each selection automatically."); ui.add_space(12.0);
                ui.label(if cfg!(target_os = "linux") { "Larp Linux/Proton package folder (contains linux/run.sh)" } else { "VIctory fork package folder (contains bin\\larp.exe)" });
                ui.horizontal(|ui| { if ui.text_edit_singleline(&mut self.config.larp_dir).changed() { self.save_config(); }
                    if ui.button("Browse").clicked() && Self::choose_dir(&mut self.config.larp_dir, if cfg!(target_os = "linux") { "Choose Larp Linux/Proton package folder" } else { "Choose VIctory fork package folder" }) { self.save_config(); } });
                ui.add_space(8.0); ui.label(if cfg!(target_os = "linux") { "Game folder (contains game_scarlett_master.exe; run through Proton)" } else { "Game folder (contains game_scarlett_master.exe)" });
                ui.horizontal(|ui| { if ui.text_edit_singleline(&mut self.config.game_dir).changed() { self.save_config(); }
                    if ui.button("Browse").clicked() && Self::choose_dir(&mut self.config.game_dir, "Choose game folder") { self.save_config(); } });
                if cfg!(target_os = "linux") {
                    ui.add_space(8.0);
                    ui.label("Proton folder (contains proton; leave blank to let the runtime detect it)");
                    ui.horizontal(|ui| { if ui.text_edit_singleline(&mut self.config.proton_path).changed() { self.save_config(); }
                        if ui.button("Browse").clicked() && Self::choose_dir(&mut self.config.proton_path, "Choose Proton folder") { self.save_config(); } });
                    ui.label("Install Proton Experimental or GE-Proton in Steam, or select its installation folder here.");
                }
                ui.add_space(8.0); ui.label("Save data folder (contains 7952987A, or choose that folder itself)");
                ui.horizontal(|ui| { if ui.text_edit_singleline(&mut self.config.data_dir).changed() { self.save_config(); self.refresh_saves(); }
                    if ui.button("Browse").clicked() && Self::choose_dir(&mut self.config.data_dir, "Choose save data folder") { self.save_config(); self.refresh_saves(); } });
                ui.add_space(8.0); ui.checkbox(&mut self.config.skip_intro, "Skip the first intro video");
                ui.label("The launcher uses LARP_SKIP_INTRO=1. It does not skip later story movies.");
                if ui.button("Save settings").clicked() { self.save_config(); }
            }
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| { ui.horizontal(|ui| { ui.label(&self.status); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.label("Lyox | Local profile"); }); }); });
    }
}

fn launcher_icon() -> Option<egui::IconData> {
    use resvg::{tiny_skia, usvg};
    const SIDE: u32 = 128;
    let tree = usvg::Tree::from_str(include_str!("../Files/Images/Lx.svg"), &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(SIDE, SIDE)?;
    let svg_size = tree.size();
    let scale = (SIDE as f32 / svg_size.width()).min(SIDE as f32 / svg_size.height());
    let x = (SIDE as f32 - svg_size.width() * scale) * 0.5;
    let y = (SIDE as f32 - svg_size.height() * scale) * 0.5;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(x, y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(egui::IconData { rgba: pixmap.data().to_vec(), width: SIDE, height: SIDE })
}
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: {
            let mut viewport = egui::ViewportBuilder::default().with_inner_size([1180.0, 780.0])
                .with_min_inner_size([960.0, 650.0])
                .with_title("Lyox Launcher")
                .with_app_id("net.lyox.Launcher")
                .with_decorations(!cfg!(target_os = "linux"));
            if let Some(icon) = launcher_icon() { viewport = viewport.with_icon(icon); }
            viewport
        },
        ..Default::default()
    };
    eframe::run_native("Lyox Launcher", options, Box::new(|_| Ok(Box::<App>::default())))
}
