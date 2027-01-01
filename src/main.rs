// Hide the terminal window in Windows builds.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod cli;

use cli::{Args, Commands};
use cli::{commands, preferences};
use mcopy::profile::{Operation, Profile, Settings};
use std::time::Duration;
use std::time::Instant;

/// How long to wait for background Tokio work after the command returns.
///
/// The copy engine is cooperative: cancelling lets in-flight `fs::copy` calls
/// finish rather than tearing a file in half. This bounds that wait so a stuck
/// filesystem cannot keep the process alive indefinitely.
const RUNTIME_SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// Build the Tokio runtime by hand rather than using `#[tokio::main]`.
///
/// GPUI's event loop must own the real main thread — a hard requirement on
/// macOS — and `Application::run` blocks until the last window closes. Under
/// `#[tokio::main]` that block happens *inside* a runtime worker, so runtime
/// teardown at process exit could stall behind the UI. Owning the runtime here
/// keeps the UI on the main thread and makes shutdown explicit and bounded.
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            mcopy::errln!("{}: {error:#}", mcopy::i18n::t("Error"));
            std::process::ExitCode::FAILURE
        },
    }
}

fn run() -> anyhow::Result<()> {
    let mut settings = Profile::current().map(|p| p.load()).unwrap_or_default();
    let args = cli::parse(settings.language);
    args.options.apply(&mut settings);
    settings.language.select();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let operation = match &args.command {
        Some(Commands::Paste { .. }) => Some(Operation::Paste),
        Some(Commands::Recover { action })
            if !matches!(action, mcopy::copy::recovery::Action::Discard) =>
        {
            Some(Operation::Recovery)
        },
        None if args.src.is_some() && args.dst.is_some() => {
            Some(Operation::Copy)
        },
        _ => None,
    };
    let requested = args.options.history_override();
    let start = Instant::now();
    let result = runtime.block_on(dispatch(args, settings));
    if settings.history
        && let Some(operation) = operation
        && let Ok(profile) = Profile::current()
    {
        profile.record(requested, operation, start, result.is_ok());
    }

    // Drop the runtime with a deadline instead of letting `Drop` wait forever.
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN_GRACE);

    result
}

async fn dispatch(args: Args, settings: Settings) -> anyhow::Result<()> {
    match args.command {
        Some(Commands::Settings { action }) => {
            preferences::settings(action, &args.options)
        },
        Some(Commands::History { action }) => preferences::history(action),
        #[cfg(not(mcopy_store))]
        Some(Commands::ShellInstall) => commands::run_shell_install(),
        #[cfg(not(mcopy_store))]
        Some(Commands::ShellUninstall { all_users }) => {
            commands::run_shell_uninstall(all_users)
        },
        Some(Commands::Copy {
            paths,
            append,
            shell,
        }) => commands::run_copy(&paths, append, shell),
        Some(Commands::Recover { action }) => {
            commands::run_recovery(action, args.concurrency, settings.limit)
                .await
        },
        Some(Commands::Clear) => commands::run_clear(),
        Some(Commands::Status) => commands::run_status(),
        Some(Commands::Paste { target }) => {
            commands::run_paste(
                target,
                args.concurrency,
                args.on_conflict,
                settings,
            )
            .await
        },
        None => commands::dispatch_default(args, settings).await,
    }
}
