use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use serde::Deserialize;
use std::{cell::RefCell, collections::{BTreeMap, VecDeque}, fs, path::{Path, PathBuf}, process::Command, sync::{Arc, Mutex}};
use crate::global::*;

const SUPERVISOR: &str = r#"TAG="$1"; FD="$2"; shift 2
    [ -e "/proc/self/fd/$FD" ] || { echo "supervisor: fd $FD not forwarded" >&2; exit 1; }
    cleanup() {
        for sig in TERM KILL KILL; do
            for d in /proc/[0-9]*; do
                p="${d#/proc/}"
                [ "$p" = "$$" ] && continue
                [ "$p" = 1 ] && continue
                kill "-$sig" "$p" 2>/dev/null
            done
            sleep 1
        done
    }
    trap cleanup EXIT
    trap 'exit 0' TERM INT HUP
    "$@" &
    GAME=$!
    ( IFS= read -r _ <&$FD ; kill -TERM "$GAME" 2>/dev/null ) &
    wait "$GAME" 2>/dev/null
    exit 0
    "#;

fn default_prefix_path(stem: &str) -> String {
    match dirs::home_dir() {
        Some(home) => format!("{}/Games/Packrat/{}", home.to_string_lossy(), stem),
        None => format!("~/Games/Packrat/{}", stem),
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct Game {
    pub name: String,
    pub game_path: String,
    pub prefix_path: String,
    pub flags: String,

    #[serde(default = "default_no_network")]
    pub no_network: bool,

    #[serde(default = "default_tor_proxy")]
    pub tor_proxy: bool,

    #[serde(default = "default_proton")]
    pub proton: String,

    #[serde(rename = "env", default)]
    pub env_vars: BTreeMap<String, String>,

    #[serde(rename = "inherit_global_env", default = "default_inherit_global_env")]
    pub inherit_global_env: bool,

    #[serde(rename = "dll_overrides", default, deserialize_with = "deserialize_dll_overrides")]
    pub dll_overrides: BTreeMap<String, String>,

    #[serde(rename = "inherit_global_dll_overrides", default = "default_inherit_global_dll_overrides")]
    pub inherit_global_dll_overrides: bool,

    #[serde(skip)]
    pub config_path: String,
    #[serde(skip)]
    pub error: String,
    #[serde(skip)]
    pub console_output: Arc<Mutex<VecDeque<String>>>,
    #[serde(skip)]
    pub preview: RefCell<Option<Vec<Line<'static>>>>,
}

impl Game {
    pub fn new(path: PathBuf, global: &GlobalConfig) -> Self {
        if path.is_file() && path.extension().is_some_and(|ext| ext == "toml") {
            let contents = fs::read_to_string(&path).unwrap_or_default();
            let parsed = toml::from_str::<Game>(&contents);
            match parsed {
                Ok(mut cfg) => {
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_string();
                    cfg.config_path = path.into_os_string().into_string().unwrap();
                    if cfg.prefix_path.is_empty() {
                        cfg.prefix_path = default_prefix_path(&stem);
                    }
                    cfg.merge_global(global);
                    return cfg;
                },
                Err(e) => {
                    let mut game = Game::default();
                    game.config_path = path.into_os_string().into_string().unwrap();
                    game.error = e.to_string();
                    game.merge_global(global);
                    return game;
                }
            }
        }

        let mut game = Game::default();
        game.config_path = path.into_os_string().into_string().unwrap();
        game.merge_global(global);
        game
    }

    pub fn get_command(&self, exe_override: Option<&Path>, fwd_fd: i32) -> Command {
        let mut output = Command::new("flatpak-spawn");
        output.args([
            "--clear-env",
            "--watch-bus"
        ]);

        if self.no_network {
            output.arg("--no-network");
        }
        for (k, v) in &self.env_vars {
            output.arg(format!("--env={k}={v}"));
        }
        if !self.dll_overrides.is_empty() {
            let winedll: String = self.dll_overrides
                .iter().map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>().join(";");
            output.arg(format!("--env=WINEDLLOVERRIDES=\"{winedll}\""));
        }
        output.args([
            format!("--env=WINEPREFIX={}", self.prefix_path),
            format!("--env=PROTONPATH={}", self.proton)
        ]);
        if self.tor_proxy {
            output.args([
                "--env=ALL_PROXY=socks5h://localhost:19150",
                "--env=HTTP_PROXY=http://localhost:19150",
                "--env=HTTPS_PROXY=http://localhost:19150"
            ]);
        }

        output.args([
            format!("--forward-fd={fwd_fd}").as_str(),
            "/usr/bin/bash",
            "-c",
            SUPERVISOR,
            "packrat",
            &self.config_path,
            &fwd_fd.to_string()
        ]);
        output.arg(dirs::data_local_dir().unwrap().join("umu-run"));
        let exe: &Path = exe_override.as_deref().unwrap_or_else(|| Path::new(&self.game_path));
        let dir = exe.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        output.current_dir(dir).arg(exe);
        let no_flags_exes = [
            Path::new("winecfg"),
            Path::new("wineconsole"),
            Path::new("regedit"),
            Path::new("control")
        ];
        if !no_flags_exes.contains(&exe) {
            for flag in self.flags.split(' ') {
                if !flag.is_empty() {
                    output.arg(flag);
                }
            }
        }
        output
    }

    pub fn render_command(&self) -> Vec<Line<'static>> {
        if !self.error.is_empty() {
            if let Some(p) = self.preview.borrow().as_ref() {
                return p.clone();
            }
            let p = vec![Line::from(Span::styled(self.error.clone(), Style::default().fg(Color::Red)))];
            *self.preview.borrow_mut() = Some(p.clone());
            return p;
        }

        if let Some(p) = self.preview.borrow().as_ref() {
            return p.clone();
        }

        let cmd = self.get_command(None, 0);
        let program = cmd.get_program().to_string_lossy().into_owned();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let supervisor_script = vec!["/usr/bin/bash", "-c", SUPERVISOR, "packrat", &self.config_path, "0"];
        
        let mut tokens = vec![program];
        tokens.extend(args);

        if let Some(pos) = tokens.windows(supervisor_script.len()).position(|w| w == supervisor_script.as_slice()) {
            tokens.splice(pos..pos + supervisor_script.len(), ["<SUPERVISOR_SCRIPT>".to_string()]);
        }

        let mut lines = Vec::new();
        let mut stop_coloring = false;
        let mut current_line = Vec::new();
        for token in tokens {
            let span = match token {
                t if stop_coloring => Span::raw(t),
                t if t == "<SUPERVISOR_SCRIPT>" => Span::styled(t, Style::default().fg(Color::DarkGray)),
                t if t == "flatpak-spawn" => Span::styled(t, Style::default().fg(Color::Yellow)),
                t if t.starts_with("--env=WINEDLLOVERRIDES") => Span::styled(t, Style::default().fg(Color::LightCyan)),
                t if t.starts_with("--env=WINEPREFIX") => Span::styled(t, Style::default().fg(Color::Cyan)),
                t if t.starts_with("--env=PROTONPATH") => Span::styled(t, Style::default().fg(Color::Blue)),
                t if t.starts_with("--env=ALL_PROXY") || t.starts_with("--env=HTTP_PROXY") || t.starts_with("--env=HTTPS_PROXY") => Span::styled(t, Style::default().fg(Color::Magenta)),
                t if t.starts_with("--env") => Span::styled(t, Style::default().fg(Color::Green)),
                t if t.starts_with("--") => Span::styled(t, Style::default().fg(Color::LightYellow)),
                t if t == dirs::data_local_dir().unwrap().join("umu-run") => Span::styled(t, Style::default().fg(Color::LightBlue)),
                t => { stop_coloring = true; Span::raw(t) },
            };
            if stop_coloring {
                current_line.push(span);
                current_line.push(Span::raw(" "));
            } else {
                if !current_line.is_empty() {
                    lines.push(Line::from(std::mem::take(&mut current_line)));
                }
                lines.push(Line::from(vec![span]));
            }
        }
        if !current_line.is_empty() {
            lines.push(Line::from(current_line));
        }

        *self.preview.borrow_mut() = Some(lines.clone());
        lines
    }

    fn merge_global(&mut self, global: &GlobalConfig) {
        if self.inherit_global_env {
            for (k, v) in &global.env_vars {
                self.env_vars.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if self.inherit_global_dll_overrides {
            for (k, v) in &global.dll_overrides {
                self.dll_overrides.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
    }
}