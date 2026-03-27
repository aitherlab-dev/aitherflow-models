use keyring::Entry;

const SERVICE: &str = "aitherflow";

/// Retrieve a secret from the system keyring. Returns None if not found
/// or keyring unavailable.
pub fn get_secret(key: &str) -> Option<String> {
    match Entry::new(SERVICE, key) {
        Ok(entry) => match entry.get_password() {
            Ok(pw) => Some(pw),
            Err(keyring::Error::NoEntry) => None,
            Err(e) => {
                eprintln!("[secrets] Failed to read '{key}': {e}");
                None
            }
        },
        Err(e) => {
            eprintln!("[secrets] Keyring unavailable for '{key}': {e}");
            None
        }
    }
}
