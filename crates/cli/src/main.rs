use clap::{Parser, Subcommand};
use modsmith_core::nexus::{NexusClient, NexusError, UserValidation};

const SCHEMA_VERSION: u32 = 1;

#[derive(Parser)]
#[command(name = "modsmith", version, about = "Linux-native mod manager and 3D studio")]
struct Cli {
    /// Emit a single machine-readable JSON envelope on stdout
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Nexus Mods account and API checks
    Nexus {
        #[command(subcommand)]
        command: NexusCommand,
    },
}

#[derive(Subcommand)]
enum NexusCommand {
    /// Validate the configured API key against the Nexus API
    Status,
}

fn main() {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(Output::NexusStatus(user)) => {
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"schema": SCHEMA_VERSION, "ok": true, "data": user})
                );
            } else {
                let name = user.name.as_deref().unwrap_or("(no name)");
                println!("user: {name} (id {})", user.user_id);
                println!("premium: {}", user.is_premium);
                println!("supporter: {}", user.is_supporter);
            }
        }
        Err(error) => {
            let (code, exit_code) = match error.downcast_ref::<NexusError>() {
                Some(NexusError::MissingKey(_) | NexusError::KeyFile { .. }) => ("config", 2),
                _ => ("error", 1),
            };
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "schema": SCHEMA_VERSION,
                        "ok": false,
                        "error": {"code": code, "message": error.to_string()}
                    })
                );
            } else {
                eprintln!("error: {error}");
            }
            std::process::exit(exit_code);
        }
    }
}

enum Output {
    NexusStatus(UserValidation),
}

fn run(cli: &Cli) -> Result<Output, Box<dyn std::error::Error>> {
    match &cli.command {
        Command::Nexus {
            command: NexusCommand::Status,
        } => {
            let client = NexusClient::from_config()?;
            Ok(Output::NexusStatus(client.validate_user()?))
        }
    }
}
