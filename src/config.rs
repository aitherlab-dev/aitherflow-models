use std::path::PathBuf;

use crate::secrets;
use crate::types::{ExternalModelsConfig, Provider, ProviderConfig};

/// Path to aitherflow config directory
fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("/tmp"))
                .join(".config")
        })
        .join("aither-flow")
}

/// Path to external_models.json config file
fn config_path() -> PathBuf {
    config_dir().join("external_models.json")
}

/// Load external models configuration from disk.
/// API keys are NOT included — they live in the system keyring.
pub fn load_config() -> Result<ExternalModelsConfig, String> {
    let path = config_path();
    if !path.exists() {
        return Ok(default_config());
    }
    // Migrate legacy "groq" provider → "google" before parsing
    let data = std::fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read config: {e}"))?;
    let raw: String = data.replace("\"groq\"", "\"google\"");
    serde_json::from_str::<ExternalModelsConfig>(&raw)
        .map_err(|e| format!("Failed to parse config: {e}"))
}

/// Get API key for a provider from the system keyring
pub fn get_api_key(provider: &Provider) -> Option<String> {
    secrets::get_secret(provider.secret_key())
}

/// Get the custom base URL for a provider from saved config.
pub fn get_provider_base_url(provider: &Provider) -> Option<String> {
    load_config()
        .ok()?
        .providers
        .iter()
        .find(|p| p.provider == *provider)
        .and_then(|p| p.base_url.clone())
}

/// Default configuration with all providers disabled.
fn default_config() -> ExternalModelsConfig {
    ExternalModelsConfig {
        providers: vec![
            ProviderConfig {
                provider: Provider::OpenRouter,
                enabled: false,
                default_model: String::new(),
                base_url: None,
            },
            ProviderConfig {
                provider: Provider::Google,
                enabled: false,
                default_model: String::new(),
                base_url: None,
            },
            ProviderConfig {
                provider: Provider::Ollama,
                enabled: false,
                default_model: String::new(),
                base_url: None,
            },
        ],
        vision_profile: None,
    }
}
