mod game;
mod global;
mod i18n;
mod umu;
mod utils;
use crate::{game::Game, umu::ensure_umu_run, utils::*};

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

const TAB_COUNT: usize = 5;
fn tab_titles(t: &i18n::Translations) -> [&'static str; TAB_COUNT] {
    [t.tab_config, t.tab_env, t.tab_dll_overrides, t.tab_cli_preview, t.tab_output]
}

static mut SINGLE_INSTANCE_VAL : Option<SingleInstance> = None;
static SINGLE_INSTANCE_VAL_LOCK: Once = Once::new();

fn main() -> io::Result<()> {
    let t = i18n::detect();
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
                println!("{}", t.already_running);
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
        .expect(t.no_config_dir)
        .join("Packrat");
    let config_path_for_watcher = config_path.clone();

    let protons = Arc::new(Mutex::new(String::new()));
    let protons_clone = Arc::clone(&protons);
    let proton_path = dirs::data_local_dir()
        .expect(t.no_local_dir)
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
            error_message_clone_umu.lock().unwrap().push_str(&t.umu_install_failed.replace("{}", &e.to_string()));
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
                        error_message_clone_arti.lock().unwrap().push_str(&t.arti_exited.replace("{}", &status.to_string()));
                    }
                }
            }
            Err(e) => {
                error_message_clone_arti.lock().unwrap().push_str(&t.arti_start_failed.replace("{}", &e.to_string()));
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
                    error_message_clone_watcher.lock().unwrap().push_str(&t.watcher_start_failed.replace("{}", &e.to_string()));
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
                        KeyCode::Char('l') | KeyCode::Right => {
                            tab_selection = (tab_selection + 1) % (TAB_COUNT as i8); continue;
                        }
                        KeyCode::Char('h') | KeyCode::Left => {
                            const TAB_COUNT_I8: i8 = TAB_COUNT as i8;
                            tab_selection = (tab_selection + TAB_COUNT_I8 - 1) % TAB_COUNT_I8; continue;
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
                            continue;
                        }
                        KeyCode::Char('k') | KeyCode::Up => {
                            let len = games_unwrapped.len();
                            let prev = games_list_state.selected().unwrap_or(0);
                            games_list_state.select(Some(if prev == 0 { len - 1 } else { prev - 1 }));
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
                                    error_message_unwrapped.push_str(t.specify_exe);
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

                            let inhibitor = ScreenInhibitor::new();

                            let liveness_wait = Arc::clone(&liveness);
                            let config_path_wait = config_path;
                            std::thread::spawn(move || {
                                let _ = child.wait();
                                liveness_wait.lock().unwrap().remove(&config_path_wait);
                                drop(inhibitor);
                            });

                            tab_selection = (TAB_COUNT as i8) - 1;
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
) {
    let t = i18n::detect();
    render_games(frame, games, protons, list_state, selected_game, tab_selection, liveness, t);
    render_controls(frame, show_controls, t);
    render_popup(frame, textarea, show_popup, t);
    error_popup(frame, error_message, t);
    render_delete(frame, confirming_delete, selected_game, t);
}

fn render_games(
    frame: &mut Frame,
    games: &Vec<Game>,
    protons: &str,
    list_state: &mut ListState,
    selected_game: Option<&Game>,
    tab_selection: &mut i8,
    liveness: &HashMap<String, (OwnedFd, OwnedFd)>,
    t: &i18n::Translations,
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
                return Line::from(Span::styled(format!("{}{}", stem, t.error_suffix), Color::Red));
            }
            if liveness.get(item.config_path.as_str()).is_some() {
                return Line::from(format!("{}{}", running_char, &item.name));
            }
            Line::from(item.name.as_str())
        })
        .collect();
    let block = Block::bordered()
        .title(t.games)
        .title_bottom(t.games_title_bottom);
    let list = List::new(items)
        .highlight_style(Modifier::REVERSED)
        .highlight_symbol("> ")
        .block(block);

    frame.render_stateful_widget(list, games_area, list_state);

    // Right half

    let mut block = Block::bordered();
    let right_half_area = block.inner(config_area);

    let selected_game: Option<&Game> = if let Some(game) = selected_game {
        Some(game)
    } else if !games.is_empty() && !list_state.selected().is_none() {
        games.get(list_state.selected().unwrap())
    } else {
        None
    };

    if let Some(game) = selected_game {
        block = block.title(game.name.as_str()).title_bottom(t.config_path.replace("{}", game.config_path.as_str()));

        match tab_selection {
            0 => {
                let proxy_str = game.tor_proxy.to_string();
                let no_network_str = game.no_network.to_string();
                let entries = [
                    (t.exe_path, game.game_path.as_str()),
                    (t.flags, game.flags.as_str()),
                    (t.prefix_path, game.prefix_path.as_str()),
                    (t.proton, game.proton.as_str()),
                    (t.available_protons, protons),
                    (t.tor_proxy_label, proxy_str.as_str()),
                    (t.no_network_label, no_network_str.as_str()),
                ];
                let inner_width = right_half_area.width.saturating_sub(2) as usize;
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
                frame.render_widget(para, right_half_area);
            }
            1 => {
                let rows = zebra_rows(
                    game.env_vars.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                );
                let table = Table::new(
                    rows,
                    [Constraint::Percentage(50), Constraint::Fill(1)],
                )
                .header(Row::new([t.name, t.value]).style(Style::new().bold()))
                .block(Block::bordered().title_bottom(t.inherit_global_values.replace("{}", &game.inherit_global_env.to_string())));

                frame.render_widget(table, right_half_area);
            }
            2 => {
                let rows = zebra_rows(
                    game.dll_overrides.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                );
                let table = Table::new(
                    rows,
                    [Constraint::Percentage(50), Constraint::Fill(1)],
                )
                .header(Row::new([t.name, t.value]).style(Style::new().bold()))
                .block(Block::bordered().title_bottom(t.inherit_global_values.replace("{}", &game.inherit_global_dll_overrides.to_string())));

                frame.render_widget(table, right_half_area);
            }
            3 => { frame.render_widget(game.render_command().block(Block::bordered()), right_half_area); }
            4 => {
                let output = game.console_output
                    .lock()
                    .unwrap()
                    .iter()
                    .cloned()
                    .collect::<Vec<String>>()
                    .join("\n");
                let inner_height = (right_half_area.height).saturating_sub(2) as usize;
                let total_lines = output.lines().count();
                let max_offset = total_lines.saturating_sub(inner_height) as u16;
                let para = Paragraph::new(output)
                    .scroll((max_offset, 0))
                    .wrap(Wrap { trim: true })
                    .block(Block::bordered());
                frame.render_widget(para, right_half_area);
            }
            _ => {}
        }

        let tabs = Tabs::new(tab_titles(t))
            .select(*tab_selection as usize)
            .divider(symbols::DOT);
        frame.render_widget(tabs, right_half_area + Offset::new(1, 0));
    }

    frame.render_widget(&block, config_area);
}

fn render_controls(frame: &mut Frame, show_controls: &bool, t: &i18n::Translations) {
    if !show_controls {
        return;
    }

    let area = frame
        .area()
        .centered(Constraint::Percentage(80), Constraint::Percentage(80));

    let controls = [
        ("↑/k", t.nav_up),
        ("↓/j", t.nav_down),
        ("←/h", t.nav_tab_left),
        ("→/l", t.nav_tab_right),
        ("a", t.ctl_add_game),
        ("Enter", t.ctl_run),
        ("r", t.ctl_run_exe),
        ("c", t.ctl_winecfg),
        ("w", t.ctl_wineconsole),
        ("d", t.ctl_regedit),
        ("p", t.ctl_control_panel),
        ("ctrl+q", t.ctl_stop),
        ("e", t.ctl_edit_config),
        ("E", t.ctl_edit_config_external),
        ("g", t.ctl_edit_global),
        ("G", t.ctl_edit_global_external),
        ("Delete", t.ctl_delete),
    ];
    let rows = zebra_rows(controls.into_iter());
    let table = Table::new(
        rows,
        [Constraint::Percentage(10), Constraint::Fill(1)],
    )
    .header(Row::new([t.key, t.description]).style(Style::new().bold()))
    .block(
        Block::bordered()
            .title(t.controls_title)
            .title_bottom(t.controls_title_bottom)
    );

    frame.render_widget(Clear, area);
    frame.render_widget(table, area);
}

fn render_popup(frame: &mut Frame, textarea: &mut TextArea, show_popup: &bool, t: &i18n::Translations) {
    if !*show_popup {
        return;
    }

    textarea.set_block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::LightBlue))
            .title(t.add_game)
            .title_bottom(t.add_game_title_bottom),
    );

    let area = frame
        .area()
        .centered(Constraint::Percentage(80), Constraint::Percentage(20));
    textarea.set_style(Style::default().fg(Color::Yellow));
    textarea.set_wrap_mode(WrapMode::Word);

    frame.render_widget(Clear, area);
    frame.render_widget(&*textarea, area);
}

fn error_popup(frame: &mut Frame, error_message: &String, t: &i18n::Translations) {
    if error_message.is_empty() { return; }

    let area = frame
        .area()
        .centered(Constraint::Percentage(80), Constraint::Percentage(20));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Red))
        .title(t.error)
        .title_bottom(t.enter_close);

    let paragraph = Paragraph::new(error_message.as_str())
        .wrap(Wrap { trim: true })
        .block(block);

    frame.render_widget(Clear, area);
    frame.render_widget(paragraph, area);
}

fn render_delete(frame: &mut Frame, confirming_delete: &bool, selected_game: Option<&Game>, t: &i18n::Translations) {
    if !*confirming_delete {
        return;
    }

    let Some(game) = selected_game else {
        return;
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Red))
        .title(t.delete_title.replace("{}", game.name.as_str()))
        .title_bottom(t.delete_title_bottom.replace("{}", game.prefix_path.as_str()));
    
    let text = Paragraph::new(t.delete_body)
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