//! `lunfa-cli`: Lunfa without a window.
//!
//! Everything the UI can do is a [`Command`], and `lunfa-cli session` accepts every command
//! as a line of JSON, with no per-command code here. That is how agents and CI test Lunfa
//! without clicking (`AGENTS.md`). `lunfa-cli commands` lists them all.

use std::io::{self, BufRead, Write};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use lunfa_core::session::{decode_command, encode_event};
use lunfa_core::{Command, CommandSender, Core, Event, FakeBackend, RequestId, registry};
use tokio::sync::mpsc;

#[derive(Debug, Parser)]
#[command(
    name = "lunfa-cli",
    version,
    about = "Headless Lunfa: run any command without the UI"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Show the versions and the backend in use.
    Info,
    /// List every command the core accepts.
    Commands {
        /// Print JSON instead of a table, with a valid example of each command.
        #[arg(long)]
        json: bool,
    },
    /// Read commands as JSON lines on stdin and print events as JSON lines on stdout.
    ///
    /// Each command is answered before the next line is read, so the output order is
    /// deterministic. Events the core pushes on its own appear before the next answer.
    Session,
}

fn main() -> Result<()> {
    init_logging();
    let cli = Cli::parse();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    match cli.command {
        Cmd::Info => info(&mut out),
        Cmd::Commands { json } => commands(&mut out, json),
        Cmd::Session => session(io::stdin().lock(), &mut out),
    }
}

/// Logs go to stderr, so stdout stays clean JSON. Filter with `LUNFA_LOG`.
fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("LUNFA_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .with_ansi(io::IsTerminal::is_terminal(&io::stderr()))
        .init();
}

fn info(out: &mut impl Write) -> Result<()> {
    let mut client = Client::start()?;
    let answer = client.request(
        Command::GetInfo {
            request_id: RequestId(1),
        },
        |_| Ok(()),
    )?;
    client.finish()?;
    let Event::Info {
        core_version,
        api_version,
        backend,
        ..
    } = answer
    else {
        bail!("the core answered get_info with {:?}", answer.kind());
    };
    writeln!(out, "lunfa-cli {}", env!("CARGO_PKG_VERSION"))?;
    writeln!(out, "core {core_version}, protocol {api_version}")?;
    writeln!(out, "backend: {backend}")?;
    Ok(())
}

fn commands(out: &mut impl Write, json: bool) -> Result<()> {
    if json {
        let list: Vec<_> = registry()
            .map(|info| {
                serde_json::json!({
                    "name": info.name,
                    "summary": info.summary,
                    "reply": info.reply.name(),
                    "example": info.kind.example(RequestId(1)),
                })
            })
            .collect();
        serde_json::to_writer_pretty(&mut *out, &list)?;
        writeln!(out)?;
    } else {
        for info in registry() {
            writeln!(
                out,
                "{:<20} -> {:<14} {}",
                info.name,
                info.reply.name(),
                info.summary
            )?;
        }
    }
    Ok(())
}

fn session(input: impl BufRead, out: &mut impl Write) -> Result<()> {
    let mut client = Client::start()?;
    let mut print = |event: &Event| -> Result<()> {
        writeln!(out, "{}", encode_event(event))?;
        out.flush().context("could not write to stdout")
    };
    client.drain_startup(&mut print)?;

    for line in input.lines() {
        let line = line.context("could not read stdin")?;
        if line.trim().is_empty() {
            continue;
        }
        match decode_command(&line) {
            Ok(command) => {
                let answer = client.request(command, &mut print)?;
                print(&answer)?;
            }
            Err(err) => print(&err.into_event())?,
        }
    }
    client.finish()
}

/// A core plus the receiving end of its events, used synchronously.
struct Client {
    core: Core,
    sender: CommandSender,
    events: mpsc::Receiver<Event>,
}

impl Client {
    fn start() -> Result<Self> {
        let (core, events) = Core::spawn(FakeBackend::new).context("could not start the core")?;
        let sender = core.sender();
        Ok(Self {
            core,
            sender,
            events,
        })
    }

    /// Passes the first event (always the startup state) to `on_event`.
    fn drain_startup(&mut self, mut on_event: impl FnMut(&Event) -> Result<()>) -> Result<()> {
        let event = self.next_event()?;
        on_event(&event)
    }

    /// Sends one command and returns its answer. Events that are not the answer go to
    /// `on_event` as they arrive.
    fn request(
        &mut self,
        command: Command,
        mut on_event: impl FnMut(&Event) -> Result<()>,
    ) -> Result<Event> {
        let id = command.request_id();
        if let Err(error_event) = self.sender.submit_blocking(command) {
            return Ok(error_event);
        }
        loop {
            let event = self.next_event()?;
            if event.request_id() == Some(id) {
                return Ok(event);
            }
            on_event(&event)?;
        }
    }

    /// The next event. Blocks: this binary has no async code.
    fn next_event(&mut self) -> Result<Event> {
        self.events
            .blocking_recv()
            .ok_or_else(|| anyhow!("the core stopped unexpectedly"))
    }

    fn finish(self) -> Result<()> {
        let Self {
            core,
            sender,
            events,
        } = self;
        drop(sender);
        drop(events);
        core.finish().context("the core did not stop cleanly")
    }
}
