use std::{fs, io::{self, Stdout}, os::fd::{FromRawFd, OwnedFd}, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

use ashpd::desktop::inhibit::{InhibitFlags, InhibitOptions, InhibitProxy};
use native_dialog::DialogBuilder;
use ratatui::{Terminal, backend::CrosstermBackend, init, restore, style::{Color, Style}, widgets::Row};

use crate::{game::Game, global::GlobalConfig, i18n};

pub struct ScreenInhibitor {
    request: ashpd::desktop::Request<()>,
}

impl ScreenInhibitor {
    pub fn new() -> Option<Self> {
        let request = ashpd::zbus::block_on(async {
            let proxy = InhibitProxy::new().await.ok()?;
            let request = proxy
                .inhibit(
                    None,
                    InhibitFlags::IDLE,
                    InhibitOptions::default().set_reason("Game is running"),
                )
                .await
                .ok()?;
            Some(request)
        })?;

        Some(Self { request })
    }
}

impl Drop for ScreenInhibitor {
    fn drop(&mut self) {
        let request = &self.request;
        let _ = ashpd::zbus::block_on(async {
            let _ = request.close().await;
        });
    }
}

pub fn render_filechooser() -> Option<PathBuf> {
    let t = i18n::detect();
    let path = DialogBuilder::file()
        .set_location("~/Games")
        .add_filter(t.filter_executable, ["exe"])
        .add_filter(t.filter_batch_file, ["bat"])
        .add_filter(t.filter_batch_script, ["cmd"])
        .add_filter(t.filter_powershell_script, ["ps1"])
        .add_filter(t.filter_windows_installer, ["msi"])
        .open_single_file()
        .show()
        .unwrap();

    match path {
        Some(path) => Some(path),
        None => None,
    }
}

pub fn open_editor(path: &str, terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> io::Result<()> {
    restore();

    let result = edit::edit_file(path);

    init();
    terminal.clear()?;

    result
}

pub fn sanitize_filename(input: &str) -> String {
    let mut cleaned: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();

    const MAX: usize = 255;
    if cleaned.len() > MAX {
        let mut cut = MAX;
        while !cleaned.is_char_boundary(cut) {
            cut -= 1;
        }
        cleaned.truncate(cut);
    }

    cleaned
}

pub fn pipe_cloexec() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe { Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))) }
}

pub fn load_games(config_path: &Path) -> Vec<Game> {
    let mut games = Vec::new();
    if let Ok(entries) = fs::read_dir(config_path) {
        let global = GlobalConfig::load();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s == "_global")
            {
                continue;
            }
            games.push(Game::new(path, &global));
        }
        games.sort_by_key(|g| g.name.to_lowercase());
    }
    games
}

pub fn load_protons(proton_path: &Path) -> String {
    let mut protons = Vec::new();
    if let Ok(entries) = fs::read_dir(proton_path) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name() {
                    protons.push(name.to_string_lossy().into_owned());
                }
            }
        }
    }
    protons.push(i18n::detect().ge_proton_default.to_string());
    protons.join(", ")
}

pub fn zebra_rows<'a, I>(iter: I) -> Vec<Row<'a>>
where
    I: Iterator<Item = (&'a str, &'a str)>,
{
    iter.enumerate()
        .map(|(i, (name, value))| {
            let mut row = Row::new([name, value]);
            if i % 2 == 1 {
                row = row.style(Style::new().bg(Color::Rgb(28, 28, 38)));
            }
            row
        })
        .collect()
}

pub fn generate_unique_string() -> String {
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    const LEN: usize = 8;

    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;

    (0..LEN)
        .map(|_| {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let value = state.wrapping_mul(0x2545F4914F6CDD1D);
            CHARSET[(value >> 33) as usize % CHARSET.len()] as char
        })
        .collect()
}