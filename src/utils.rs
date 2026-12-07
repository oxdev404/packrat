use std::{fs, io::{self, Stdout}, os::fd::{FromRawFd, OwnedFd}, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

use native_dialog::DialogBuilder;
use ratatui::{Terminal, backend::CrosstermBackend, init, restore, style::{Color, Style}, widgets::Row};

use crate::{game::Game, global::GlobalConfig};

pub fn render_filechooser() -> Option<PathBuf> {
    let path = DialogBuilder::file()
        .set_location("~/Games")
        .add_filter("Executable", ["exe"])
        .add_filter("Batch file", ["bat"])
        .add_filter("Batch script", ["cmd"])
        .add_filter("PowerShell script", ["ps1"])
        .add_filter("Windows Installer package", ["msi"])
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
    protons.push("GE-Proton (default, auto-downloaded)".to_string());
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

const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE: u128 = 62;
const LEN: usize = 7;

pub fn encode_ms() -> String {
    let mut ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
    let mut buf = [b'0'; LEN];
    for i in (0..LEN).rev() {
        buf[i] = ALPHABET[(ts % BASE) as usize];
        ts /= BASE;
    }
    assert!(ts == 0, "timestamp exceeds {LEN} chars");
    String::from_utf8(buf.to_vec()).unwrap()
}