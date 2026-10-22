use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, bail};
use woi_core::{Engine, Format, Job, Progress, detect};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("formats") => {
            let path = PathBuf::from(args.next().context("usage: woi-cli formats <file>")?);
            let format = detect(&path).context("unrecognized format")?;
            println!(
                "{} ({}) -> {}",
                format.label(),
                format.extension(),
                Engine::new()
                    .outputs_for(format)
                    .iter()
                    .map(|f| f.label())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        Some("convert") => {
            let input = PathBuf::from(
                args.next()
                    .context("usage: woi-cli convert <file> <ext> [--out-dir DIR]")?,
            );
            let ext = args.next().context("missing target extension")?;
            let mut rest = args;
            let output_dir = match (rest.next().as_deref(), rest.next()) {
                (Some("--out-dir"), Some(dir)) => Some(PathBuf::from(dir)),
                (None, _) => None,
                _ => bail!("usage: woi-cli convert <file> <ext> [--out-dir DIR]"),
            };
            let to = Format::from_extension(ext.trim_start_matches('.'))
                .with_context(|| format!("unknown extension: {ext}"))?;
            let start = Instant::now();
            let handle = Engine::new().spawn(Job {
                input,
                to,
                output_dir,
            });
            while let Ok(progress) = handle.progress.recv_blocking() {
                match progress {
                    Progress::Fraction(_) => {}
                    Progress::Done(path) => {
                        println!(
                            "ok {} in {} ms",
                            path.display(),
                            start.elapsed().as_millis()
                        );
                        return Ok(());
                    }
                    Progress::Failed(reason) => bail!("{reason}"),
                    Progress::Cancelled => bail!("cancelled"),
                }
            }
            bail!("job ended without a terminal message")
        }
        _ => bail!("usage: woi-cli <formats|convert> ..."),
    }
    Ok(())
}
