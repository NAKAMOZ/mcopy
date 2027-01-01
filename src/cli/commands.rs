use crate::cli::Args;
use futures::{StreamExt, stream};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use mcopy::clipboard::{self, PasteRefusal};
use mcopy::copy::recovery::{self, Action, Recovery};
#[cfg(not(mcopy_store))]
use mcopy::platform::{self, ContextMenu, Platform};
use mcopy::profile::Settings;
use mcopy::ui;
#[cfg(not(mcopy_store))]
use mcopy::update;
use mcopy::{
    ConflictPolicy, ConflictResolver, CopyController, CopyItem, CopySummary,
    ProgressPhase, ProgressUpdate, calculate_concurrency,
    copy_files_with_options, decode_file_uri, errln, log_error, log_info,
    normalize_path, outln, repair_shell_argument,
};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// `mcopy shell-install` — register the file manager integration.
///
/// No elevation: 0.3 registers per-user entries only. See
/// [`mcopy::platform`] for why.
#[cfg(not(mcopy_store))]
pub fn run_shell_install() -> anyhow::Result<()> {
    let location = platform::location::detect()?;
    if let Some(reason) = location.blocking_reason() {
        anyhow::bail!(mcopy::tf!(
            "mcopy is running from a location that will not persist. {}",
            "mcopy geçici bir konumdan çalışıyor. {}",
            reason.remedy()
        ));
    }

    // Explicit installs also repair old command templates and moved binaries.
    Platform::install(location.exe())?;
    Platform::refresh();
    // Reflect whatever is already copied, so a fresh install does not show a
    // Paste entry that would do nothing.
    clipboard::resync_paste_visibility();

    #[cfg(windows)]
    if let Err(error) =
        Platform::register_explorer_package(location.exe(), true)
    {
        log_error!("Modern Explorer menu registration failed: {error}");
        anyhow::bail!(mcopy::tf!(
            "The classic menu is available. Windows 11 menu registration failed: {error}",
            "Klasik menü kullanılabilir. Windows 11 menüsü kaydedilemedi: {error}"
        ));
    }

    outln!(
        "{}",
        mcopy::i18n::t("Registered the mcopy file manager integration.")
    );
    Ok(())
}

/// `mcopy shell-uninstall` — remove the file manager integration.
#[cfg(not(mcopy_store))]
pub fn run_shell_uninstall(all_users: bool) -> anyhow::Result<()> {
    Platform::uninstall()?;

    #[cfg(windows)]
    Platform::register_explorer_package(
        &platform::location::resolve_exe_path()?,
        false,
    )?;

    if all_users {
        remove_machine_wide_entries()?;
    }

    outln!(
        "{}",
        mcopy::i18n::t("Removed the mcopy file manager integration.")
    );
    Ok(())
}

#[cfg(all(windows, not(mcopy_store)))]
fn remove_machine_wide_entries() -> anyhow::Result<()> {
    if !is_elevated::is_elevated() {
        anyhow::bail!(mcopy::tf!(
            "Removing the machine-wide entries left by mcopy 0.2 requires \
             administrator rights. Open a terminal with \"Run as \
             administrator\" and run: mcopy shell-uninstall --all-users",
            "mcopy 0.2 sistem kayıtlarını kaldırmak için yönetici hakları gerekiyor. Terminali yönetici olarak açıp mcopy shell-uninstall --all-users komutunu çalıştırın."
        ));
    }

    platform::uninstall_all_users()?;
    outln!(
        "{}",
        mcopy::i18n::t("Removed the machine-wide entries left by mcopy 0.2.")
    );
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn remove_machine_wide_entries() -> anyhow::Result<()> {
    // Only Windows 0.2 ever wrote outside the user's own directories.
    Ok(())
}

/// `mcopy copy <paths…>` — write the selection into the clipboard.
pub fn run_copy(
    paths: &[PathBuf],
    append: bool,
    shell: bool,
) -> anyhow::Result<()> {
    let result = if append {
        clipboard::append_paths_to_clipboard(paths)
    } else {
        clipboard::copy_paths_to_clipboard(paths)
    };
    if let Err(ref error) = result {
        log_error!("copy failed: {error}");
        errln!("{error}");
        if shell {
            let store = clipboard::ClipboardStore::new();
            // A broken state directory can itself be the cause of the error.
            let guard = store.try_lock_copy_notice();
            if !matches!(guard, Ok(None)) {
                ui::show_notice_window(
                    mcopy::i18n::t("Copy failed"),
                    &error.to_string(),
                );
            }
        }
    }
    // Stay quiet on success when invoked from the context menu.
    result
}

/// `mcopy clear` — empty the clipboard payload.
pub fn run_clear() -> anyhow::Result<()> {
    clipboard::clear_clipboard()
}

/// `mcopy status` — report what is currently copied.
pub fn run_status() -> anyhow::Result<()> {
    if recovery::pending() {
        outln!(
            "{}",
            mcopy::i18n::t(
                "A resumable job exists. Use mcopy recover resume, restart or discard."
            )
        );
    }
    let state = clipboard::current_state();
    if state.is_empty() {
        outln!("{}", mcopy::i18n::t("Nothing is copied."));
    } else {
        outln!(
            "{}",
            mcopy::tf!(
                "{} item(s) selected:",
                "{} öğe seçildi:",
                state.items().len()
            )
        );
        for item in state.items() {
            let path = normalize_path(item.clone());
            match state.source_error(item) {
                Some(kind) => {
                    outln!("  {} ({})", path.display(), kind.describe())
                },
                None => outln!("  {}", path.display()),
            }
        }
    }
    Ok(())
}

/// Keep waiting requests cancellable and leave the destination untouched
/// until this invocation owns the single-flight paste lock.
async fn wait_for_turn(
    store: &clipboard::ClipboardStore,
    selection: &clipboard::ClipboardState,
    target: &Path,
    control: &CopyController,
    progress: &ui::CopyProgress,
) -> anyhow::Result<Option<clipboard::PasteLock>> {
    let mut ticket = store.enqueue()?;
    let sources = selection.items();
    let first = normalize_path(sources[0].clone());
    let extra = match sources.len() {
        1 => String::new(),
        n => format!(" (+{})", n - 1),
    };
    let label = format!(
        "{}{extra} → {}\n{}\n→ {}",
        first
            .file_name()
            .unwrap_or(first.as_os_str())
            .to_string_lossy(),
        target
            .file_name()
            .unwrap_or(target.as_os_str())
            .to_string_lossy(),
        first.display(),
        target.display()
    );
    loop {
        if control.is_cancelled() {
            return Ok(None);
        }
        match ticket.poll(progress.take_move())? {
            Ok(lock) => {
                progress.set_queue(None);
                return Ok(Some(lock));
            },
            Err(position) => {
                progress.set_queue(Some((position, label.clone())))
            },
        }
        tokio::select! {
            _ = control.cancelled() => return Ok(None),
            _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => {},
        }
    }
}

/// `mcopy paste <target>` — copy the clipboard paths into `target`, driving the
/// GPUI progress window.
pub async fn run_paste(
    target: PathBuf,
    concurrency_override: Option<usize>,
    policy: Option<ConflictPolicy>,
    settings: Settings,
) -> anyhow::Result<()> {
    // Decode file:// URIs (e.g. Nautilus's NAUTILUS_SCRIPT_CURRENT_URI), undo
    // Explorer's command-line quoting artifact and keep verbatim paths intact.
    let target = repair_shell_argument(decode_file_uri(target));

    // Freeze this invocation's paths and options before joining the FIFO.
    // A later Copy can replace the clipboard while this window is waiting.
    let store = clipboard::ClipboardStore::new();
    let selection = store.load();
    if selection.is_empty() {
        return report_refusal(PasteRefusal::NothingToPaste);
    }

    // Open the progress window immediately in "Preparing" mode so large
    // directory trees give instant visual feedback instead of appearing silent
    // while scanning.
    let progress = ui::CopyProgress::preparing();
    let controller = CopyController::new().with_workers(concurrency_override);
    controller.set_speed_limit(settings.limit);
    let progress_clone = progress.clone();
    let controller_clone = controller.clone();
    let concurrency = calculate_concurrency(concurrency_override);
    let (resolver, conflict_rx) = match policy.unwrap_or(ConflictPolicy::Ask) {
        ConflictPolicy::Ask => {
            let (resolver, rx) = ConflictResolver::interactive();
            (resolver, Some(rx))
        },
        fixed => (ConflictResolver::new(fixed), None),
    };

    // GPUI must be constructed on the main thread on macOS. Keep the UI on the
    // current thread and run discovery + copying on Tokio worker threads.
    let (dismiss, mut dismissed) = tokio::sync::oneshot::channel::<()>();
    let copy_task = tokio::spawn(async move {
        // Keep the lock through retries and clipboard settlement. Never
        // create a waiting job's destination or consume a removed selection.
        let mut active = None;
        let result: anyhow::Result<CopySummary> = async {
            let sources = selection.items();
            let source_count = sources.len();
            active = wait_for_turn(&store, &selection, &target, &controller_clone, &progress_clone).await?;
            if active.is_none() || controller_clone.is_cancelled() {
                return Ok(CopySummary::cancelled(source_count));
            }
            validate_output(&target, clipboard::paste_overlaps_sources(&target, &selection))?;
            let per_source: Vec<Vec<CopyItem>> = stream::iter(0..source_count)
                .take_while(|_| {
                    std::future::ready(!controller_clone.is_cancelled())
                })
                .map(|index| {
                    let source = &sources[index];
                    plan_source(
                        source,
                        &target,
                        selection.source_error(source),
                        &controller_clone,
                    )
                })
                .buffer_unordered(concurrency)
                .collect()
                .await;

            if controller_clone.is_cancelled() {
                return Ok(CopySummary::cancelled(source_count));
            }
            let mut all_files: Vec<_> =
                per_source.into_iter().flatten().collect();
            if all_files.is_empty() {
                anyhow::bail!("{}", PasteRefusal::NothingToPaste.message());
            }

            let verify = if let Some(choice) = settings.verify { choice } else {
                progress_clone.set_totals(all_files.len(), all_files.iter().map(|item| item.size).sum());
                tokio::select! {
                    _ = &mut dismissed => return Ok(CopySummary::cancelled(all_files.len())),
                    _ = controller_clone.cancelled() => return Ok(CopySummary::cancelled(all_files.len())),
                    choice = progress_clone.choose_verification() => choice,
                }
            };
            let notices = progress_clone.clone();
            let controller_clone = controller_clone.with_verification(verify)
                .with_space_notice(move |message| notices.space_notice(message));
            loop {
                let total_bytes: u64 =
                    all_files.iter().map(|item| item.size).sum();
                progress_clone.set_totals(all_files.len(), total_bytes);

                log_info!(
                    "pasting {} item(s) ({} bytes) from {} source(s) into {}",
                    all_files.len(),
                    total_bytes,
                    source_count,
                    target.display()
                );

                if controller_clone.is_cancelled() {
                    return Ok(CopySummary::cancelled(all_files.len()));
                }

                // Bridge copy updates into the UI state.
                let progress_for_callback = progress_clone.clone();
                let callback = Box::new(move |update: ProgressUpdate| {
                    progress_for_callback.apply(update);
                });

                // Start copying.
                let summary = copy_files_with_options(
                    all_files,
                    concurrency,
                    Some(callback),
                    Some(controller_clone.clone()),
                    resolver.fresh_attempt(),
                )
                .await?;
                if summary.was_cancelled || summary.failures.is_empty() {
                    return Ok(summary);
                }
                progress_clone.finish(summary.clone());
                tokio::select! {
                    _ = &mut dismissed => return Ok(summary),
                    _ = progress_clone.retry_requested() => {},
                }
                validate_output(
                    &target,
                    clipboard::paste_overlaps_sources(&target, &selection),
                )?;
                all_files = summary.retry_items(&controller_clone).await?;
            }
        }
        .await;

        match result {
            Ok(summary) => {
                let settled = if active.is_some() {
                    clipboard::finish_paste(&selection, summary.clone())
                } else {
                    summary.ensure_success()
                };
                // Report cleanup errors while the progress window is still open.
                match &settled {
                    Err(error) if summary.succeeded() => {
                        let message = mcopy::tf!(
                            "Transfer complete, but the selection could not be cleared. {error}",
                            "Aktarım tamamlandı ancak seçim temizlenemedi. {error}"
                        );
                        log_error!("{message}");
                        progress_clone.fail(message.clone());
                        anyhow::bail!(message);
                    },
                    _ => progress_clone.finish(summary),
                }
                settled
            },
            Err(error) => {
                log_error!("paste failed: {error}");
                progress_clone.fail(error.to_string());
                Err(error)
            },
        }
    });

    ui::show_progress_window(progress, controller, conflict_rx);
    drop(dismiss);

    copy_task.await?
}

async fn plan_source(
    source: &Path,
    target: &Path,
    unavailable: Option<mcopy::CopyErrorKind>,
    control: &CopyController,
) -> Vec<CopyItem> {
    if let Some(kind) = unavailable {
        return vec![CopyItem::source_failure(
            source,
            target,
            kind,
            kind.describe().into(),
        )];
    }
    mcopy::collect_files_with_control(source, target, control)
        .await
        .unwrap_or_else(|error| {
            vec![CopyItem::source_failure(
                source,
                target,
                mcopy::CopyErrorKind::from_anyhow(&error),
                error.to_string(),
            )]
        })
}

/// Reject a destination before any work starts.
///
/// 0.2 called `create_dir_all` and began copying, so an unwritable or nonsense
/// destination only surfaced as a wall of per-item failures with no cause.
fn validate_destination(
    target: &Path,
    sources: &[PathBuf],
) -> anyhow::Result<()> {
    validate_output(
        target,
        clipboard::try_target_is_inside_sources(target, sources),
    )
}

fn validate_output(
    target: &Path,
    overlap: std::io::Result<bool>,
) -> anyhow::Result<()> {
    if overlap? {
        anyhow::bail!(mcopy::tf!(
            "The destination overlaps a selected source. Choose another folder instead of {}.",
            "Hedef, seçilen bir kaynakla çakışıyor. {} yerine başka bir klasör seçin.",
            target.display()
        ));
    }

    if target.exists() {
        if !target.is_dir() {
            anyhow::bail!(mcopy::tf!(
                "The paste destination is not a folder: {}",
                "Yapıştırma hedefi klasör değil: {}",
                target.display()
            ));
        }
    } else {
        std::fs::create_dir_all(target).map_err(|error| {
            anyhow::anyhow!(mcopy::tf!(
                "Could not create the destination folder {}: {}",
                "Hedef klasör oluşturulamadı ({}): {}",
                target.display(),
                describe_io_error(&error)
            ))
        })?;
    }

    // Probe for write access rather than inspecting the mode: permissions,
    // ACLs, read-only mounts and sandbox policy all differ, and only an actual
    // write answers the question on every platform.
    let probe =
        target.join(format!(".mcopy-write-test-{}", std::process::id()));
    match std::fs::File::create_new(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
        },
        Err(error) => {
            anyhow::bail!(mcopy::tf!(
                "Cannot write to {}: {}",
                "Hedefe yazılamıyor ({}): {}",
                target.display(),
                describe_io_error(&error)
            ));
        },
    }

    Ok(())
}

/// Turn an I/O error into a sentence with a next step where one exists.
fn describe_io_error(error: &std::io::Error) -> String {
    let kind = mcopy::CopyErrorKind::classify(error);
    match kind.hint() {
        Some(hint) => format!("{} ({}). {hint}", error, kind.describe()),
        None => error.to_string(),
    }
}

/// Surface a refusal the same way on every platform.
///
/// The GUI paths are launched from a file manager with no console attached, so
/// a message the user can actually see has to be a window.
fn report_refusal(refusal: PasteRefusal) -> anyhow::Result<()> {
    report_paste_error(refusal.message())
}

fn report_paste_error(message: &str) -> anyhow::Result<()> {
    errln!("{message}");
    ui::show_notice_window("mcopy", message);
    anyhow::bail!("{message}")
}

/// No subcommand: run the bare launch when no paths were given, otherwise run
/// the legacy `mcopy <src> <dst>` terminal copy.
pub async fn dispatch_default(
    args: Args,
    settings: Settings,
) -> anyhow::Result<()> {
    if args.src.is_none() && args.dst.is_none() {
        if recovery::pending() {
            if let Ok(job) = Recovery::open() {
                ui::show_recovery_with_settings(
                    job,
                    settings,
                    args.options.history_override(),
                )?;
            }
            return Ok(());
        }
        run_bare_launch().await;
        return Ok(());
    }

    run_legacy(args, settings).await
}

/// `mcopy` with no arguments — what a double-clicked icon runs.
///
/// Registration is idempotent and cheap, so every bare launch is a safe place
/// to repair an integration left stale by an upgrade. Nothing is shown when it
/// succeeds: the native installers are what install mcopy now, and an app that
/// opens a window to say "there is nothing to do" is just noise. A window
/// appears only when something actually needs the user — registration is
/// blocked, or a new version is available.
///
/// This is also the only place the update check runs. `copy` and `paste` are
/// invoked once per selected item by the file manager, and must never pay for
/// a network round-trip.
#[cfg(not(mcopy_store))]
async fn run_bare_launch() {
    let exe = match platform::location::resolve_exe_path() {
        Ok(exe) => exe,
        Err(error) => {
            log_error!("could not resolve the executable path: {error}");
            errln!(
                "{}",
                mcopy::tf!(
                    "Could not determine where mcopy is running from: {error}",
                    "mcopy konumu belirlenemedi: {error}"
                )
            );
            return;
        },
    };

    match clipboard::ClipboardStore::new().prepare_context_menu(&exe) {
        Ok(true) => Platform::refresh(),
        Ok(false) => {},
        Err(error) => {
            // A launcher-started process has no console, so this is the one case
            // that has to be visible. `report_paste_error` solves the same problem
            // the same way.
            log_error!(
                "could not register the file manager integration: {error}"
            );
            let message = error.to_string();
            errln!("{message}");
            ui::show_notice_window("mcopy", &message);
            // Only one window per run: `Application::run` blocks until it closes.
            // The daily throttle means the skipped check just happens next launch.
            return;
        },
    }

    if let Some(update) = update::check_for_update().await {
        log_info!("update available: {}", update.version);
        ui::show_update_prompt(update);
    }
}

/// Explorer registration and updates are managed by the installed package.
#[cfg(mcopy_store)]
async fn run_bare_launch() {
    clipboard::resync_paste_visibility();
    ui::show_notice_window(
        mcopy::i18n::t("mcopy in File Explorer"),
        mcopy::i18n::t(
            "Right-click files and choose Copy with mcopy. In the destination folder, choose Paste with mcopy.",
        ),
    );
}

fn recovery_progress() -> mcopy::ProgressCallback {
    Box::new(|u| {
        if u.phase == ProgressPhase::Started {
            outln!(
                "{}",
                mcopy::tf!(
                    "Copying {} from byte {}",
                    "{} kopyalanıyor, başlangıç konumu {} bayt",
                    u.file_name,
                    u.file_bytes
                )
            );
        }
    })
}
pub async fn run_recovery(
    action: Action,
    jobs: Option<usize>,
    limit: u32,
) -> anyhow::Result<()> {
    let job = Recovery::open()?;
    outln!("{}", job.description()?);
    let control = CopyController::new()
        .with_workers(jobs)
        .with_space_notice(|message| errln!("{message}"));
    control.set_speed_limit(limit);
    job.recover(action, &control, Some(recovery_progress()))
        .await
}

/// Legacy CLI copy with `indicatif` terminal progress bars.
async fn run_legacy(args: Args, settings: Settings) -> anyhow::Result<()> {
    let policy = args.on_conflict.unwrap_or_default();
    if policy == ConflictPolicy::Ask {
        anyhow::bail!(mcopy::i18n::t(
            "Use 'mcopy paste' for interactive prompts or choose overwrite, skip or rename."
        ));
    }
    let resolver = ConflictResolver::new(policy);
    let control = CopyController::new()
        .with_workers(args.concurrency)
        .with_verification(args.resumable || settings.verify.unwrap_or(true))
        .with_space_notice(|message| errln!("{message}"));
    control.set_speed_limit(settings.limit);
    let mut src = args.src.ok_or_else(|| {
        anyhow::anyhow!(mcopy::i18n::t("Source folder is required"))
    })?;
    let dst = args.dst.ok_or_else(|| {
        anyhow::anyhow!(mcopy::i18n::t("Target folder is required"))
    })?;

    // "." and ".." refer to named folders too. Only volume roots should
    // cause the source's contents to go directly into the target.
    if let (Some(parent), Some(name)) = (src.parent(), src.file_name()) {
        // A trailing separator must not make lstat follow a directory link.
        src = parent.join(name);
    } else {
        src = src.canonicalize()?;
    }

    outln!("{}", mcopy::tf!("Source: {:?}", "Kaynak: {:?}", src));
    outln!("{}", mcopy::tf!("Target: {:?}", "Hedef: {:?}", dst));

    let start = Instant::now();

    validate_destination(&dst, std::slice::from_ref(&src))?;

    let concurrency = calculate_concurrency(args.concurrency);
    if args.resumable {
        let job = Recovery::open()?;
        let callback = (!args.no_progress).then(recovery_progress);
        job.start(&src, &dst, policy, &control, callback).await?;
        outln!("{}", mcopy::i18n::t("Copy completed."));
        return Ok(());
    }
    if args.stream {
        outln!(
            "{}",
            mcopy::i18n::t(
                "Scanning while copying. Total unknown. Free space checked per batch."
            )
        );
        let bar = ProgressBar::new_spinner();
        let progress = bar.clone();
        let callback: Option<mcopy::ProgressCallback> = (!args.no_progress)
            .then(|| {
                Box::new(move |u: ProgressUpdate| {
                    progress.set_message(mcopy::tf!(
                        "{} items processed · scanning · {}",
                        "{} öğe işlendi · taranıyor · {}",
                        u.processed_files,
                        u.file_name
                    ));
                    progress.tick();
                }) as mcopy::ProgressCallback
            });
        let summary = mcopy::copy::copy_streaming(
            &src,
            &dst,
            concurrency,
            callback,
            control,
            resolver,
        )
        .await?;
        bar.finish_and_clear();
        summary.ensure_success()?;
        report_counts(&summary);
        return Ok(());
    }

    // Collect files, directories, and symlinks.
    let files = mcopy::collect_files_with_control(&src, &dst, &control).await?;
    outln!(
        "{}",
        mcopy::tf!("Total items: {}", "Toplam öğe: {}", files.len())
    );

    outln!(
        "{}",
        mcopy::tf!("Concurrency: {}", "İşçi sayısı: {}", concurrency)
    );

    // Set up the legacy terminal progress bars.
    let summary = if !args.no_progress {
        let multi = MultiProgress::new();
        let overall = multi.add(ProgressBar::new(files.len() as u64));
        overall.set_style(
            ProgressStyle::default_bar()
                .template(if mcopy::i18n::turkish() { "[{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} öğe (%{percent})" } else { "[{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} items ({percent}%)" })
                .unwrap()
                .progress_chars("=>-"),
        );

        let current = multi.add(ProgressBar::new(0));
        current.set_style(
            ProgressStyle::default_spinner()
                .template("{spinner:.green} {msg}")
                .unwrap(),
        );

        // Clone handles for the callback.
        let current_clone = current.clone();
        let overall_clone = overall.clone();

        // Feed progress updates into indicatif.
        let callback =
            Box::new(move |update: ProgressUpdate| match update.phase {
                ProgressPhase::Started => {
                    current_clone.set_message(mcopy::tf!(
                        "Copying: {}",
                        "Kopyalanıyor: {}",
                        update.file_name
                    ));
                },
                ProgressPhase::Chunk => {},
                ProgressPhase::Finished => {
                    current_clone.set_message(mcopy::tf!(
                        "Completed: {}",
                        "Tamamlandı: {}",
                        update.file_name
                    ));
                    overall_clone.set_position(update.processed_files as u64);
                },
                ProgressPhase::Skipped => {
                    current_clone.set_message(mcopy::tf!(
                        "Skipped: {}",
                        "Atlandı: {}",
                        update.file_name
                    ));
                    overall_clone.set_position(update.processed_files as u64);
                },
                ProgressPhase::Failed => {
                    let reason = update
                        .error
                        .map(|kind| kind.describe())
                        .unwrap_or(mcopy::i18n::t("unknown error"));
                    current_clone.set_message(mcopy::tf!(
                        "Failed ({reason}): {}",
                        "Başarısız ({reason}): {}",
                        update.file_name
                    ));
                    overall_clone.set_position(update.processed_files as u64);
                },
            });

        // Copy files.
        let summary = copy_files_with_options(
            files,
            concurrency,
            Some(callback),
            Some(control),
            resolver,
        )
        .await?;

        overall.finish_and_clear();
        current.finish_and_clear();
        summary
    } else {
        // Copy without terminal progress bars.
        copy_files_with_options(
            files,
            concurrency,
            None,
            Some(control),
            resolver,
        )
        .await?
    };
    summary.ensure_success()?;
    report_counts(&summary);

    let elapsed = start.elapsed();
    outln!(
        "{}",
        mcopy::tf!(
            "\nTotal time: {}",
            "\nToplam süre: {}",
            mcopy::i18n::duration(elapsed.as_millis() as u64)
        )
    );
    Ok(())
}

fn report_counts(summary: &CopySummary) {
    outln!(
        "{}",
        mcopy::tf!(
            "{} copied, {} skipped",
            "{} kopyalandı, {} atlandı",
            summary.copied,
            summary.skipped
        )
    );
    if summary.skipped > 0 {
        errln!("{}", mcopy::i18n::t("Skipped items were not verified."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelling_a_waiting_paste_does_not_touch_the_selection_or_target()
    -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let store = clipboard::ClipboardStore::at(root.path().join("state"));
        let src = root.path().join("input");
        std::fs::write(&src, "keep")?;
        let selected = store.store(&[src])?;
        let guard = store.try_lock_paste()?.unwrap();
        let dst = root.path().join("not-created");
        let control = CopyController::new();
        let progress = ui::CopyProgress::preparing();
        let wait = wait_for_turn(&store, &selected, &dst, &control, &progress);
        let cancel = async {
            tokio::task::yield_now().await;
            control.cancel();
        };
        let (lock, ()) = tokio::join!(wait, cancel);
        assert!(lock?.is_none());
        assert_eq!(store.load(), selected);
        assert!(!dst.exists());
        assert!(store.try_lock_paste()?.is_none());
        drop(guard);
        assert!(store.enqueue()?.poll(None)?.is_ok());
        Ok(())
    }

    #[test]
    fn copy_notice_is_shared_across_shell_processes_and_independent_of_paste() {
        let dir = tempfile::tempdir().unwrap();
        let store = clipboard::ClipboardStore::at(dir.path().to_owned());
        let other = clipboard::ClipboardStore::at(dir.path().to_owned());
        let _paste = store.try_lock_paste().unwrap().unwrap();
        let first = store.try_lock_copy_notice().unwrap().unwrap();
        assert!(other.try_lock_copy_notice().unwrap().is_none());
        drop(first);
        assert!(other.try_lock_copy_notice().unwrap().is_some());
    }

    #[test]
    fn validate_destination_rejects_a_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();

        let err = validate_destination(&file, &[]).unwrap_err();
        assert!(err.to_string().contains("not a folder"));
    }

    #[test]
    fn validate_destination_creates_missing_target_and_verifies_write() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("dst");

        validate_destination(&target, &[]).unwrap();
        assert!(target.is_dir());
    }

    #[test]
    fn validate_destination_rejects_pasting_folder_into_itself() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let inside = source.join("sub");
        std::fs::create_dir_all(&inside).unwrap();

        let err = validate_destination(&inside, &[source]).unwrap_err();
        assert!(err.to_string().contains("overlaps a selected source"));
    }

    #[tokio::test]
    async fn unavailable_sources_do_not_abort_other_copies() {
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("out");
        std::fs::create_dir(&dst).unwrap();
        let src = dir.path().join("ready");
        std::fs::write(&src, b"ready").unwrap();
        let control = CopyController::new();
        let mut items = plan_source(&src, &dst, None, &control).await;
        for kind in [
            mcopy::CopyErrorKind::PermissionDenied,
            mcopy::CopyErrorKind::Unavailable,
        ] {
            items.extend(
                plan_source(
                    &dir.path().join(kind.describe()),
                    &dst,
                    Some(kind),
                    &control,
                )
                .await,
            );
        }
        items.extend(
            plan_source(
                &dir.path().join("lost during planning"),
                &dst,
                None,
                &control,
            )
            .await,
        );
        let summary = copy_files_with_options(
            items,
            2,
            None,
            None,
            ConflictResolver::default(),
        )
        .await
        .unwrap();
        assert_eq!((summary.copied, summary.failed), (1, 3));
        assert!(!summary.succeeded());
        assert_eq!(std::fs::read(dst.join("ready")).unwrap(), b"ready");
    }

    #[test]
    fn reject_missing_child_of_any_source_before_creation() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("tree");
        std::fs::create_dir(&source).unwrap();
        let target = source.join("absent/child");
        let sibling = dir.path().join("sibling");
        std::fs::create_dir(&sibling).unwrap();
        let err = validate_destination(&target, &[sibling, source.clone()])
            .unwrap_err();
        assert!(err.to_string().contains("overlaps a selected source"));
        assert!(!source.join("absent").exists());
    }

    #[cfg(unix)]
    #[test]
    fn validate_destination_resolves_a_link_before_creating_missing_children() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("tree");
        std::fs::create_dir(&source).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&source, &link).unwrap();
        assert!(
            validate_destination(
                &link.join("new"),
                std::slice::from_ref(&source)
            )
            .is_err()
        );
        assert!(!source.join("new").exists());
    }
}
