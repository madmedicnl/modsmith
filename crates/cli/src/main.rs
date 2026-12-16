use clap::{Parser, Subcommand};
use modsmith_core::nexus::NexusClient;

#[derive(Parser)]
#[command(name = "modsmith", version, about = "Linux-native mod manager and 3D studio")]
struct Cli {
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
    let result = match cli.command {
        Command::Nexus {
            command: NexusCommand::Status,
        } => nexus_status(),
    };
    if let Err(error) = result {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn nexus_status() -> Result<(), Box<dyn std::error::Error>> {
    let client = NexusClient::from_config()?;
    let user = client.validate_user()?;
    let name = user.name.as_deref().unwrap_or("(no name)");
    println!("user: {name} (id {})", user.user_id);
    println!("premium: {}", user.is_premium);
    println!("supporter: {}", user.is_supporter);
    Ok(())
}
