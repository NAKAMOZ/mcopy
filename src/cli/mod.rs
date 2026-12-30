pub mod commands;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(author, version, about = "Asynchronous file and folder copy tool")]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Source folder (legacy mode)
    pub src: Option<PathBuf>,

    /// Target folder (legacy mode)
    pub dst: Option<PathBuf>,

    /// Number of concurrent copy tasks
    #[arg(long, short = 'j', global = true)]
    pub concurrency: Option<usize>,

    /// Existing files (paste prompts by default, terminal copies overwrite)
    #[arg(long, value_enum, global = true)]
    pub on_conflict: Option<mcopy::ConflictPolicy>,

    /// Verify with SHA-256 (default for direct copies, skips the Paste choice)
    #[arg(long, global = true)]
    pub verify: bool,

    /// Copy in bounded batches with an unknown total (direct copies only)
    #[arg(long)]
    pub stream: bool,

    /// Checkpoint a verified direct copy for recovery after an interruption
    #[arg(long, conflicts_with = "stream")]
    pub resumable: bool,

    /// Disable the terminal progress bars
    #[arg(long)]
    pub no_progress: bool,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Register the file manager integration for the current user
    ///
    /// `install` is kept as an alias so scripts written against 0.2 keep
    /// working, even though the name is now a little misleading: application
    /// installation is the installer's job, and this only registers menus.
    #[cfg(not(mcopy_store))]
    #[command(alias = "install")]
    ShellInstall,

    /// Remove the file manager integration
    #[cfg(not(mcopy_store))]
    #[command(alias = "uninstall")]
    ShellUninstall {
        /// Also remove the machine-wide entries left by mcopy 0.2
        ///
        /// This is the only operation that needs administrator rights, and it
        /// exists solely to clean up after the previous version.
        #[arg(long)]
        all_users: bool,
    },

    /// Copy paths into the clipboard
    Copy {
        /// Files or folders to copy
        #[arg(required = true)]
        paths: Vec<PathBuf>,

        /// Append to the existing clipboard payload
        #[arg(long, short)]
        append: bool,

        /// Report failures in a window when launched by the file manager
        #[arg(long, hide = true)]
        shell: bool,
    },

    /// Read clipboard paths and copy them into the target folder
    Paste {
        /// Target folder
        target: PathBuf,
    },

    /// Continue, restart or discard a checkpointed direct copy
    Recover {
        #[arg(value_enum)]
        action: mcopy::copy::recovery::Action,
    },

    /// Clear the clipboard payload
    Clear,

    /// Print what is currently copied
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
