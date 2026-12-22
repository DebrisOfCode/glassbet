// No console window behind release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = std::path::Path::new(args.get(2).map_or("selftest.db", String::as_str));
    match args.get(1).map(String::as_str) {
        Some("--selftest") => glassbet_lib::cli::selftest(path),
        Some("--rank") => glassbet_lib::cli::rank(path),
        Some("--check") => glassbet_lib::cli::check(path),
        _ => glassbet_lib::run(),
    }
}
