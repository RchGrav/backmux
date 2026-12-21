//! Slim standalone remote PTY holder binary (`backmux-holder`).
//! Compiled without `axum`, `tokio`, `rusqlite`, `instant-acme`, `reqwest`,
//! or `libth/player` via:
//!   cargo build --locked --release --no-default-features --features holder-tls -p backmux --bin backmux-holder

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = backmux::holder::cli::run_cli(&args).unwrap_or_else(|e| {
        eprintln!("backmux-holder: {e}");
        1
    });
    std::process::exit(code);
}
