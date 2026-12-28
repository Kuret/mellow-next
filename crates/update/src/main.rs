//! Explicit release checks for build operators. The browser has a separate,
//! embedded trust root. Web content cannot launch this tool.
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use mellow_update::{Channel, Client, Product};
use std::path::PathBuf;

/// Verify a Mellow Next release. This tool never installs or runs a package.
#[derive(Parser)]
struct Args {
    /// Trusted root metadata from an independent source.
    #[arg(long)]
    root: PathBuf,
    /// Release directory on the HTTPS server. Include the trailing slash.
    #[arg(
        long,
        required_unless_present = "repository",
        conflicts_with = "repository"
    )]
    url: Option<String>,
    /// Verify a local copy of the repository without using the network.
    #[arg(long, required_unless_present = "url")]
    repository: Option<PathBuf>,
    /// Keep this directory between updates to detect older releases.
    #[arg(long)]
    state: PathBuf,
    /// Package ID such as linux-x64 or relay-linux-arm64.
    #[arg(long)]
    product: String,
    #[arg(long,value_parser=["stable","preview"])]
    channel: String,
    /// Current build number. Use 0 for a new installation.
    #[arg(long)]
    installed: u64,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Print signed release details as JSON without downloading the package.
    Check,
    /// Download the exact build returned by the previous check.
    Download {
        #[arg(long)]
        build: u64,
        #[arg(long)]
        sha256: String,
        /// Existing destination folder.
        #[arg(long)]
        out: PathBuf,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args = Args::parse();
    let product = Product::from_id(&args.product)?;
    let channel = if args.channel == "preview" {
        Channel::Preview
    } else {
        Channel::Stable
    };
    let root = std::fs::read(args.root)?;
    let client = match (args.url, args.repository) {
        (Some(url), None) => Client::https(root, channel, product, args.installed, &url)?,
        (None, Some(path)) => Client::offline(root, channel, product, args.installed, &path)?,
        _ => unreachable!(),
    };
    let release = client.check(&args.state).await?;
    match args.command {
        Action::Check => {
            let summary = release.map(|r| {
                serde_json::json!({
                    "product": product.id(),
                    "channel": r.channel,
                    "build": r.build,
                    "bytes": r.bytes,
                    "sha256": r.sha256,
                })
            });
            println!("{}", serde_json::to_string(&summary)?);
        }
        Action::Download { build, sha256, out } => {
            let release = release
                .filter(|r| r.build == build && r.sha256 == sha256)
                .context("No matching update. Check the release again.")?;
            let path = client
                .download(&args.state, &release, &out, |_| true)
                .await?;
            println!("{}", path.display());
        }
    }
    Ok(())
}
