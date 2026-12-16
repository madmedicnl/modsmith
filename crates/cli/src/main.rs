use std::path::PathBuf;

use clap::{Parser, Subcommand};
use modsmith_core::deploy::{self, DeployOptions};
use modsmith_core::error::Error as CoreError;
use modsmith_core::games;
use modsmith_core::nexus::{NexusClient, NexusError, UserValidation};
use modsmith_core::store::Store;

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
    /// Game installation detection
    Games {
        #[command(subcommand)]
        command: GamesCommand,
    },
    /// Manage mods in the content-addressed store
    Mods {
        #[command(subcommand)]
        command: ModsCommand,
    },
    /// Manage profiles
    Profiles {
        #[command(subcommand)]
        command: ProfilesCommand,
    },
    /// Deploy a profile's enabled mods into the game directory
    Deploy {
        #[arg(long)]
        profile: String,
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
        /// Show the plan without touching any files
        #[arg(long)]
        dry_run: bool,
        /// Allow overwriting or replacing files not managed by this deploy
        #[arg(long)]
        force: bool,
        /// Confirm destructive actions
        #[arg(long)]
        yes: bool,
    },
    /// Remove all files deployed by a profile and restore backups
    Purge {
        #[arg(long)]
        profile: String,
        /// Show the plan without touching any files
        #[arg(long)]
        dry_run: bool,
        /// Confirm removing deployed files
        #[arg(long)]
        yes: bool,
    },
    /// Inspect games, profiles and active deploys
    Status {
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum NexusCommand {
    /// Validate the configured API key against the Nexus API
    Status,
}

#[derive(Subcommand)]
enum GamesCommand {
    /// Detect supported game installations
    Detect {
        /// Override the game install directory (or its Data directory)
        #[arg(long)]
        game_path: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ModsCommand {
    /// Import an archive (zip, 7z, rar) into the store
    Add {
        archive: PathBuf,
        /// Display name for the mod (defaults to the archive file stem)
        #[arg(long)]
        name: Option<String>,
    },
    /// List mods in the store
    List,
}

#[derive(Subcommand)]
enum ProfilesCommand {
    /// Create a profile
    Create {
        name: String,
        #[arg(long)]
        game: String,
    },
    /// List profiles
    List,
    /// Enable a mod in a profile (appended last = highest deploy priority)
    Enable { profile: String, mod_id: String },
    /// Disable a mod in a profile
    Disable { profile: String, mod_id: String },
}

enum AppError {
    Core(CoreError),
    Nexus(NexusError),
}

impl From<CoreError> for AppError {
    fn from(error: CoreError) -> Self {
        AppError::Core(error)
    }
}

impl From<NexusError> for AppError {
    fn from(error: NexusError) -> Self {
        AppError::Nexus(error)
    }
}

impl AppError {
    fn code(&self) -> &'static str {
        match self {
            AppError::Core(error) => error.code(),
            AppError::Nexus(NexusError::MissingKey(_) | NexusError::KeyFile { .. }) => "config",
            AppError::Nexus(_) => "error",
        }
    }

    fn exit_code(&self) -> i32 {
        match self {
            AppError::Core(error) => error.exit_code(),
            AppError::Nexus(NexusError::MissingKey(_) | NexusError::KeyFile { .. }) => 2,
            AppError::Nexus(_) => 1,
        }
    }
}

struct Output {
    data: serde_json::Value,
    human: String,
}

fn main() {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(output) => {
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"schema": SCHEMA_VERSION, "ok": true, "data": output.data})
                );
            } else if !output.human.is_empty() {
                println!("{}", output.human);
            }
        }
        Err(error) => {
            let message = match &error {
                AppError::Core(e) => e.to_string(),
                AppError::Nexus(e) => e.to_string(),
            };
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "schema": SCHEMA_VERSION,
                        "ok": false,
                        "error": {"code": error.code(), "message": message}
                    })
                );
            } else {
                eprintln!("error: {message}");
            }
            std::process::exit(error.exit_code());
        }
    }
}

fn json_output<T: serde::Serialize>(value: &T) -> Result<Output, AppError> {
    let data = serde_json::to_value(value)
        .map_err(|e| CoreError::Other(format!("cannot serialize output: {e}")))?;
    let human = serde_json::to_string_pretty(&data).unwrap_or_default();
    Ok(Output { data, human })
}

fn run(cli: &Cli) -> Result<Output, AppError> {
    match &cli.command {
        Command::Nexus {
            command: NexusCommand::Status,
        } => {
            let client = NexusClient::from_config()?;
            let user: UserValidation = client.validate_user()?;
            let name = user.name.as_deref().unwrap_or("(no name)").to_owned();
            Ok(Output {
                data: serde_json::to_value(&user).map_err(CoreError::from)?,
                human: format!(
                    "user: {name} (id {})\npremium: {}\nsupporter: {}",
                    user.user_id, user.is_premium, user.is_supporter
                ),
            })
        }
        Command::Games {
            command: GamesCommand::Detect { game_path },
        } => {
            let fo4 = games::detect_fo4(game_path.as_deref())?;
            let list: Vec<_> = fo4.into_iter().collect();
            let human = if list.is_empty() {
                "no supported games detected".to_owned()
            } else {
                list.iter()
                    .map(|g| format!("{}: {} ({})", g.name, g.install_dir, g.source))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(Output {
                data: serde_json::json!({ "games": list }),
                human,
            })
        }
        Command::Mods { command } => {
            let store = Store::open_default()?;
            match command {
                ModsCommand::Add { archive, name } => {
                    let outcome = store.add_archive(archive, name.as_deref())?;
                    let human = format!(
                        "{} mod {} '{}' ({} files)",
                        if outcome.created { "added" } else { "existing" },
                        outcome.record.id,
                        outcome.record.name,
                        outcome.record.files.len()
                    );
                    let mut out = json_output(&outcome)?;
                    out.human = human;
                    Ok(out)
                }
                ModsCommand::List => {
                    let mods = store.list_mods()?;
                    let human = if mods.is_empty() {
                        "no mods in store".to_owned()
                    } else {
                        mods.iter()
                            .map(|m| format!("{}  {}  ({} files)", m.id, m.name, m.files.len()))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    Ok(Output {
                        data: serde_json::json!({ "mods": mods }),
                        human,
                    })
                }
            }
        }
        Command::Profiles { command } => {
            let store = Store::open_default()?;
            match command {
                ProfilesCommand::Create { name, game } => {
                    let profile = store.create_profile(name, game)?;
                    let human = format!("created profile '{}' for {}", profile.name, profile.game);
                    let mut out = json_output(&profile)?;
                    out.human = human;
                    Ok(out)
                }
                ProfilesCommand::List => {
                    let profiles = store.list_profiles()?;
                    let human = if profiles.is_empty() {
                        "no profiles".to_owned()
                    } else {
                        profiles
                            .iter()
                            .map(|p| format!("{}  {}  ({} mods)", p.name, p.game, p.mods.len()))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    Ok(Output {
                        data: serde_json::json!({ "profiles": profiles }),
                        human,
                    })
                }
                ProfilesCommand::Enable { profile, mod_id } => {
                    let updated = store.enable_mod(profile, mod_id)?;
                    json_output(&updated)
                }
                ProfilesCommand::Disable { profile, mod_id } => {
                    let updated = store.disable_mod(profile, mod_id)?;
                    json_output(&updated)
                }
            }
        }
        Command::Deploy {
            profile,
            game_path,
            dry_run,
            force,
            yes,
        } => {
            let store = Store::open_default()?;
            let report = deploy::deploy(
                &store,
                profile,
                DeployOptions {
                    game_path: game_path.as_deref(),
                    dry_run: *dry_run,
                    force: *force,
                    yes: *yes,
                },
            )?;
            json_output(&report)
        }
        Command::Purge {
            profile,
            dry_run,
            yes,
        } => {
            let store = Store::open_default()?;
            let report = deploy::purge(&store, profile, *dry_run, *yes)?;
            json_output(&report)
        }
        Command::Status { game_path } => {
            let store = Store::open_default()?;
            let fo4 = games::detect_fo4(game_path.as_deref())?;
            let games: Vec<_> = fo4.into_iter().collect();
            let profiles = store.list_profiles()?;
            let manifests = deploy::list_manifests(&store)?;
            let human = format!(
                "games: {}\nprofiles: {}\ndeploys: {}",
                games.len(),
                profiles.len(),
                manifests.len()
            );
            Ok(Output {
                data: serde_json::json!({
                    "games": games,
                    "profiles": profiles,
                    "deploys": manifests,
                }),
                human,
            })
        }
    }
}
