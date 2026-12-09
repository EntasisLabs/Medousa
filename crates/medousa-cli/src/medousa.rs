use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use anyhow::{Context, Result, bail};
use clap::Parser;

#[path = "operator/ask_cli.rs"]
mod ask_cli;
#[path = "operator/bot_cli.rs"]
mod bot_cli;
#[allow(dead_code, reason = "the daemon shares these legacy argv converters")]
#[path = "../../../src/bin/medousa/cli.rs"]
mod cli;
#[path = "operator/credentials_cli.rs"]
mod credentials_cli;
#[path = "../../../src/local_daemon_auth.rs"]
pub mod local_daemon_auth;
#[allow(dead_code, reason = "shared with daemon diagnostics")]
#[path = "../../../src/local_inference_cli.rs"]
mod local_inference_cli;
mod onboard_wizard;
#[path = "operator/http.rs"]
mod operator_http;
#[path = "operator/protocol.rs"]
mod operator_protocol;
#[path = "operator/packages_cli.rs"]
mod packages_cli;
#[path = "operator/pair_cli.rs"]
mod pair_cli;
#[path = "../../../src/paths.rs"]
pub mod paths;
#[path = "operator/project_cli.rs"]
mod project_cli;
#[path = "operator/workshop_http.rs"]
mod workshop_http;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    match cli::Cli::parse_from(&args).command {
        Some(cli::Commands::Ask(args)) => ask_cli::run_ask(args),
        Some(cli::Commands::Bot(args)) => bot_cli::run_bot(args),
        Some(cli::Commands::Project(args)) => project_cli::run_project(args),
        Some(cli::Commands::Credentials(args)) => credentials_cli::run_credentials(&args.rest),
        Some(cli::Commands::Pull(args)) => packages_cli::run_pull(&args.to_legacy()),
        Some(cli::Commands::Update(args)) => packages_cli::run_update(&args.to_legacy()),
        Some(cli::Commands::Packages(args)) => packages_cli::run_packages(&args.to_legacy()),
        Some(cli::Commands::Pair(args)) => pair_cli::run_pair(&args.to_legacy()),
        Some(cli::Commands::Models(args)) => {
            local_inference_cli::run_models_command(&args.to_legacy())
        }
        Some(cli::Commands::Workspace(args)) => workshop_http::run_workspace(&args.rest),
        Some(cli::Commands::Vault(args)) => workshop_http::run_vault(&args.rest),
        Some(cli::Commands::Onboard(setup)) if !setup.yes => run_interactive_setup(&args[1..]),
        Some(_) => run_engine_command(&args[1..]),
        None => {
            cli::print_operator_help(&paths::medousa_data_dir());
            Ok(())
        }
    }
}

fn engine_program() -> Result<PathBuf> {
    let name = format!("medousa_daemon{}", std::env::consts::EXE_SUFFIX);
    let binary = if std::env::var_os("MEDOUSA_MEDOUSA_DAEMON_BIN").is_some() {
        medousa_host::resolve_medousa_daemon_binary().map_err(anyhow::Error::msg)?
    } else {
        let installed = paths::medousa_data_dir().join("bin").join(&name);
        medousa_host::resolve_sibling_binary(&name)
            .or_else(|| installed.is_file().then_some(installed))
            .or_else(|| medousa_host::find_command_in_path(&name))
            .context("medousa_daemon is missing. Install the Medousa engine package to use this command.")?
    };
    // Older daemon builds accept --help but do not recognize maintenance modes.
    let probe = Command::new(&binary)
        .args([operator_protocol::PROBE, "--help"])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .context("check engine command support")?;
    if !probe.status.success()
        || String::from_utf8_lossy(&probe.stdout).trim() != operator_protocol::PROBE
    {
        bail!(
            "the installed medousa_daemon does not support this launcher's engine commands. Update the engine package."
        );
    }
    Ok(binary)
}

fn engine_command(binary: &Path, mode: &str, args: &[OsString]) -> Command {
    let mut command = Command::new(binary);
    if let Ok(launcher) = std::env::current_exe()
        && let Some(directory) = launcher.parent()
    {
        command.env(operator_protocol::LAUNCHER_DIR_ENV, directory);
    } else {
        command.env_remove(operator_protocol::LAUNCHER_DIR_ENV);
    }
    command
        .arg(mode)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    command
}

fn run_engine_command(args: &[OsString]) -> Result<()> {
    let binary = engine_program()?;
    let mut command = engine_command(&binary, operator_protocol::OPERATOR, args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec()).context("launch medousa_daemon")
    }
    #[cfg(not(unix))]
    {
        child_status(command.status().context("launch medousa_daemon")?);
        Ok(())
    }
}

fn run_interactive_setup(args: &[OsString]) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("interactive setup requires a TTY. Use '--yes' for non-interactive mode");
    }

    let binary = engine_program()?;
    let defaults = engine_command(&binary, operator_protocol::ONBOARD_BOOTSTRAP, args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .output()
        .context("load engine setup defaults")?;
    child_status(defaults.status);
    let bootstrap =
        serde_json::from_slice(&defaults.stdout).context("read engine setup defaults")?;
    drop(defaults);
    let Some(choices) = onboard_wizard::run(bootstrap)? else {
        println!("Setup canceled. No changes were saved.");
        return Ok(());
    };

    let mut child = engine_command(&binary, operator_protocol::ONBOARD_APPLY, args)
        .stdin(Stdio::piped())
        .spawn()
        .context("apply engine setup choices")?;
    let input = child.stdin.take().context("open engine setup input")?;
    let result = serde_json::to_writer(input, &choices);
    child_status(child.wait().context("wait for engine setup")?);
    result.context("write engine setup choices")
}

fn child_status(status: ExitStatus) {
    if !status.success() {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::exit(
                status
                    .code()
                    .or_else(|| status.signal().map(|signal| 128 + signal))
                    .unwrap_or(1),
            );
        }
        #[cfg(not(unix))]
        std::process::exit(status.code().unwrap_or(1));
    }
}
