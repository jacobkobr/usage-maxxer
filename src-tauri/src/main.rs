// Prevents an additional console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `usage-maxxer statusline` runs as the Claude Code status line helper:
    // read stdin, record usage, chain the user's original status line, exit.
    // It must never start the GUI or touch the single-instance lock.
    if std::env::args().nth(1).as_deref() == Some(umcore::brand::STATUSLINE_SUBCOMMAND) {
        let paths = umcore::paths::AppPaths::default_location();
        std::process::exit(umcore::providers::claude_statusline::run_helper(&paths));
    }
    usage_maxxer_lib::run();
}
