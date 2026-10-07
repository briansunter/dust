use anyhow::Result;
use clap::{Parser, Subcommand};
use dust::{
    engine::Document,
    protocol::{Session, serve},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
#[derive(Parser)]
#[command(name = "dust", version, about = "Pixel art for humans and agents")]
struct Cli {
    #[arg(long, global = true, default_value = ".")]
    workspace: PathBuf,
    #[command(subcommand)]
    command: Option<Mode>,
}
#[derive(Subcommand)]
enum Mode {
    /// Open the native studio. --mcp shares its live document with a stdio MCP client.
    Studio {
        file: Option<PathBuf>,
        #[arg(long)]
        mcp: bool,
    },
    /// Serve the Model Context Protocol over stdin/stdout.
    Mcp,
    /// Read {tool, arguments} JSON objects, one per line; emit structured responses.
    Run,
    /// Print the discoverable tool/command schema.
    Schema {
        /// Optional tool name to print only that tool's schema.
        tool: Option<String>,
    },
    /// Create a sample animated project and exports in the workspace.
    Demo,
}
fn main() -> Result<()> {
    let cli = Cli::parse();
    let session = Arc::new(Mutex::new(Session::new(
        &cli.workspace,
        Document::new("Untitled".into(), 32, 32)?,
    )?));
    match cli.command.unwrap_or(Mode::Studio {
        file: None,
        mcp: false,
    }) {
        Mode::Schema { tool } => {
            if let Some(t) = tool {
                match t.as_str() {
                    "asset" | "asset_compose" | "asset_patch" | "asset_schema" => println!(
                        "{}",
                        serde_json::to_string_pretty(&dust::asset::asset_schemas())?
                    ),
                    "command" | "command_schema" | "edit" => println!(
                        "{}",
                        serde_json::to_string_pretty(&schemars::schema_for!(
                            dust::engine::Command
                        ))?
                    ),
                    _ => println!(
                        "{}",
                        serde_json::to_string_pretty(&dust::protocol::tools_list())?
                    ),
                }
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&dust::protocol::tools_list())?
                )
            }
        }
        Mode::Mcp => serve(session, true)?,
        Mode::Run => serve(session, false)?,
        Mode::Demo => {
            let script = include_str!("../examples/lantern.jsonl");
            let mut s = session.lock().unwrap();
            for line in script.lines() {
                let v: serde_json::Value = serde_json::from_str(line)?;
                s.call(v["tool"].as_str().unwrap(), v["arguments"].clone())?;
            }
            println!("{}", s.editor.summary());
        }
        Mode::Studio { file, mcp } => {
            if let Some(path) = file {
                session.lock().unwrap().open(&path.canonicalize()?)?;
            }
            #[cfg(feature = "gui")]
            {
                if mcp {
                    let s = session.clone();
                    std::thread::spawn(move || {
                        if let Err(e) = serve(s, true) {
                            eprintln!("MCP: {e}");
                        }
                    });
                }
                dust::gui::run(session).map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            #[cfg(not(feature = "gui"))]
            {
                let _ = mcp;
                anyhow::bail!("GUI not compiled; build with default features");
            }
        }
    }
    Ok(())
}
