use super::{HistoryAction, Options, SettingsAction};
use mcopy::{
    i18n::{duration, t},
    outln,
    profile::{Operation, Profile, Settings},
};
use std::time::{Duration, UNIX_EPOCH};

fn switch(on: bool) -> &'static str {
    if on { t("On") } else { t("Off") }
}

fn history_status(on: bool) {
    outln!(
        "{} · {} · {}",
        t("History"),
        switch(on),
        t("No file paths · 30 days · up to 100 entries")
    );
}

pub fn settings(
    action: SettingsAction,
    options: &Options,
) -> anyhow::Result<()> {
    let profile = Profile::current()?;
    let settings = match action {
        SettingsAction::Show => profile.load(),
        SettingsAction::Set => profile.update(|s| options.apply(s))?,
        SettingsAction::Reset => {
            profile.update(|s| *s = Settings::default())?
        },
    };
    let language = match settings.language {
        mcopy::i18n::Language::Auto => t("System"),
        mcopy::i18n::Language::En => "English",
        mcopy::i18n::Language::Tr => "Türkçe",
    };
    let limit = if settings.limit == 0 {
        t("Unlimited").to_owned()
    } else {
        format!("{} MiB/s", settings.limit)
    };
    outln!("{} · {}", t("Language"), language);
    outln!("{} · {}", t("Speed limit"), limit);
    outln!(
        "{} · {}",
        t("Output verification"),
        settings.verify.map(switch).unwrap_or_else(|| t("Default"))
    );
    history_status(settings.history);
    Ok(())
}

pub fn history(action: HistoryAction) -> anyhow::Result<()> {
    let profile = Profile::current()?;
    let settings = match action {
        HistoryAction::On => profile.update(|s| s.history = true)?,
        HistoryAction::Off => profile.update(|s| s.history = false)?,
        HistoryAction::Clear => {
            profile.clear_history()?;
            outln!("{}", t("History cleared."));
            profile.load()
        },
        HistoryAction::Show => profile.load(),
    };
    history_status(settings.history);
    if matches!(action, HistoryAction::Show) {
        for entry in profile.history()? {
            let operation = match entry.operation {
                Operation::Copy => t("Copy"),
                Operation::Paste => t("Paste"),
                Operation::Recovery => t("Recovery"),
            };
            let status = if entry.succeeded {
                t("Completed")
            } else {
                t("Incomplete")
            };
            let time =
                UNIX_EPOCH.checked_add(Duration::from_secs(entry.timestamp));
            outln!(
                "{} · {} · {} · {}",
                mcopy::i18n::format_timestamp(time),
                operation,
                status,
                duration(entry.elapsed_ms)
            );
        }
    }
    Ok(())
}
