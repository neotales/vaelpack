//! Standalone `vpack-notify` CLI for sending release announcements.

use std::{fs, path::PathBuf, process::ExitCode};
use vaelpack_notify::{Announcement, Channel, PROVIDERS, deliver};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("vpack-notify: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let command = args.next().ok_or("expected command (try --help)")?;
    match command.as_str() {
        "--version" | "-V" => {
            println!("vpack-notify {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "--help" | "-h" => {
            println!(
                "vpack-notify commands:\n  \
                 providers\n  \
                 send --payload FILE [--dry-run]\n  \
                 send --provider NAME --title TEXT --message TEXT [--project NAME] [--version VER] [--tag TAG] [--url URL] [--webhook-url-env VAR] [--token-env VAR] [--endpoint URL] [--channel NAME] [--chat-id ID] [--dry-run]"
            );
            Ok(())
        }
        "providers" => {
            for p in PROVIDERS {
                println!("{p}");
            }
            Ok(())
        }
        "send" => run_send(args),
        other => Err(format!("unknown command `{other}`").into()),
    }
}

fn run_send(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let mut payload_path: Option<PathBuf> = None;
    let mut provider: Option<String> = None;
    let mut project = String::new();
    let mut version = String::new();
    let mut tag = String::new();
    let mut title = String::new();
    let mut message = String::new();
    let mut release_url: Option<String> = None;
    let mut webhook_url_env: Option<String> = None;
    let mut token_env: Option<String> = None;
    let mut endpoint: Option<String> = None;
    let mut channel_name: Option<String> = None;
    let mut chat_id: Option<String> = None;
    let mut dry_run = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            "--payload" => {
                payload_path = Some(PathBuf::from(args.next().ok_or("missing --payload")?));
            }
            "--provider" => provider = Some(args.next().ok_or("missing --provider")?),
            "--project" => project = args.next().ok_or("missing --project")?,
            "--version" => version = args.next().ok_or("missing --version")?,
            "--tag" => tag = args.next().ok_or("missing --tag")?,
            "--title" => title = args.next().ok_or("missing --title")?,
            "--message" => message = args.next().ok_or("missing --message")?,
            "--url" => release_url = Some(args.next().ok_or("missing --url")?),
            "--webhook-url-env" => {
                webhook_url_env = Some(args.next().ok_or("missing --webhook-url-env")?);
            }
            "--token-env" => token_env = Some(args.next().ok_or("missing --token-env")?),
            "--endpoint" => endpoint = Some(args.next().ok_or("missing --endpoint")?),
            "--channel" => channel_name = Some(args.next().ok_or("missing --channel")?),
            "--chat-id" => chat_id = Some(args.next().ok_or("missing --chat-id")?),
            other => return Err(format!("unknown send option `{other}`").into()),
        }
    }

    let announcement = if let Some(path) = payload_path {
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str::<Announcement>(&raw)?
    } else {
        let provider = provider.ok_or("missing --provider (or supply --payload FILE)")?;
        Announcement {
            project,
            version,
            tag,
            title,
            message,
            release_url,
            channels: vec![Channel {
                provider,
                webhook_url_env,
                token_env,
                endpoint,
                channel: channel_name,
                chat_id,
            }],
        }
    };

    if announcement.channels.is_empty() {
        return Err("no notification channels configured".into());
    }
    let mut reports = Vec::with_capacity(announcement.channels.len());
    for ch in &announcement.channels {
        reports.push(deliver(&announcement, ch, dry_run)?);
    }
    println!("{}", serde_json::to_string_pretty(&reports)?);
    Ok(())
}
