//! Registry archives use the same immutable staging and setup flow as Git plugins.
use super::*;
use sha2::{Digest, Sha256};
use sloppy_protocol::catalogue::{ArchiveFormat, PackageSource};
use std::{
    collections::BTreeSet,
    future::Future,
    io::{Cursor, Read, Write},
    path::Component,
    time::Duration,
};

const COMPRESSED_LIMIT: usize = 64 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 256 * 1024 * 1024;

impl Manager {
    pub(super) async fn network<T>(
        &self,
        id: Uuid,
        future: impl Future<Output = Result<T, reqwest::Error>>,
    ) -> Result<T, String> {
        self.check(id)?;
        tokio::pin!(future);
        loop {
            tokio::select! {
                result = &mut future => return result.map_err(|e| format!("Package download failed: {e}")),
                _ = tokio::time::sleep(Duration::from_millis(50)) => self.check(id)?,
            }
        }
    }
    async fn fetch_archive(
        &self,
        id: Uuid,
        client: &reqwest::Client,
        url: &str,
    ) -> Result<Vec<u8>, String> {
        let mut response = self
            .network(id, client.get(url).send())
            .await?
            .error_for_status()
            .map_err(|e| format!("Could not download {url}: {e}"))?;
        if response
            .content_length()
            .is_some_and(|n| n > COMPRESSED_LIMIT as u64)
        {
            return Err("Plugin archive exceeds the 64 MB download limit".into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = self.network(id, response.chunk()).await? {
            if bytes.len() + chunk.len() > COMPRESSED_LIMIT {
                return Err("Plugin archive exceeds the 64 MB download limit".into());
            }
            bytes.extend_from_slice(&chunk);
            self.update(id, |j| {
                j.phase = format!("Downloading plugin · {} KB…", bytes.len() / 1024)
            });
        }
        self.check(id)?;
        Ok(bytes)
    }
    pub(super) fn prepare_archive(
        &self,
        id: Uuid,
        source: &PackageSource,
        destination: &Path,
    ) -> Result<(), String> {
        source.validate()?;
        let (url, digest, format) = source.archive();
        self.update(id, |j| {
            j.phase = format!("Downloading {} from {url}…", source.label());
            j.detail
                .push_str(&format!("Downloading {} from {url}\n", source.label()));
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let bytes = runtime.block_on(async {
            // Sloppy's session TLS uses explicit providers; reqwest needs a process default.
            let _ = rustls::crypto::ring::default_provider().install_default();
            let client = reqwest::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::limited(5))
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(180))
                .user_agent("Sloppy plugin installer")
                .build()
                .map_err(|e| e.to_string())?;
            self.fetch_archive(id, &client, url).await
        })?;
        self.unpack_archive(id, &bytes, digest, format, destination)
    }
    pub(super) fn unpack_archive(
        &self,
        id: Uuid,
        bytes: &[u8],
        digest: &str,
        format: ArchiveFormat,
        destination: &Path,
    ) -> Result<(), String> {
        self.check(id)?;
        if Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            != digest
        {
            return Err("The downloaded plugin archive does not match its catalogue SHA-256. Refresh the catalogue and try again.".into());
        }
        self.update(id, |j| {
            j.phase = "Verifying and unpacking the plugin…".into()
        });
        fs::create_dir_all(destination).map_err(|e| e.to_string())?;
        let mut seen = BTreeSet::new();
        let mut total = 0;
        match format {
            ArchiveFormat::TarGz => {
                let reader = flate2::read::GzDecoder::new(Cursor::new(bytes))
                    .take(EXPANDED_LIMIT + 16 * 1024 * 1024);
                let mut archive = tar::Archive::new(reader);
                for entry in archive.entries().map_err(|e| e.to_string())? {
                    self.check(id)?;
                    let mut entry = entry.map_err(|e| e.to_string())?;
                    let path = entry.path().map_err(|e| e.to_string())?.into_owned();
                    let kind = entry.header().entry_type();
                    if !kind.is_file() && !kind.is_dir() {
                        return Err("Plugin archives must contain only regular files and directories, without links".into());
                    }
                    let mode = entry.header().mode().map_err(|e| e.to_string())?;
                    self.archive_entry(
                        id,
                        destination,
                        &path,
                        kind.is_dir(),
                        mode,
                        &mut entry,
                        &mut seen,
                        &mut total,
                    )?;
                }
            }
            ArchiveFormat::Zip => {
                let mut archive =
                    zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
                for index in 0..archive.len() {
                    self.check(id)?;
                    let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
                    let mode = entry.unix_mode().unwrap_or(0o600);
                    if !matches!(mode & 0o170000, 0 | 0o100000 | 0o040000) {
                        return Err(
                            "Plugin archives must not contain links or special files".into()
                        );
                    }
                    let path = PathBuf::from(entry.name().map_err(|e| e.to_string())?.as_ref());
                    let directory = entry.is_dir();
                    self.archive_entry(
                        id,
                        destination,
                        &path,
                        directory,
                        mode,
                        &mut entry,
                        &mut seen,
                        &mut total,
                    )?;
                }
            }
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn archive_entry(
        &self,
        id: Uuid,
        root: &Path,
        path: &Path,
        directory: bool,
        mode: u32,
        reader: &mut impl Read,
        seen: &mut BTreeSet<String>,
        total: &mut u64,
    ) -> Result<(), String> {
        self.check(id)?;
        let text = path.to_str().ok_or("Archive filenames must use UTF-8")?;
        if text.len() > 512
            || text.contains(['\\', ':'])
            || text.chars().any(char::is_control)
            || path
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err("Unsafe path in plugin archive".into());
        }
        let normalized = path
            .components()
            .filter_map(|c| {
                if let Component::Normal(p) = c {
                    Some(p)
                } else {
                    None
                }
            })
            .collect::<PathBuf>();
        if normalized.as_os_str().is_empty() {
            if directory {
                return Ok(());
            }
            return Err("Empty file path in plugin archive".into());
        }
        if seen.len() >= 20000 || !seen.insert(normalized.to_string_lossy().to_lowercase()) {
            return Err("Plugin archive has duplicate paths or too many files".into());
        }
        let destination = root.join(normalized);
        if directory {
            fs::create_dir_all(destination).map_err(|e| e.to_string())?;
            return Ok(());
        }
        fs::create_dir_all(destination.parent().ok_or("Archive file parent missing")?)
            .map_err(|e| e.to_string())?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)
            .map_err(|e| e.to_string())?;
        let mut buffer = [0; 65536];
        loop {
            self.check(id)?;
            let count = reader.read(&mut buffer).map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            *total += count as u64;
            if *total > EXPANDED_LIMIT {
                return Err("Plugin archive expands beyond the 256 MB limit".into());
            }
            output
                .write_all(&buffer[..count])
                .map_err(|e| e.to_string())?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                destination,
                fs::Permissions::from_mode(0o600 | (mode & 0o111)),
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
