use std::sync::OnceLock;

use clap::{Parser, Subcommand};
use plume_core::AnisetteConfiguration;
use plume_store::AccountStore;

pub mod account;
pub mod device;
pub mod macho;
pub mod sign;

#[derive(Debug, Parser)]
#[command(
    name = "plumesign",
    author,
    version,
    about = "iOS code signing and inspection tool",
    disable_help_subcommand = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Anisette server for this run, e.g. http://localhost:6969. Takes priority over
    /// IMPACTOR_ANISETTE_URL and the server saved with `account anisette`.
    #[arg(long = "anisette-url", value_name = "URL", global = true)]
    pub anisette_url: Option<String>,

    #[command(subcommand)]
    pub command: Commands,
}

static ANISETTE_URL_OVERRIDE: OnceLock<Option<String>> = OnceLock::new();

/// Remembers `--anisette-url` for [`anisette_config`].
pub fn set_anisette_url_override(url: Option<String>) {
    let _ = ANISETTE_URL_OVERRIDE.set(url);
}

/// Anisette settings for this run: `--anisette-url`, then `IMPACTOR_ANISETTE_URL`,
/// then the saved server, then the built-in default.
pub fn anisette_config() -> AnisetteConfiguration {
    let store = AccountStore::load_sync(&Some(crate::get_data_path().join("accounts.json"))).ok();
    let explicit = ANISETTE_URL_OVERRIDE.get().and_then(|url| url.as_deref());
    plume_store::anisette_configuration(crate::get_data_path(), explicit, store.as_ref())
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Sign an iOS app bundle with certificate and provisioning profile
    Sign(sign::SignArgs),
    /// Inspect Mach-O binaries
    MachO(macho::MachArgs),
    /// Manage Apple Developer account authentication
    Account(account::AccountArgs),
    /// Device management commands
    Device(device::DeviceArgs),
}
