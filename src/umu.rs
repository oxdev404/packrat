use std::{
    fs::{self, Permissions},
    io,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::Command,
};
use serde::Deserialize;

const API: &str = "https://api.github.com/repos/Open-Wine-Components/umu-launcher/releases/latest";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>
}

pub fn ensure_umu_run() -> io::Result<PathBuf> {
    let Some(data_dir) = dirs::data_local_dir() else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no data dir"))?;
    };
    let umu_run = data_dir.join("umu-run");

    // 1. Latest release + zipapp asset
    let Ok(api) = Command::new("curl")
        .args(["-fsSL", API])
        .output()
    else {
        return Err(io::Error::new(io::ErrorKind::Other, "failed to run curl"))?;
    };
    if !api.status.success() {
        let stderr = String::from_utf8_lossy(&api.stderr);
        return Err(io::Error::new(io::ErrorKind::Other, format!("curl failed to fetch release info: {}", stderr.trim())))?;
    }
    let Ok(release) = serde_json::from_slice::<Release>(&api.stdout) else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "failed to parse release JSON"))?;
    };
    let Some(asset) = release.assets.iter().find(|a| a.name.ends_with("-zipapp.tar")) else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no zipapp asset"))?;
    };

    // 2. Skip if already up to date
    if umu_run.is_file() {
        let ver = Command::new(&umu_run).arg("--version").output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let installed = ver
            .split_whitespace()
            .position(|w| w == "version")
            .and_then(|i| ver.split_whitespace().nth(i + 1));
        if installed == Some(release.tag_name.as_str()) {
            return Ok(umu_run);
        }
    }

    // 3. Download
    let stage = std::env::temp_dir().join("packrat-umu");
    let Ok(()) = fs::create_dir_all(&stage) else {
        return Err(io::Error::new(io::ErrorKind::Other, "failed to create staging directory"))?;
    };
    let tarball = stage.join(&asset.name);
    let Some(tarball_path) = tarball.to_str() else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 tarball path"))?;
    };
    let Ok(dl) = Command::new("curl")
        .args(["-fsSL", "-o", tarball_path, &asset.browser_download_url])
        .status()
    else {
        return Err(io::Error::new(io::ErrorKind::Other, "failed to run curl"))?;
    };
    if !dl.success() {
        fs::remove_file(&tarball).ok();
        return Err(io::Error::new(io::ErrorKind::Other, "download failed"))?;
    }

    // 4. Verify SHA-256 against the API digest
    if let Some(digest) = asset.digest.as_deref() {
        let expected = digest.strip_prefix("sha256:").unwrap_or(digest);
        let Ok(sum_output) = Command::new("sha256sum").arg(&tarball).output() else {
            return Err(io::Error::new(io::ErrorKind::Other, "failed to run sha256sum"))?;
        };
        let sum = String::from_utf8_lossy(&sum_output.stdout)
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string();
        if !expected.eq_ignore_ascii_case(&sum) {
            fs::remove_file(&tarball).ok();
            return Err(io::Error::new(io::ErrorKind::InvalidData, "SHA-256 mismatch"))?;
        }
    }

    // 5. Extract only umu/umu-run (tar is uncompressed; -O streams to stdout)
    let Ok(member) = Command::new("tar")
        .args(["-xOf", tarball_path, "umu/umu-run"])
        .output()
    else {
        return Err(io::Error::new(io::ErrorKind::Other, "failed to run tar"))?;
    };
    if !member.status.success() {
        fs::remove_file(&tarball).ok();
        return Err(io::Error::new(io::ErrorKind::Other, "failed to extract umu-run"))?;
    }
    let Ok(()) = fs::write(&umu_run, &member.stdout) else {
        return Err(io::Error::new(io::ErrorKind::Other, "failed to write umu-run"))?;
    };
    let Ok(()) = fs::set_permissions(&umu_run, Permissions::from_mode(0o755)) else {
        return Err(io::Error::new(io::ErrorKind::Other, "failed to make umu-run executable"))?;
    };
    fs::remove_file(&tarball).ok();

    Ok(umu_run)
}
