//! HTTPS without account credentials. Never include a redirect URL, response
//! body or request in UI errors (CDN links may contain signed query strings).
use crate::{
    Error, Result, keys,
    manifest::{self, Verified},
    network::{self, Client, Purpose},
};
use diag_model::{UpdateCheckTrigger, UpdateConfig, UpdateManifest, UpdateState};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, Write},
    path::Path,
    time::{Duration, Instant},
};
use ureq::{Body, http::Response};

fn allowed_redirect(next: &str, cfg: &UpdateConfig) -> bool {
    if next.len() > 16384
        || next.contains(['\\', '#'])
        || next.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    if manifest::validate_download_url(next, cfg).is_ok() {
        return true;
    }
    [
        "release-assets.githubusercontent.com",
        "objects.githubusercontent.com",
        "github-releases.githubusercontent.com",
    ]
    .iter()
    .any(|host| next.starts_with(&format!("https://{host}/")))
}

fn request<T>(
    client: &mut Client<'_>,
    cfg: &UpdateConfig,
    url: &str,
    target: &'static str,
    mut read: impl FnMut(Response<Body>, u8) -> Result<T>,
) -> Result<T> {
    enum Hop<T> {
        Redirect(String),
        Done(T),
    }
    let mut current = url.to_owned();
    for _ in 0..7 {
        let hop = client.get(&current, target, None, |response, attempt| {
            match response.status().as_u16() {
                200 => read(response, attempt).map(Hop::Done),
                301 | 302 | 303 | 307 | 308 => {
                    let next = response
                        .headers()
                        .get("location")
                        .and_then(|s| s.to_str().ok())
                        .ok_or(Error::Url)?;
                    if !allowed_redirect(next, cfg) {
                        return Err(Error::Url);
                    }
                    Ok(Hop::Redirect(next.to_owned()))
                }
                code => Err(Error::Http(code)),
            }
        })?;
        match hop {
            Hop::Redirect(next) => current = next,
            Hop::Done(value) => return Ok(value),
        }
    }
    Err(Error::Url)
}

fn small(
    client: &mut Client<'_>,
    cfg: &UpdateConfig,
    url: &str,
    limit: u64,
    target: &'static str,
) -> Result<Vec<u8>> {
    request(client, cfg, url, target, |mut response, attempt| {
        let mut data = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(limit + 1)
            .read_to_end(&mut data)
            .map_err(|e| network::body_error(e, target, attempt))?;
        if data.len() as u64 > limit {
            return Err(Error::Manifest);
        }
        Ok(data)
    })
}

pub(crate) fn fetch_latest_manifest(
    cfg: &UpdateConfig,
    trigger: UpdateCheckTrigger,
    stop: &dyn Fn() -> bool,
) -> Result<Verified> {
    if !cfg.enabled {
        return Err(Error::Disabled);
    }
    let key = keys::public_key()?;
    let url = format!(
        "{}/latest/download/manifest.json",
        manifest::releases_url(cfg)?
    );
    let purpose = match trigger {
        UpdateCheckTrigger::StartupAuto => Purpose::StartupMetadata,
        UpdateCheckTrigger::Manual => Purpose::Metadata,
    };
    let mut client = Client::new(stop, purpose);
    let raw = small(
        &mut client,
        cfg,
        &url,
        crate::MANIFEST_LIMIT,
        "release-manifest",
    )?;
    let sig = small(
        &mut client,
        cfg,
        &format!("{url}.sig"),
        512,
        "release-signature",
    )?;
    network::active(stop)?;
    manifest::authenticate(&raw, &sig, &key, cfg)
}

pub(crate) fn download_and_verify_asset(
    cfg: &UpdateConfig,
    exe_dir: &Path,
    signed: &Verified,
    progress: &mut impl FnMut(UpdateState) -> Result<()>,
) -> Result<File> {
    let m = &signed.0;
    manifest::validate_download_url(&m.download_url, cfg)?;
    let mut archive = Client::new(&|| false, Purpose::Archive);
    let mut response = request(
        &mut archive,
        cfg,
        &m.download_url,
        "release-zip",
        |resp, _| Ok(resp),
    )?;
    if let Some(value) = response.headers().get("content-length")
        && value.to_str().ok().and_then(|s| s.parse::<u64>().ok()) != Some(m.size_bytes)
    {
        return Err(Error::Size);
    }
    stream_asset(response.body_mut().as_reader(), exe_dir, m, progress)
}

pub(crate) fn stream_asset(
    mut reader: impl Read,
    exe_dir: &Path,
    m: &UpdateManifest,
    progress: &mut impl FnMut(UpdateState) -> Result<()>,
) -> Result<File> {
    if !(1..=crate::MAX_ASSET).contains(&m.size_bytes) {
        return Err(Error::Size);
    }
    if !crate::verify::valid_sha256(&m.sha256) {
        return Err(Error::Manifest);
    }
    let path = exe_dir.join(".update_staging/update.zip");
    let mut options = OpenOptions::new();
    options.create_new(true).read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let mut file = options.open(&path)?;
    let mut verify = || -> Result<()> {
        let mut hasher = Sha256::new();
        let mut total = 0;
        let mut buffer = vec![0; 64 * 1024];
        let mut last = Instant::now();
        loop {
            let n = reader
                .read(&mut buffer)
                .map_err(|e| network::body_error(e, "release-zip", 1))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > m.size_bytes {
                return Err(Error::Size);
            }
            hasher.update(&buffer[..n]);
            file.write_all(&buffer[..n])?;
            if total == m.size_bytes || last.elapsed() >= Duration::from_millis(60) {
                progress(UpdateState::Downloading {
                    version: m.version.clone(),
                    downloaded_bytes: total,
                    total_bytes: m.size_bytes,
                })?;
                last = Instant::now();
            }
        }
        if total != m.size_bytes {
            return Err(Error::Size);
        }
        progress(UpdateState::Verifying {
            version: m.version.clone(),
        })?;
        crate::verify::verify_sha256(&m.sha256, hasher.finalize().into())?;
        file.sync_all()?;
        file.rewind()?;
        Ok(())
    };
    if let Err(err) = verify() {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(err);
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redirects_have_separate_exact_https_boundaries() {
        let cfg = UpdateConfig {
            repo_owner: "owner".into(),
            repo_name: "project".into(),
            ..Default::default()
        };
        assert!(allowed_redirect(
            "https://release-assets.githubusercontent.com/github-production-release-asset/a?sig=b",
            &cfg
        ));
        assert!(allowed_redirect(
            "https://github.com/owner/project/releases/download/v1/manifest.json",
            &cfg
        ));
        for bad in [
            "https://github.com/other/project/releases/download/v1/file",
            "http://github.com/owner/project/releases/download/v1/asset",
            "https://objects.githubusercontent.com.evil.example/file",
            "https://objects.githubusercontent.com@evil.example/file",
            "https://localhost/",
            "file:///x",
        ] {
            assert!(!allowed_redirect(bad, &cfg));
        }
    }
    #[test]
    fn hash_size_and_cancellation_fail_without_leaving_an_archive() {
        let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        fs::create_dir(dir.path().join(".update_staging")).unwrap();
        let mut m = UpdateManifest {
            sha256: "0".repeat(64),
            size_bytes: 3,
            ..Default::default()
        };
        let path = dir.path().join(".update_staging/update.zip");
        for input in [&b"abc"[..], b"ab", b"abcd"] {
            let error = stream_asset(input, dir.path(), &m, &mut |_| Ok(())).unwrap_err();
            assert!(matches!(error, Error::Size | Error::Hash));
            assert!(!path.exists());
        }
        m.sha256 = format!("{:x}", Sha256::digest(b"abc"));
        assert!(matches!(
            stream_asset(&b"abc"[..], dir.path(), &m, &mut |_| Err(Error::Cancelled)),
            Err(Error::Cancelled)
        ));
        assert!(!path.exists());
        let mut f = stream_asset(&b"abc"[..], dir.path(), &m, &mut |_| Ok(())).unwrap();
        let mut content = Vec::new();
        f.read_to_end(&mut content).unwrap();
        assert_eq!(content, b"abc");
    }
}
