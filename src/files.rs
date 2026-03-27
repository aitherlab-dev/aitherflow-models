use std::path::Path;

/// Validate that a path is safe (no traversal attacks).
pub fn validate_path_safe(path: &Path) -> Result<(), String> {
    let path_str = path.to_string_lossy();
    let path_lower = path_str.to_ascii_lowercase();
    if path_lower.contains("%2e%2e") || path_lower.contains("%2f") || path_lower.contains("%5c") {
        return Err("Path contains URL-encoded traversal sequences".into());
    }

    let canonical = match path.canonicalize() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[files] Cannot canonicalize {}: {e}", path.display());
            let mut resolved = None;
            for ancestor in path.ancestors().skip(1) {
                if let Ok(c) = ancestor.canonicalize() {
                    if let Ok(rest) = path.strip_prefix(ancestor) {
                        for component in rest.components() {
                            if matches!(component, std::path::Component::ParentDir) {
                                return Err("Path traversal in non-existent portion".into());
                            }
                        }
                        let joined = c.join(rest);
                        if !joined.starts_with(&c) {
                            return Err("Path escapes resolved ancestor after join".into());
                        }
                        resolved = Some(joined);
                    }
                    break;
                }
            }
            resolved.ok_or_else(|| "Cannot resolve path: no existing ancestor".to_string())?
        }
    };

    // Block access to sensitive directories
    let canonical_str = canonical.to_string_lossy();
    let blocked = ["/proc", "/sys", "/dev"];
    for prefix in &blocked {
        if canonical_str.starts_with(prefix) {
            return Err(format!("Access to {prefix} is not allowed"));
        }
    }

    Ok(())
}
