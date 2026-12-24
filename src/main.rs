mod audio;
#[cfg(feature = "desktop")]
mod desktop;
mod fish;
mod local;
mod options;
mod session;
mod translate;

use anyhow::Result;
use clap::Parser;
use options::Options;

fn main() -> Result<()> {
    let mut opts = Options::parse();
    opts.src.make_ascii_lowercase();
    opts.dst.make_ascii_lowercase();
    if opts.no_overlay {
        let (_keep_alive, stop) = tokio::sync::oneshot::channel();
        return session::run(opts, stop, |caption| {
            if let Some(caption) = caption {
                if let Some(original) = caption.original {
                    println!("{original}");
                }
                println!("{}", caption.main);
            }
        });
    }
    #[cfg(feature = "desktop")]
    return desktop::open(opts, std::env::args_os().len() == 1);
    #[cfg(not(feature = "desktop"))]
    anyhow::bail!("Desktop support was disabled at build time. Use --no-overlay.");
}
