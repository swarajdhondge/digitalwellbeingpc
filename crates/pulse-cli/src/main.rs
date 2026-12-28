//! `pulse`: reads what the Pulse service records. See `app` for the commands.

use pulse_cli::app::{CliApp, ERROR};
use pulse_cli::door::RealBackend;
use pulse_cli::texts;
use std::io::IsTerminal;
use std::sync::mpsc;
use std::time::Duration;

/// A service that does not answer must not hang the command line for ever. `start` and `stop` wait up to 15 seconds
/// each; this is the limit for the whole command.
const LIMIT: Duration = Duration::from_secs(60);

fn main() {
    // Update.exe sends `--veloapp-*` words to every program of the package and kills it after 15 s.
    pulse_update::hooks::exit_if_hook(None);
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `pulse mcp` serves MCP on standard input and output for as long as the client stays: no time limit, nothing else
    // may print.
    if args.first().is_some_and(|a| a.eq_ignore_ascii_case("mcp")) && args.len() == 1 {
        if let Err(e) = pulse_cli::mcp::serve(std::sync::Arc::new(RealBackend::mcp())) {
            eprintln!("{}", texts::format("Cli_Failed", &[&e]));
            std::process::exit(ERROR);
        }
        // A tool call that waits for a hung service may still hold a thread of the runtime; the client has closed, so
        // end now. Everything the protocol wrote is already out: it writes one line at a time.
        let _ = std::io::Write::flush(&mut std::io::stdout());
        std::process::exit(0);
    }
    // Colour only on a terminal, and only on Unix in stage 1 (a Windows console needs a mode switch first).
    let color = cfg!(unix) && std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let args_first_is_confirm = args.first().is_some_and(|a| a.eq_ignore_ascii_case("confirm"));
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
        let code = CliApp::new(&RealBackend::cli(), &mut out, &mut err, color).run(&args);
        let _ = tx.send(code);
    });
    // `pulse confirm` waits for a person to type: it has no time limit (the service ends a request after 300 s).
    let waits_for_person = args_first_is_confirm;
    let code = match if waits_for_person { rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected) } else { rx.recv_timeout(LIMIT) } {
        Ok(code) => code,
        Err(_) => {
            eprintln!("{}", texts::format("Cli_Failed", &["Pulse did not answer in time."]));
            ERROR
        }
    };
    std::process::exit(code);
}
