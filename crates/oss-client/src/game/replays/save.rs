//! Saving the tape: a file beside the settings on the desktop, a download in
//! the browser.

/// The file a clip is saved as, by the UTC time it was saved.
pub fn file_name(secs: u64) -> String {
    format!("oss-{}.ossr", crate::app::utc_stamp(secs))
}

fn now_secs() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Saves `bytes`; says where, or why not.
#[cfg(not(target_arch = "wasm32"))]
pub fn save(bytes: &[u8]) -> Result<String, String> {
    let dir = crate::config::default_dir().map_or_else(
        || std::path::PathBuf::from("replays"),
        |d| d.join("replays"),
    );
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let base = file_name(now_secs());
    let mut path = dir.join(&base);
    let mut n = 1;
    while path.exists() && n < 100 {
        path = dir.join(base.replace(".ossr", &format!("-{n}.ossr")));
        n += 1;
    }
    std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// Saves `bytes` as a download.
#[cfg(target_arch = "wasm32")]
pub fn save(bytes: &[u8]) -> Result<String, String> {
    let name = file_name(now_secs());
    crate::web::save_file(&name, bytes)?;
    Ok(format!("{name} (downloaded)"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn named_by_the_time() {
        assert_eq!(super::file_name(0), "oss-1970-01-01-000000.ossr");
    }
}
