//! The vpack command-line interface.
mod github;
mod init;
mod pro_cli;
mod release_cli;
mod sbom;
mod sign;
mod vpkg_cli;

use std::{
    io::{IsTerminal, Write as _},
    path::{Path, PathBuf},
    process::ExitCode,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("vpack: {error}");
            if let Some(diagnostics) = error
                .downcast_ref::<vaelpack_plan::Error>()
                .and_then(vaelpack_plan::Error::makepkg_diagnostics)
            {
                let mut stderr = std::io::stderr().lock();
                let _ =
                    stderr.write_all(b"makepkg diagnostics (may contain sensitive information):\n");
                let _ = stderr.write_all(diagnostics);
            }
            if let Some(diagnostics) = error
                .downcast_ref::<vaelpack_plan::Error>()
                .and_then(vaelpack_plan::Error::uv_diagnostics)
            {
                let mut stderr = std::io::stderr().lock();
                let _ = stderr.write_all(b"uv diagnostics (may contain sensitive information):\n");
                let _ = stderr.write_all(diagnostics);
                if error
                    .downcast_ref::<vaelpack_plan::Error>()
                    .is_some_and(vaelpack_plan::Error::uv_diagnostics_incomplete)
                {
                    let _ = stderr.write_all(b"\nuv diagnostics incomplete or truncated\n");
                }
            }
            let mut source = error.source();
            while let Some(cause) = source {
                eprintln!("vpack: caused by: {cause}");
                source = cause.source();
            }
            ExitCode::FAILURE
        }
    }
}
#[allow(clippy::too_many_lines)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let command = args.next().ok_or("expected a command (try --help)")?;
    if matches!(command.as_str(), "--help" | "-h") {
        println!(
            "vpack commands:\n  init [--ts|--js|--toml|--yaml] [--name NAME]\n  schema [--dts|--json]\n  plan [--config PATH] [--snapshot] [--nightly] [--target OS-ARCH]\n  tui [--config PATH]\n  gui [--config PATH]\n  build [--config PATH] [--snapshot] [--nightly] [--target OS-ARCH]\n  package [--config PATH] [--snapshot] [--nightly] [--target OS-ARCH]\n  release [--config PATH] [--snapshot] [--nightly] [--target OS-ARCH] [--skip-build] [--skip-publish] [--skip-announce] [--publish-dir PATH] [--publish-vaelget PATH] [--publish-forge FORGE --owner OWNER --repo REPO] [--publish-git-repo PATH --file PATH...] [--push] [--dry-run]\n  publish --to dir --out PATH [--config PATH]\n  publish --to git-repo --repo-dir PATH [--dest SUBDIR] --file PATH... [--commit-message MSG] [--push] [--dry-run]\n  publish --to vaelget --registry PATH [--init] [--name NAME] [--base-url URL] [--force] [--file PATH...] [--config PATH]\n  publish --to github|gitlab|gitea|forgejo --owner OWNER --repo REPO --tag TAG --token-env NAME --title TITLE --notes-file PATH --asset PATH... [--api-base HTTPS_URL] [--draft] [--prerelease] [--dry-run]
  vpkg inspect FILE
  checksum --algorithm ALGORITHM FILE...\n  formats\n  experimental-sbom --name NAME --namespace urn:uuid:UUID --author PERSON --created YYYY-MM-DDTHH:MM:SSZ --out FILE --file FILE [--file FILE...]\n\nExperimental SBOM WIP: selected file inventory only; no dependency discovery, license assertions, supply-chain completeness or full SPDX conformance claim. Linux with trusted procfs, current directory and temporary directory required. Input and output names must be single relative filenames in the current directory; at most 128 inputs, each at most 1 GiB, are copied temporarily. Existing outputs are never overwritten. Concurrent input mutation may yield a mixed snapshot. Metadata and filenames appear in output: do not provide credentials. --author must name the actual person who created the document, not an organization or project. Caller must supply the actual document creation time and a globally unique namespace for each changed document; neither can be verified here.\n\nGitHub dry-run: Linux only; requires accessible trusted procfs. Parent symlinks are followed, so path parents and mount namespace must be trusted. Concurrent file mutation can produce a mixed hash; the plan is not an upload snapshot. Other platforms fail closed. "
        );
        println!(
            "\nCargo lockfile inventory: use experimental-sbom with the same metadata options and --cargo-lock FILE instead of --file. Versions 3 and 4 only; one bounded regular lockfile in the trusted current directory. The lockfile may be stale and includes all entries across platforms, development and optional dependencies, not an actual build or shipped graph. This is not a full SBOM, provenance, or native library inventory. No Cargo process is invoked, and no dependency edges, source identifiers or checksums are asserted."
        );
        println!("\n{}", sign::HELP);
        return Ok(());
    }
    if command == "init" {
        return init::run_init(args);
    }
    if command == "schema" {
        return init::run_schema(args);
    }
    if command == "changelog" {
        return pro_cli::run_changelog(args);
    }
    if command == "sbom" {
        return pro_cli::run_sbom(args);
    }
    if command == "announce" {
        return pro_cli::run_announce(args);
    }
    if command == "vpkg" {
        return vpkg_cli::run_vpkg(args);
    }
    if command == "release" {
        return release_cli::run_release(args);
    }
    if command == "formats" {
        if args.next().is_some() {
            return Err("formats takes no arguments".into());
        }
        for (name, supported) in vaelpack_plan::FORMATS {
            println!(
                "{name}: {}",
                if *supported {
                    "implemented"
                } else {
                    "not implemented"
                }
            );
        }
        return Ok(());
    }
    if command == "checksum" {
        return checksum(args);
    }
    if command == "experimental-sbom" {
        return sbom::run(args);
    }
    if command == "sign" {
        return sign::run(args);
    }
    let args: Vec<String> = args.collect();
    if command == "publish" && publish_target(&args)? == Some("vaelget") {
        return vpkg_cli::run_publish_vaelget(&args);
    }
    if command == "publish" && publish_target(&args)? == Some("git-repo") {
        return release_cli::run_publish_git_repo(&args);
    }
    if command == "publish"
        && matches!(
            publish_target(&args)?,
            Some("github" | "gitlab" | "gitea" | "forgejo")
        )
    {
        return github::run(&args);
    }
    let mut args = args.into_iter();
    if !matches!(
        command.as_str(),
        "plan" | "tui" | "gui" | "build" | "package" | "publish"
    ) {
        return Err(format!("unknown command {command}").into());
    }
    if command == "tui" && !std::io::stdout().is_terminal() {
        return Err("tui requires a terminal".into());
    }
    let mut config = None;
    let mut publisher = None;
    let mut out = None;
    let mut load_opts = vaelpack_plan::LoadOptions::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => config = Some(PathBuf::from(args.next().ok_or("missing config path")?)),
            "--snapshot" => load_opts.snapshot = true,
            "--nightly" => load_opts.nightly = true,
            "--target" => load_opts.targets.push(args.next().ok_or("missing target")?),
            "--env-file" => load_opts
                .env_files
                .push(PathBuf::from(args.next().ok_or("missing --env-file path")?)),
            "--to" if command == "publish" => {
                publisher = Some(args.next().ok_or("missing publisher")?);
            }
            "--out" if command == "publish" => {
                out = Some(PathBuf::from(
                    args.next().ok_or("missing publish directory")?,
                ));
            }
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    if command == "publish" {
        validate_publisher(publisher.as_deref(), out.as_deref())?;
    }
    let config = config.or_else(discover_config).ok_or("no config found")?;
    let plan = load_plan(
        &config,
        &load_opts,
        matches!(command.as_str(), "tui" | "gui"),
    )?;
    dispatch_plan_command(&command, &config, plan, out.as_deref())
}

pub(crate) fn discover_config() -> Option<PathBuf> {
    [
        "vpack.ts",
        "vpack.mts",
        "vpack.js",
        "vpack.mjs",
        "vpack.toml",
        "vpack.yaml",
        "vpack.yml",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
}

fn dispatch_plan_command(
    command: &str,
    config: &Path,
    plan: vaelpack_plan::Plan,
    out: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        "plan" => println!(
            "{}",
            serde_json::to_string_pretty(&plan).map_err(|_| "cannot serialize plan")?
        ),
        "build" => vaelpack_plan::build(&plan)?,
        "tui" => tui(config, plan)?,
        "gui" => gui(config.to_path_buf(), plan)?,
        "package" => vaelpack_plan::package(&plan)?,
        "publish" => vaelpack_plan::publish_dir(&plan, out.ok_or("missing --out")?)?,
        _ => return Err("unknown command".into()),
    }
    Ok(())
}

fn publish_target(args: &[String]) -> Result<Option<&str>, &'static str> {
    let mut target = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--to" => {
                if target.is_some() {
                    return Err("duplicate --to option");
                }
                target = Some(iter.next().ok_or("missing publisher")?.as_str());
            }
            "--config" | "--out" | "--owner" | "--repo" | "--tag" | "--token-env" | "--asset" => {
                iter.next();
            }
            _ => {}
        }
    }
    Ok(target)
}

fn checksum(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let mut algorithm = None;
    let mut files = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--algorithm" {
            algorithm = Some(args.next().ok_or("missing algorithm")?);
        } else {
            files.push(arg);
        }
    }
    let algorithm = algorithm.ok_or("missing --algorithm")?;
    vaelpack_checksum::filename(&algorithm)?;
    if files.is_empty() {
        return Err("checksum requires files".into());
    }
    for file in files {
        println!(
            "{}  {file}",
            vaelpack_checksum::hash(&algorithm, Path::new(&file))?
        );
    }
    Ok(())
}

#[cfg(feature = "gui")]
fn gui(config: PathBuf, plan: vaelpack_plan::Plan) -> Result<(), Box<dyn std::error::Error>> {
    if !vaelpack::display_available(
        std::env::var_os("DISPLAY").as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
    ) {
        return Err("gui requires a display".into());
    }
    eframe::run_native(
        "vpack",
        eframe::NativeOptions::default(),
        Box::new(move |_| {
            Ok(Box::new(Gui {
                config,
                plan,
                status: String::new(),
            }))
        }),
    )
    .map_err(|error| format!("cannot open gui: {error}").into())
}

#[cfg(not(feature = "gui"))]
fn gui(_config: PathBuf, _plan: vaelpack_plan::Plan) -> Result<(), Box<dyn std::error::Error>> {
    if !vaelpack::display_available(
        std::env::var_os("DISPLAY").as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
    ) {
        return Err("gui requires a display".into());
    }
    Err("gui requires the `gui` Cargo feature".into())
}

#[cfg(feature = "gui")]
struct Gui {
    config: PathBuf,
    plan: vaelpack_plan::Plan,
    status: String,
}

#[cfg(feature = "gui")]
impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        eframe::egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Package").clicked() {
                    self.status = match vaelpack_plan::package(&self.plan) {
                        Ok(()) => "Package succeeded".into(),
                        Err(error) => vaelpack::build_error_status(&error),
                    };
                }
                if ui.button("Reload").clicked() {
                    match vaelpack_plan::load(&self.config) {
                        Ok(plan) => {
                            self.plan = plan;
                            self.status = "Config reloaded".into();
                        }
                        Err(error) => self.status = format!("{}: {error}", self.config.display()),
                    }
                }
                if ui.button("Quit").clicked() {
                    ui.ctx()
                        .send_viewport_cmd(eframe::egui::ViewportCommand::Close);
                }
            });
            ui.label(&self.status);
            eframe::egui::ScrollArea::vertical().show(ui, |ui| {
                for line in vaelpack::plan_lines(&self.plan) {
                    ui.label(line);
                }
            });
        });
    }
}

fn load_plan(
    path: &Path,
    opts: &vaelpack_plan::LoadOptions,
    tui: bool,
) -> Result<vaelpack_plan::Plan, Box<dyn std::error::Error>> {
    vaelpack_plan::load_with_options(path, opts).map_err(|error| {
        if tui {
            format!("{}: {error}", path.display()).into()
        } else {
            error.into()
        }
    })
}

fn validate_publisher(
    to: Option<&str>,
    out: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let to = to.ok_or("missing --to")?;
    if to != "dir" {
        return Err(format!("publisher {to} is not implemented").into());
    }
    if out.is_none() {
        return Err("missing --out".into());
    }
    Ok(())
}

fn tui(config: &Path, mut plan: vaelpack_plan::Plan) -> std::io::Result<()> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind};
    let mut status = String::new();
    let mut scroll = 0usize;
    let mut footer_scroll = 0u16;
    ratatui::run(|terminal| {
        loop {
            terminal.draw(|frame| {
                vaelpack::render_plan(frame, &plan, &status, &mut scroll, footer_scroll);
            })?;
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                match key.code {
                    KeyCode::Char('q') => break Ok(()),
                    KeyCode::Up => scroll = scroll.saturating_sub(1),
                    KeyCode::Down => scroll = scroll.saturating_add(1),
                    KeyCode::PageUp => footer_scroll = footer_scroll.saturating_sub(1),
                    KeyCode::PageDown => footer_scroll = footer_scroll.saturating_add(1),
                    KeyCode::Char('p') => {
                        footer_scroll = 0;
                        status = match vaelpack_plan::package(&plan) {
                            Ok(()) => "Package succeeded".into(),
                            Err(error) => vaelpack::build_error_status(&error),
                        };
                    }
                    KeyCode::Char('r') => match vaelpack_plan::load(config) {
                        Ok(reloaded) => {
                            plan = reloaded;
                            scroll = 0;
                            status = "Config reloaded".into();
                        }
                        Err(error) => status = format!("{}: {error}", config.display()),
                    },
                    _ => {}
                }
            }
        }
    })
}
