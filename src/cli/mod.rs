pub mod commands;
pub mod preferences;

use clap::{Parser, Subcommand, ValueEnum};
use mcopy::{
    i18n::{Language, t},
    profile::Settings,
};
use std::path::PathBuf;

pub fn parse(default_language: Language) -> Args {
    // Help and parse errors are produced before clap returns Args.
    let mut input = std::env::args_os().skip(1).take_while(|s| s != "--");
    let mut language = default_language;
    while let Some(value) = input.next() {
        let Some(arg) = value.to_str() else { continue };
        let name = if matches!(arg, "--language" | "--lang") {
            input.next().and_then(|v| v.into_string().ok())
        } else {
            arg.strip_prefix("--language=")
                .or_else(|| arg.strip_prefix("--lang="))
                .map(str::to_owned)
        };
        if let Some(name) = name
            && let Ok(lang) = Language::from_str(&name, true)
        {
            language = lang;
        }
    }
    language.select();
    Args::try_parse().unwrap_or_else(|error| {
        if mcopy::i18n::current() == Language::En {
            error.exit();
        }
        if error.use_stderr() {
            use clap::error::{ContextKind as Key, ErrorKind};
            let get = |key| {
                error.get(key).map(ToString::to_string).unwrap_or_default()
            };
            let arg = get(Key::InvalidArg);
            let value = get(Key::InvalidValue);
            let detail = match error.kind() {
                ErrorKind::MissingRequiredArgument => {
                    mcopy::tf!("Missing required argument: {arg}", arg = arg)
                },
                ErrorKind::ArgumentConflict => mcopy::tf!(
                    "{arg} cannot be used with {}.",
                    get(Key::PriorArg),
                    arg = arg
                ),
                ErrorKind::InvalidSubcommand => mcopy::tf!(
                    "Invalid command: {}",
                    get(Key::InvalidSubcommand)
                ),
                ErrorKind::UnknownArgument => {
                    mcopy::tf!("Unknown argument: {arg}", arg = arg)
                },
                _ if value.is_empty() => {
                    mcopy::tf!("Missing or invalid argument: {arg}", arg = arg)
                },
                _ => mcopy::tf!(
                    "Invalid value for {arg}: {value}",
                    arg = arg,
                    value = value
                ),
            };
            mcopy::errln!("{}: {detail}", t("Error"));
            if let Some(values) = error.get(Key::ValidValue) {
                mcopy::errln!("{} {values}", t("Possible values:"));
            }
            mcopy::errln!("{}", t("Use --help for usage information."));
        } else {
            let mut help = error.to_string();
            for label in [
                "Possible values:",
                "(see a summary with '-h')",
                "(see more with '--help')",
                "Usage:",
                "Commands:",
                "Arguments:",
                "Options:",
                "possible values:",
                "default:",
                "Print this message or the help of the given subcommand(s)",
                "Print help",
                "Print version",
            ] {
                help = help.replace(label, t(label));
            }
            mcopy::outln!("{help}");
        }
        std::process::exit(error.exit_code())
    })
}

#[derive(Parser, Debug)]
#[command(author, version, about = t("Asynchronous file and folder copy tool"))]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Commands>,

    #[arg(help = t("Source folder (legacy mode)"))]
    pub src: Option<PathBuf>,

    #[arg(help = t("Target folder (legacy mode)"))]
    pub dst: Option<PathBuf>,

    #[arg(long, short = 'j', global = true)]
    #[arg(help = t("Number of concurrent copy tasks"))]
    pub concurrency: Option<usize>,

    #[arg(long, value_enum, global = true)]
    #[arg(help = t("Existing files (paste prompts by default, terminal copies overwrite)"))]
    pub on_conflict: Option<mcopy::ConflictPolicy>,

    #[command(flatten)]
    pub options: Options,

    #[arg(long)]
    #[arg(help = t("Copy in bounded batches with an unknown total (direct copies only)"))]
    pub stream: bool,

    #[arg(long, conflicts_with = "stream")]
    #[arg(help = t("Checkpoint a verified direct copy for recovery after an interruption"))]
    pub resumable: bool,

    #[arg(long)]
    #[arg(help = t("Disable the terminal progress bars"))]
    pub no_progress: bool,
}

#[derive(clap::Args, Debug)]
pub struct Options {
    #[arg(long, global = true, value_enum, ignore_case = true, alias = "lang", help = t("Interface language (auto follows the system)"))]
    pub language: Option<Language>,
    #[arg(long, global = true, alias = "speed-limit", value_name = "MiB/s", help = t("Combined transfer limit in MiB/s (0 = unlimited)"))]
    pub limit: Option<u32>,
    #[arg(long, global = true, conflicts_with = "no_verify", help = t("Verify staged output with SHA-256"))]
    pub verify: bool,
    #[arg(long, global = true, help = t("Skip the optional output reread (recovery always verifies)"))]
    pub no_verify: bool,
    #[arg(long, global = true, conflicts_with = "no_history", help = t("Record a local history entry without paths"))]
    pub history: bool,
    #[arg(long, global = true, help = t("Do not record a history entry"))]
    pub no_history: bool,
}

impl Options {
    pub fn history_override(&self) -> Option<bool> {
        (self.history || self.no_history).then_some(self.history)
    }

    pub fn apply(&self, settings: &mut Settings) {
        if let Some(lang) = self.language {
            settings.language = lang;
        }
        if let Some(limit) = self.limit {
            settings.limit = limit;
        }
        if self.verify || self.no_verify {
            settings.verify = Some(self.verify);
        }
        if let Some(enabled) = self.history_override() {
            settings.history = enabled;
        }
    }
}

#[derive(Debug, ValueEnum, Clone, Copy)]
pub enum SettingsAction {
    Show,
    Set,
    Reset,
}

#[derive(Debug, ValueEnum, Clone, Copy)]
pub enum HistoryAction {
    Show,
    On,
    Off,
    Clear,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    #[command(about = t("Show, save or reset preferences (settings set uses the options below)"))]
    Settings {
        #[arg(value_enum, default_value = "show")]
        action: SettingsAction,
    },
    #[command(about = t("View, enable, disable or clear path-free copy history"))]
    History {
        #[arg(value_enum, default_value = "show")]
        action: HistoryAction,
    },
    #[cfg(not(mcopy_store))]
    #[command(alias = "install")]
    #[command(about = t("Register the file manager integration for the current user"))]
    ShellInstall,

    #[cfg(not(mcopy_store))]
    #[command(alias = "uninstall")]
    #[command(about = t("Remove the file manager integration"))]
    ShellUninstall {
        #[arg(long)]
        #[arg(help = t("Also remove the machine-wide entries left by mcopy 0.2"))]
        all_users: bool,
    },

    #[command(about = t("Copy paths into the clipboard"))]
    Copy {
        #[arg(required = true)]
        #[arg(help = t("Files or folders to copy"))]
        paths: Vec<PathBuf>,

        #[arg(long, short)]
        #[arg(help = t("Append to the existing clipboard payload"))]
        append: bool,

        /// Report failures in a window when launched by the file manager
        #[arg(long, hide = true)]
        shell: bool,
    },

    #[command(about = t("Read clipboard paths and copy them into the target folder"))]
    Paste {
        #[arg(help = t("Target folder"))]
        target: PathBuf,
    },

    #[command(about = t("Continue, restart or discard a checkpointed direct copy"))]
    Recover {
        #[arg(value_enum)]
        action: mcopy::copy::recovery::Action,
    },

    #[command(about = t("Clear the clipboard payload"))]
    Clear,

    #[command(about = t("Print what is currently copied"))]
    Status,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(mcopy_store)]
    #[test]
    fn store_owns_menu_registration() {
        use clap::CommandFactory;
        let cli = Args::command();
        for name in ["install", "uninstall", "shell-install", "shell-uninstall"]
        {
            assert!(cli.find_subcommand(name).is_none());
        }
        assert!(cli.find_subcommand("copy").is_some());
        assert!(cli.find_subcommand("paste").is_some());
    }

    #[test]
    fn only_file_manager_copy_requests_a_window() {
        let args = Args::try_parse_from([
            "mcopy", "copy", "--append", "--shell", "--", "a", "b",
        ])
        .unwrap();
        assert!(
            matches!(args.command, Some(Commands::Copy { shell: true, append: true, paths }) if paths.len() == 2)
        );
        let args =
            Args::try_parse_from(["mcopy", "copy", "--append", "a"]).unwrap();
        assert!(matches!(
            args.command,
            Some(Commands::Copy { shell: false, .. })
        ));
    }

    #[test]
    fn explorer_paste_uses_the_interactive_default_and_accepts_an_override() {
        let args =
            Args::try_parse_from(["mcopy", "paste", "--", r"C:\"]).unwrap();
        assert_eq!(args.on_conflict, None);
        let args = Args::try_parse_from([
            "mcopy",
            "paste",
            "dir",
            "--on-conflict",
            "skip",
        ])
        .unwrap();
        assert_eq!(args.on_conflict, Some(mcopy::ConflictPolicy::Skip));
    }
}
