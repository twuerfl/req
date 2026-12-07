use clap::Parser;
use colored::Colorize;
use req_cli::cli::Cli;

fn main() {
    restore_sigpipe();
    let cli = Cli::parse();

    if let Err(e) = cli.run() {
        eprintln!("{}: {}", "Error".red(), e);
        std::process::exit(1);
    }
}

/// Rust ignores SIGPIPE, so writing to a closed pipe (`req list | head`)
/// makes `println!` panic. Restore the default action: the process ends
/// quietly like other command-line tools.
// REQ: LLR-0006
#[cfg(unix)]
fn restore_sigpipe() {
    // SAFETY: called once at start-up before any other thread exists; only
    // resets a signal disposition to its default.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[cfg(not(unix))]
fn restore_sigpipe() {}
