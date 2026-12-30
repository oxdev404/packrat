# Packrat

A small, fast and powerful umu launcher TUI aimed at advanced users, security/privacy enthusiasts, and those who prefer the UNIX philosophy: ultra-minimalism and config files.

## Features

- Game configuration changes via `.toml` file edits. Can be done within the TUI or an external editor.
- Automatic umu and GE-Proton management
- Unique privacy and security features including:
    - Option to disable networking per game
    - Routing SOCKS5-capable and HTTP-proxy-aware clients via Tor
        - *DISCLAIMER: May work on clients that only utilize TCP traffic and respect the ALL_PROXY and HTTP(S)_PROXY environmental variables. The Tor network drops any UDP traffic so a vast majority of online multiplayer games will not work.* 
    - Wayland only (can be changed via flatpak overrides)
    - Bare minimum Flatpak permissions
- Micro-optimizations (yes, on a TUI). Packrat itself uses <5MB of memory and we strive to improve it however we can.
- Flatpak-first (and only) development

## Building

1. [Obtain Flathub's flatpak-builder Flatpak](https://github.com/flathub/org.flatpak.Builder)
2. From the root of the repo, run:
```shell
flatpak run --command=flathub-build org.flatpak.Builder --user --install --disable-rofiles-fuse packrat.yaml
```
[Learn more](https://docs.flathub.org/docs/for-app-authors/submission#build-and-install)

## AI Usage

AI was used only to assist in generating the UI translations (see `src/i18n.rs`).

## Special Thanks
- [Ratatui](https://ratatui.rs/)
- [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher)
- [GE-Proton](https://github.com/gloriouseggroll/proton-ge-custom)
- [Arti](https://arti.torproject.org/)
- [SerenityOS](https://serenityos.org/) for the [icon](https://emoji.serenityos.org/) (Copyright (c) 2018-2026, the SerenityOS developers) ([LICENSE](/LICENSE-ICON.txt))

## License

Packrat is licensed under GNU General Public License v3.0