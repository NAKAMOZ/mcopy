//! Reproducible warm-cache runs. Each trial gets its own process and temp tree.
use anyhow::{Result, ensure};
use clap::{Parser, ValueEnum};
use mcopy::{
    CopyController, ProgressPhase, ProgressUpdate, collect_files_with_control,
    copy_files_with_progress,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Instant,
};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Shape {
    Small,
    Large,
    Deep,
}

#[derive(Parser)]
struct Args {
    /// Existing scratch directory on the volume under test.
    root: PathBuf,
    #[arg(value_enum)]
    shape: Shape,
    #[arg(short = 'j')]
    jobs: Option<usize>,
    #[arg(long)]
    stream: bool,
    #[arg(long, default_value_t = 3)]
    repeat: usize,
    #[arg(long, hide = true)]
    trial: bool,
}

fn fixture(src: &Path, shape: Shape) -> Result<u64> {
    let (levels, count, blocks) = match shape {
        Shape::Small => (1, 2048, 1),
        Shape::Large => (1, 4, 4096),
        Shape::Deep => (48, 8, 1),
    };
    let mut dir = src.to_owned();
    for depth in 0..levels {
        fs::create_dir(&dir)?;
        for i in 0..count {
            let mut file = std::io::BufWriter::new(fs::File::create_new(
                dir.join(format!("{i}.dat")),
            )?);
            let data = [(i + depth) as u8; 4096];
            for _ in 0..blocks {
                file.write_all(&data)?;
            }
            file.flush()?;
        }
        dir.push("d");
    }
    Ok(levels * count * blocks * 4096)
}

#[cfg(windows)]
fn peak_kib() -> Result<usize> {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let mut info = PROCESS_MEMORY_COUNTERS::default();
    // SAFETY: the pseudo handle belongs to this process and info has the declared size.
    if unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut info,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(info.PeakWorkingSetSize / 1024)
}
#[cfg(target_os = "linux")]
fn peak_kib() -> Result<usize> {
    let status = fs::read_to_string("/proc/self/status")?;
    Ok(status
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|l| l.split_whitespace().next())
        .ok_or_else(|| anyhow::anyhow!("VmHWM unavailable"))?
        .parse()?)
}
#[cfg(not(any(windows, target_os = "linux")))]
fn peak_kib() -> Result<usize> {
    anyhow::bail!("Peak memory measurement requires Windows or Linux")
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if !args.trial {
        println!("shape,jobs,bytes,first_ms,peak_kib,mib_s,cancel_ms");
        for _ in 0..args.repeat {
            ensure!(
                std::process::Command::new(std::env::current_exe()?)
                    .args(std::env::args_os().skip(1))
                    .arg("--trial")
                    .status()?
                    .success(),
                "trial failed"
            );
        }
        return Ok(());
    }
    let jobs = mcopy::calculate_concurrency(args.jobs);
    let tree = tempfile::tempdir_in(&args.root)?;
    let src = tree.path().join("src");
    let bytes = fixture(&src, args.shape)?;
    let mut results = String::new();
    for cancel in [false, true] {
        let dst = tree.path().join(if cancel { "cancel" } else { "full" });
        fs::create_dir(&dst)?;
        let control = CopyController::new().with_workers(args.jobs);
        let metrics = control.clone();
        let stop = control.clone();
        let first = Arc::new(OnceLock::new());
        let mark = first.clone();
        let callback = Box::new(move |update: ProgressUpdate| {
            if update.phase == ProgressPhase::Finished
                && update.file_name.ends_with(".dat")
                && mark.set(Instant::now()).is_ok()
                && cancel
            {
                stop.cancel();
            }
        });
        let start = Instant::now();
        let summary = if args.stream {
            mcopy::copy::copy_streaming(
                &src,
                &dst,
                jobs,
                Some(callback),
                control,
                Default::default(),
            )
            .await?
        } else {
            let items =
                collect_files_with_control(&src, &dst, &control).await?;
            copy_files_with_progress(items, jobs, Some(callback), Some(control))
                .await?
        };
        let end = Instant::now();
        let stamp = *first
            .get()
            .ok_or_else(|| anyhow::anyhow!("no file completed"))?;
        if cancel {
            ensure!(
                summary.was_cancelled && summary.failed == 0,
                "expected clean cancellation"
            );
            println!("{results},{:.3}", (end - stamp).as_secs_f64() * 1000.);
        } else {
            summary.ensure_success()?;
            eprintln!("{:?}", metrics.peaks());
            results = format!(
                "{:?},{jobs},{bytes},{:.3},{},{:.3}",
                args.shape,
                (stamp - start).as_secs_f64() * 1000.,
                peak_kib()?,
                bytes as f64 / 1048576. / (end - start).as_secs_f64()
            );
        }
    }
    tree.close()?;
    Ok(())
}
