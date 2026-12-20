mod game;
mod utils;
mod global;
mod umu;
use crate::{game::Game, utils::*, umu::ensure_umu_run};

use crossterm::event::{self, KeyCode, KeyModifiers};
use notify::{RecursiveMode, Watcher};
use ratatui::{
    Frame, layout::{Constraint, Layout, Offset}, style::{Color, Modifier, Style}, symbols, text::{Line, Span}, widgets::{Block, Borders, Clear, List, ListState, Paragraph, Row, Table, Tabs, Wrap},
};
use ratatui_textarea::{TextArea, WrapMode};
use single_instance::SingleInstance;
use std::{
    collections::{HashMap, VecDeque}, fs::{self, File}, io::{self, BufRead, BufReader, Read, Write}, os::{fd::{AsRawFd, FromRawFd, OwnedFd}, unix::process::CommandExt}, path::Path, process::{Command, Stdio}, sync::{Arc, Mutex, Once}, time::{Duration, SystemTime, UNIX_EPOCH},
};

static mut SINGLE_INSTANCE_VAL : Option<SingleInstance> = None;
static SINGLE_INSTANCE_VAL_LOCK: Once = Once::new();

fn main() -> io::Result<()> {
    let instance =  SingleInstance::new("io.Oxware.Packrat");
    match instance{
        Ok(inst) => {
            let single = inst.is_single();
            if single {
                unsafe {
                    SINGLE_INSTANCE_VAL_LOCK.call_once(|| {
                        SINGLE_INSTANCE_VAL = Some(inst);
                    })
                }
            } else {
                println!("Packrat is already running.");
                return Ok(());
            }
        },
        Err(e) => {
            eprintln!("{}", e);
            return Ok(());
        }
    }

    let error_message = Arc::new(Mutex::new(String::new()));
    let error_message_clone_umu = error_message.clone();
    let error_message_clone_arti = error_message.clone();
    let error_message_clone_watcher = error_message.clone();
    
    let games = Arc::new(Mutex::new(Vec::new()));
    let games_clone = Arc::clone(&games);
    let config_path = dirs::config_dir()
        .expect("could not determine config directory")
        .join("Packrat");
    let config_path_for_watcher = config_path.clone();

    let protons = Arc::new(Mutex::new(String::new()));
    let protons_clone = Arc::clone(&protons);
    let proton_path = dirs::data_local_dir()
        .expect("could not determine local directory")
        .join("Steam/compatibilitytools.d");
    let proton_path_for_watcher = proton_path.clone();

    if let Err(e) = std::fs::create_dir_all(&config_path) {
        error_message.lock().unwrap().push_str(&e.to_string());
    }
    if let Err(e) = std::fs::create_dir_all(&proton_path) {
        error_message.lock().unwrap().push_str(&e.to_string());
    }

    let global_path = config_path.join("_global.toml");
    if !global_path.is_file() {
        if let Err(e) = fs::write(&global_path, include_str!("../templates/_global.toml")) {
            error_message.lock().unwrap().push_str(&e.to_string());
        }
    }
    
    *games.lock().unwrap() = load_games(&config_path);
    *protons.lock().unwrap() = load_protons(&proton_path);    

    std::thread::spawn(move || {
        if let Err(e) = ensure_umu_run() {
            error_message_clone_umu.lock().unwrap().push_str(&format!("Failed to install umu: {e}"));
        }
    });

    std::thread::spawn(move || {
        let mut command = Command::new("arti");
        command
            .arg("proxy")
            .arg("-o")
            .arg("proxy.socks_listen = 19150")
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }

        match command.spawn() {
            Ok(mut child) => {
                if let Ok(status) = child.wait() {
                    if !status.success() {
                        error_message_clone_arti.lock().unwrap().push_str(&format!("arti exited with {status}"));
                    }
                }
            }
            Err(e) => {
                error_message_clone_arti.lock().unwrap().push_str(&format!("failed to start arti: {e}"));
            },
        }
        std::thread::park();
    });

    std::thread::spawn(move || {
        let config_path_for_callback = config_path_for_watcher.clone();
        let proton_path_for_callback = proton_path_for_watcher.clone();
        let mut watcher = notify::recommended_watcher(
            move |result: notify::Result<notify::Event>| match result {
                Ok(event) => {
                    if !event.kind.is_create() && !event.kind.is_remove() && !event.kind.is_modify()
                    {
                        return;
                    }
                    for path in &event.paths {
                        if path.starts_with(&config_path_for_callback) {
                            *games_clone.lock().unwrap() = load_games(&config_path_for_callback);
                        } else if path.starts_with(&proton_path_for_callback) {
                            let mut protons = protons_clone.lock().unwrap();
                            *protons = load_protons(&proton_path_for_callback);
                        }
                    }
                }
                Err(e) => {
                    error_message_clone_watcher.lock().unwrap().push_str(&format!("failed to start directory watcher: {e}"));
                }
            },
        )
        .expect("failed to create watcher");

        watcher
            .watch(&config_path_for_watcher, RecursiveMode::NonRecursive)
            .expect("failed to watch config directory");

        watcher
            .watch(&proton_path_for_watcher, RecursiveMode::NonRecursive)
            .expect("failed to watch proton directory");

        std::thread::park();
    });

    let liveness: Arc<Mutex<HashMap<String, (OwnedFd, OwnedFd)>>> = Arc::new(Mutex::new(HashMap::new()));

    let mut games_list_state = ListState::default().with_selected(Some(0));
    let mut textarea = TextArea::default();
    let mut show_controls = false;
    let mut show_popup = false;
    let mut confirming_delete = false;
    let mut tab_selection = 0;
    let mut cli_scroll_y = 0;
    let mut cli_scroll_x = 0;
    ratatui::run(|terminal| {
        loop {
            if games_list_state.selected().is_none() && !games.lock().unwrap().is_empty(){
                games_list_state = ListState::default().with_selected(Some(0));
            }
            terminal.draw(|frame| {
                let games_unwrapped = games.lock().unwrap();
                let selected_game = games_list_state
                    .selected()
                    .and_then(|index| games_unwrapped.get(index));
                render(
                    frame,
                    &games_unwrapped,
                    &protons.lock().unwrap(),
                    &mut games_list_state,
                    selected_game,
                    &mut textarea,
                    &mut tab_selection,
                    &liveness.lock().unwrap(),
                    &show_controls,
                    &show_popup,
                    &error_message.lock().unwrap(),
                    &confirming_delete,
                    &mut cli_scroll_y,
                    &mut cli_scroll_x,
                )
            })?;
            if event::poll(Duration::from_millis(ANIMATION_FRAME_TIME_MS as u64))? {
                if let Some(key) = event::read()?.as_key_press_event() {
                    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                        return Ok(());
                    }
                    if show_controls {
                        if key.code == KeyCode::Esc || key.code == KeyCode::Enter || key.code == KeyCode::Char('`') {
                            show_controls = false;
                        }
                        continue;
                    }
                    let mut error_message_unwrapped = error_message.lock().unwrap();
                    if !error_message_unwrapped.is_empty() {
                        match key.code {
                            KeyCode::Enter => {
                                error_message_unwrapped.clear();
                            }
                            _ => {}
                        }
                        continue;
                    }
                    if show_popup {
                        match key.code {
                            KeyCode::Esc => {
                                show_popup = false;
                                textarea.clear();
                            }
                            KeyCode::Enter => {
                                let text = &textarea.lines()[0];
                                if text.is_empty() { continue; }

                                let file_path = config_path
                                    .join(format!("{}-{}", sanitize_filename(&text), generate_unique_string()))
                                    .with_added_extension("toml");

                                let Some(exe_path) = render_filechooser() else {
                                    show_popup = false;
                                    textarea.clear();
                                    continue;
                                };

                                let mut file = match File::create_new(file_path) {
                                    Ok(f) => f,
                                    Err(e) => {
                                        error_message_unwrapped.push_str(&e.to_string());
                                        show_popup = false;
                                        textarea.clear();
                                        continue;
                                    }
                                };

                                let contents = include_str!("../templates/game.toml")
                                    .replace("__PACKRAT_GAME_NAME__", &text)
                                    .replace("__PACKRAT_GAME_PATH__", &exe_path.to_string_lossy());
                                if let Err(e) = file.write_all(contents.as_bytes()) {
                                    error_message_unwrapped.push_str(&e.to_string());
                                    continue;
                                }

                                show_popup = false;
                                textarea.clear();
                            }
                            _ => {
                                textarea.input(key);
                            }
                        }
                        continue;
                    }
                    match key.code {
                        KeyCode::PageUp => {
                            cli_scroll_y = cli_scroll_y.saturating_sub(1); continue;
                        }
                        KeyCode::PageDown => {
                            cli_scroll_y = cli_scroll_y.saturating_add(1); continue;
                        }
                        KeyCode::Home => {
                            cli_scroll_x = cli_scroll_x.saturating_sub(1); continue;
                        }
                        KeyCode::End => {
                            cli_scroll_x = cli_scroll_x.saturating_add(1); continue;
                        }
                        KeyCode::Char('l') | KeyCode::Right => {
                            tab_selection = (tab_selection + 1) % 4; continue;
                        }
                        KeyCode::Char('h') | KeyCode::Left => {
                            tab_selection = (tab_selection + 3) % 4; continue;
                        }
                        KeyCode::Char('g') => {
                            let path = config_path.join("_global.toml");
                            let _ = open_editor(path.to_str().unwrap(), terminal);
                            continue;
                        }
                        KeyCode::Char('G') => {
                            let path = config_path.join("_global.toml");
                            if let Err(e) = open::that_detached(path) {
                                error_message_unwrapped.push_str(&e.to_string());
                            }
                            continue;
                        }
                        KeyCode::Char('`') => { show_controls = true; continue; },
                        KeyCode::Char('a') => { show_popup = true; continue; },
                        _ => {}
                    }
                    let games_unwrapped = games.lock().unwrap();
                    let Some(selected_game) = games_list_state
                            .selected()
                            .and_then(|index| games_unwrapped.get(index)) else { continue; };
                    let mut liveness_unwrapped = liveness.lock().unwrap();
                    if confirming_delete {
                        match key.code {
                            KeyCode::Char('Y') | KeyCode::Char('y') => {
                                if !selected_game.config_path.is_empty() {
                                    liveness_unwrapped.remove(&selected_game.config_path);
                                    let _ = fs::remove_file(&selected_game.config_path);
                                }
                                if key.code == KeyCode::Char('Y') && !selected_game.prefix_path.is_empty() {
                                    let _ = fs::remove_dir_all(&selected_game.prefix_path);
                                }
                                
                                confirming_delete = false;
                            }
                            KeyCode::Char('n') | KeyCode::Esc => confirming_delete = false,
                            _ => {}
                        }
                        continue;
                    }
                    match key.code {
                        KeyCode::Char('j') | KeyCode::Down => {
                            let len = games_unwrapped.len();
                            let next = games_list_state.selected().unwrap_or(0);
                            games_list_state.select(Some(if next + 1 >= len { 0 } else { next + 1 }));
                            cli_scroll_y = 0;
                            cli_scroll_x = 0;
                            continue;
                        }
                        KeyCode::Char('k') | KeyCode::Up => {
                            let len = games_unwrapped.len();
                            let prev = games_list_state.selected().unwrap_or(0);
                            games_list_state.select(Some(if prev == 0 { len - 1 } else { prev - 1 }));
                            cli_scroll_y = 0;
                            cli_scroll_x = 0;
                            continue;
                        }
                        KeyCode::Enter |
                        KeyCode::Char('r') |
                        KeyCode::Char('c') |
                        KeyCode::Char('w') |
                        KeyCode::Char('d') |
                        KeyCode::Char('p') => {
                            let exe_path = match key.code {
                                KeyCode::Char('r') => {
                                    match render_filechooser() {
                                        Some(p) => Some(p),
                                        None => continue,
                                    }
                                }
                                KeyCode::Char('c') => Some(Path::new("winecfg").to_path_buf()),
                                KeyCode::Char('w') => Some(Path::new("wineconsole").to_path_buf()),
                                KeyCode::Char('d') => Some(Path::new("regedit").to_path_buf()),
                                KeyCode::Char('p') => Some(Path::new("control").to_path_buf()),
                                _ => None,
                            };

                            let (config_path, mut command, output, fwd_fd, liveness_fds) = {
                                let game = selected_game;
                                if !game.error.is_empty() { continue; }
                                if exe_path.is_none() && game.game_path.is_empty() {
                                    error_message_unwrapped.push_str("Please specify an .exe file");
                                    continue;
                                }
                                if liveness_unwrapped.contains_key(&game.config_path) {
                                    continue;
                                }

                                let (rx, tx) = match pipe_cloexec() {
                                    Ok(p) => p,
                                    Err(e) => { error_message_unwrapped.push_str(&e.to_string()); continue; }
                                };
                                // Duplicate the read end to a unique high fd number (avoids low-fd / portal env-fd collisions).
                                let fwd_fd = unsafe { libc::fcntl(rx.as_raw_fd(), libc::F_DUPFD, 900) };
                                if fwd_fd < 0 {
                                    error_message_unwrapped.push_str(&io::Error::last_os_error().to_string());
                                    continue;
                                }
                                let fwd = unsafe { OwnedFd::from_raw_fd(fwd_fd) };

                                let command = match exe_path.as_ref() {
                                    Some(p) => game.get_command(Some(p.as_path()), fwd_fd),
                                    None => game.get_command(None, fwd_fd),
                                };

                                (game.config_path.clone(), command, &game.console_output.clone(), fwd_fd, (tx, fwd))
                            };

                            // Clear CLOEXEC on the forwarded fd so it survives exec into flatpak-spawn.
                            unsafe {
                                command.pre_exec(move || {
                                    if libc::fcntl(fwd_fd, libc::F_SETFD, 0) == -1 {
                                        return Err(io::Error::last_os_error());
                                    }
                                    Ok(())
                                });
                            }

                            let mut child = match command
                                .stdin(Stdio::null())
                                .stdout(Stdio::piped())
                                .stderr(Stdio::piped())
                                .spawn()
                            {
                                Ok(child) => child,
                                Err(e) => { error_message_unwrapped.push_str(&e.to_string()); continue; }
                            };

                            liveness_unwrapped.insert(config_path.clone(), liveness_fds);

                            output.lock().unwrap().clear();

                            let stdout = child.stdout.take().expect("stdout should be piped");
                            let stderr = child.stderr.take().expect("stderr should be piped");
                            let output_stdout = Arc::clone(output);
                            let output_stderr = Arc::clone(output);
                            std::thread::spawn(move || capture_output(output_stdout, stdout));
                            std::thread::spawn(move || capture_output(output_stderr, stderr));

                            let liveness_wait = Arc::clone(&liveness);
                            let config_path_wait = config_path;
                            std::thread::spawn(move || {
                                let _ = child.wait();
                                liveness_wait.lock().unwrap().remove(&config_path_wait);
                            });

                            tab_selection = 3;
                            continue;
                        }
                        KeyCode::Char('e') => {
                            let path = selected_game.config_path.clone();
                            let _ = open_editor(&path, terminal);
                            continue;
                        }
                        KeyCode::Char('E') => {
                            let path = selected_game.config_path.clone();
                            if let Err(e) = open::that_detached(path) {
                                error_message_unwrapped.push_str(&e.to_string());
                            }
                            continue;
                        }
                        KeyCode::Char('q') => {
                            if !key.modifiers.contains(KeyModifiers::CONTROL) {
                                continue;
                            }
                            let config_path = selected_game.config_path.clone();
                            liveness_unwrapped.remove(&config_path);
                            continue;
                        }
                        KeyCode::Delete => { confirming_delete = true; continue; },
                        _ => {}
                    }
                }
            }
        }
    })
}

fn render(
    frame: &mut Frame,
    games: &Vec<Game>,
    protons: &str,
    list_state: &mut ListState,
    selected_game: Option<&Game>,
    textarea: &mut TextArea,
    tab_selection: &mut i8,
    liveness: &HashMap<String, (OwnedFd, OwnedFd)>,
    show_controls: &bool,
    show_popup: &bool,
    error_message: &String,
    confirming_delete: &bool,
    cli_scroll_y: &mut u16,
    cli_scroll_x: &mut u16,
) {
    render_games(frame, games, protons, list_state, selected_game, tab_selection, liveness, cli_scroll_y, cli_scroll_x);
    render_controls(frame, show_controls);
    render_popup(frame, textarea, show_popup);
    error_popup(frame, error_message);
    render_delete(frame, confirming_delete, selected_game);
}

fn render_games(
    frame: &mut Frame,
    games: &Vec<Game>,
    protons: &str,
    list_state: &mut ListState,
    selected_game: Option<&Game>,
    tab_selection: &mut i8,
    liveness: &HashMap<String, (OwnedFd, OwnedFd)>,
    cli_scroll_y: &mut u16,
    cli_scroll_x: &mut u16,
) {
    let layout = Layout::horizontal([Constraint::Percentage(20), Constraint::Fill(1)]);
    let [games_area, config_area] = frame.area().layout(&layout);

    // Left half

    let running_char = frame_char();
    let items: Vec<Line> = games
        .iter()
        .map(|item| {
            if !item.error.is_empty() {
                let stem = Path::new(&item.config_path)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                return Line::from(Span::styled(format!("{} (ERROR)", stem), Color::Red));
            }
            if liveness.get(item.config_path.as_str()).is_some() {
                return Line::from(format!("{}{}", running_char, &item.name));
            }
            Line::from(item.name.as_str())
        })
        .collect();
    let block = Block::bordered()
        .title("Games")
        .title_bottom("(`) = show controls");
    let list = List::new(items)
        .highlight_style(Modifier::REVERSED)
        .highlight_symbol("> ")
        .block(block);

    frame.render_stateful_widget(list, games_area, list_state);

    // Right half

    let mut block = Block::bordered();
    let inner = block.inner(config_area);
    let layout = Layout::vertical([Constraint::Percentage(50), Constraint::Fill(1)]).split(inner);

    let selected_game: Option<&Game> = if let Some(game) = selected_game {
        Some(game)
    } else if !games.is_empty() && !list_state.selected().is_none() {
        games.get(list_state.selected().unwrap())
    } else {
        None
    };

    if let Some(game) = selected_game {
        block = block.title(game.name.as_str()).title_bottom(format!("Config Path = {}", game.config_path));

        let lines = game.render_command();
        let max_scroll = (lines.len() as u16).saturating_sub(layout[0].height.saturating_sub(2));
        *cli_scroll_y = (*cli_scroll_y).min(max_scroll);
        let max_line_width = lines.iter().map(|l| l.width() as u16).max().unwrap_or(0);
        let max_scroll_x = max_line_width.saturating_sub(layout[0].width.saturating_sub(2));
        *cli_scroll_x = (*cli_scroll_x).min(max_scroll_x);
        let preview_cmd = Paragraph::new(lines).scroll((*cli_scroll_y, *cli_scroll_x)).block(
            Block::bordered()
                .title("CLI Preview")
                .title_bottom("PageUp = scroll up, PageDown = scroll down, Home = scroll left, End = scroll right")
        );

        frame.render_widget(preview_cmd, layout[0]);

        match tab_selection {
            0 => {
                let proxy_str = game.tor_proxy.to_string();
                let no_network_str = game.no_network.to_string();
                let entries = [
                    ("Exe Path", game.game_path.as_str()),
                    ("Flags", game.flags.as_str()),
                    ("Prefix Path", game.prefix_path.as_str()),
                    ("Proton", game.proton.as_str()),
                    ("Available Protons", protons),
                    ("Proxy SOCKS5-capable and HTTP-proxy-aware clients via Tor?", proxy_str.as_str()),
                    ("Disable networking?", no_network_str.as_str()),
                ];
                let inner_width = layout[1].width.saturating_sub(2) as usize;
                let text: Vec<Line> = entries.iter().enumerate().map(|(i, (label, value))| {
                    let bg = if i % 2 == 1 { Style::new().bg(Color::Rgb(28, 28, 38)) } else { Style::new() };
                    let mut line = Line::from(vec![
                        Span::styled(*label, bg.fg(Color::Cyan).bold()),
                        Span::styled(": ", bg),
                        Span::styled(*value, bg),
                    ]);
                    let fill = inner_width.saturating_sub(line.width());
                    line.spans.push(Span::styled(" ".repeat(fill), bg));
                    line
                }).collect();          

                let para = Paragraph::new(text).wrap(Wrap { trim: true }).block(Block::bordered());
                frame.render_widget(para, layout[1]);
            }
            1 => {
                let rows = zebra_rows(
                    game.env_vars.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                );
                let table = Table::new(
                    rows,
                    [Constraint::Percentage(50), Constraint::Fill(1)],
                )
                .header(Row::new(["Name", "Value"]).style(Style::new().bold()))
                .block(Block::bordered().title_bottom(format!("Inherit global values = {}", game.inherit_global_env)));

                frame.render_widget(table, layout[1]);
            }
            2 => {
                let rows = zebra_rows(
                    game.dll_overrides.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                );
                let table = Table::new(
                    rows,
                    [Constraint::Percentage(50), Constraint::Fill(1)],
                )
                .header(Row::new(["Name", "Value"]).style(Style::new().bold()))
                .block(Block::bordered().title_bottom(format!("Inherit global values = {}", game.inherit_global_dll_overrides)));

                frame.render_widget(table, layout[1]);
            }
            3 => {
                let output = game.console_output
                    .lock()
                    .unwrap()
                    .iter()
                    .cloned()
                    .collect::<Vec<String>>()
                    .join("\n");
                let inner_height = (layout[1].height).saturating_sub(2) as usize;
                let total_lines = output.lines().count();
                let max_offset = total_lines.saturating_sub(inner_height) as u16;
                let para = Paragraph::new(output)
                    .scroll((max_offset, 0))
                    .wrap(Wrap { trim: true })
                    .block(Block::bordered());
                frame.render_widget(para, layout[1]);
            }
            _ => {}
        }

        let tabs = Tabs::new(vec!["Config", "Environmental Variables", "DLL Overrides", "Output"])
            .select(*tab_selection as usize)
            .divider(symbols::DOT);
        frame.render_widget(tabs, layout[1] + Offset::new(1, 0));
    }

    frame.render_widget(&block, config_area);
}

fn render_controls(frame: &mut Frame, show_controls: &bool) {
    if !show_controls {
        return;
    }

    let area = frame
        .area()
        .centered(Constraint::Percentage(80), Constraint::Percentage(80));

    let controls = [
        ("↑/k", "Navigate up"),
        ("↓/j", "Navigate down"),
        ("←/h", "Navigate tabs left"),
        ("→/l", "Navigate tabs right"),
        ("a", "Add a game"),
        ("Enter", "Run the selected game"),
        ("r", "Run a specific .exe in the selected game's prefix"),
        ("c", "Run winecfg for the selected game's prefix"),
        ("w", "Run wineconsole for the selected game's prefix"),
        ("d", "Run regedit for the selected game's prefix"),
        ("p", "Open the control panel for the selected game's prefix"),
        ("ctrl+q", "Stop the selected game"),
        ("e", "Edit the selected game's config file"),
        ("E", "Edit the selected game's config file via external editor"),
        ("g", "Edit the global config file"),
        ("G", "Edit the global config file via external editor"),
        ("Delete", "Delete the selected game"),
    ];
    let rows = zebra_rows(controls.into_iter());
    let table = Table::new(
        rows,
        [Constraint::Percentage(10), Constraint::Fill(1)],
    )
    .header(Row::new(["Key", "Description"]).style(Style::new().bold()))
    .block(
        Block::bordered()
            .title("Controls")
            .title_bottom("Esc/Enter/(`) = close")
    );

    frame.render_widget(Clear, area);
    frame.render_widget(table, area);
}

fn render_popup(frame: &mut Frame, textarea: &mut TextArea, show_popup: &bool) {
    if !*show_popup {
        return;
    }

    textarea.set_block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::LightBlue))
            .title("Add Game")
            .title_bottom("esc = cancel, enter = confirm and proceed to .exe file selection"),
    );

    let area = frame
        .area()
        .centered(Constraint::Percentage(80), Constraint::Percentage(20));
    textarea.set_style(Style::default().fg(Color::Yellow));
    textarea.set_wrap_mode(WrapMode::Word);

    frame.render_widget(Clear, area);
    frame.render_widget(&*textarea, area);
}

fn error_popup(frame: &mut Frame, error_message: &String) {
    if error_message.is_empty() { return; }

    let area = frame
        .area()
        .centered(Constraint::Percentage(80), Constraint::Percentage(20));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Red))
        .title("Error")
        .title_bottom("Enter = close");

    let paragraph = Paragraph::new(error_message.as_str())
        .block(block);

    frame.render_widget(Clear, area);
    frame.render_widget(paragraph, area);
}

fn render_delete(frame: &mut Frame, confirming_delete: &bool, selected_game: Option<&Game>) {
    if !*confirming_delete {
        return;
    }

    let Some(game) = selected_game else {
        return;
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Red))
        .title(format!("Delete \"{}\"?", game.name.as_str()))
        .title_bottom(format!("n = no, y = yes, Y = yes and delete prefix ({})", game.prefix_path));
    
    let text = Paragraph::new("This will not delete your game files and only remove it from your library.")
            .wrap(Wrap { trim: true })
            .block(block);

    let area = frame
        .area()
        .centered(Constraint::Percentage(80), Constraint::Percentage(20));

    frame.render_widget(Clear, area);
    frame.render_widget(text, area);
}

fn capture_output(output: Arc<Mutex<VecDeque<String>>>, stream: impl Read) {
    const MAX_LINES: usize = 100;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
        let mut buf = output.lock().unwrap();
        buf.push_back(line.trim_end_matches(['\r', '\n']).to_string());
        if buf.len() > MAX_LINES {
            buf.pop_front();
        }
        line.clear();
    }
}

const FRAMES: [&str; 35] = [
    "⠁", "⠂", "⠄", "⡀", "⡈", "⡐", "⡠", "⣀", "⣁", "⣂", "⣄", "⣌",
    "⣔", "⣤", "⣥", "⣦", "⣮", "⣶", "⣷", "⣿", "⡿", "⠿", "⢟", "⠟",
    "⡛", "⠛", "⠫", "⢋", "⠋", "⠍", "⡉", "⠉", "⠑", "⠡", "⢁",
];
const ANIMATION_FRAME_TIME_MS: u128 = 80;
fn frame_char() -> &'static str {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    FRAMES[(ms / ANIMATION_FRAME_TIME_MS) as usize % FRAMES.len()]
}