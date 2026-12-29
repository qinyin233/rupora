//! Offline verification of the six signed manifests and their installers.
//! The trusted public key must come from outside the download directory.
use std::{collections::BTreeSet, env, fs, io::Read as _, path::Path};

use rupora::updater::{self, RELEASES_URL, manifest_asset_name};
use semver::Version;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let [tag, directory]: [std::ffi::OsString; 2] = env::args_os()
        .skip(1)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| "usage: verify_release_packages <vVERSION> <download-directory>")?;
    let tag = tag.to_str().ok_or("invalid tag")?;
    let version = Version::parse(tag.strip_prefix('v').ok_or("expected a v-prefixed tag")?)?;
    let key = env::var("RUPORA_UPDATE_PUBLIC_KEY")
        .map_err(|_| "RUPORA_UPDATE_PUBLIC_KEY is not configured")?;
    verify(
        Path::new(&directory),
        &version,
        &updater::decode_verifying_key(&key)?,
    )?;
    println!("{tag}: verified 6 signed update manifests and 8 installers");
    Ok(())
}

// Derive paths from the release contract, never from the JSON being checked.
fn packages(version: &Version) -> impl Iterator<Item = (String, Vec<String>)> {
    [
        ("x86_64", "x64", "x64", "amd64"),
        ("aarch64", "arm64", "aarch64", "arm64"),
    ]
    .into_iter()
    .flat_map(move |(arch, win, mac, deb)| {
        [
            (
                format!("{arch}-pc-windows-msvc"),
                vec![format!("rupora_{version}_{win}-setup-windows-{arch}.exe")],
            ),
            (
                format!("{arch}-apple-darwin"),
                vec![format!("RUPORA_{version}_{mac}-macos-{arch}.dmg")],
            ),
            (
                format!("{arch}-unknown-linux-gnu"),
                vec![
                    format!("rupora_{version}_{deb}-linux-{arch}.deb"),
                    format!("rupora_{version}_{arch}-linux-{arch}.AppImage"),
                ],
            ),
        ]
    })
}

fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let failure = |error| format!("{}: {error}", path.display());
    let metadata = path.symlink_metadata().map_err(failure)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(format!(
            "expected a regular file of at most {limit} bytes: {}",
            path.display()
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    fs::File::open(path)
        .map_err(failure)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(failure)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(format!("file changed while reading: {}", path.display()));
    }
    Ok(bytes)
}

fn verify(root: &Path, version: &Version, key: &[u8; 32]) -> Result<(), String> {
    let mut expected = BTreeSet::new();
    for (target, names) in packages(version) {
        let file = manifest_asset_name(&target);
        let json = read_file(&root.join(&file), 256 * 1024)?;
        let payload = updater::verify_manifest(
            std::str::from_utf8(&json).map_err(|error| format!("{file}: {error}"))?,
            key,
            &target,
            version,
        )
        .map_err(|error| format!("{file}: {error}"))?;
        if payload.artifacts.len() != names.len() {
            return Err(format!("unexpected installer count in {file}"));
        }
        for name in names {
            let url = format!("{RELEASES_URL}/download/v{version}/{name}");
            let item = payload
                .artifacts
                .iter()
                .find(|item| item.name == name && item.url == url)
                .ok_or_else(|| format!("missing or misdirected installer in {file}: {name}"))?;
            let bytes = read_file(&root.join(&name), item.size)?;
            updater::verify_artifact(&bytes, item).map_err(|error| format!("{name}: {error}"))?;
            expected.insert(name);
        }
        expected.insert(file);
    }
    for entry in fs::read_dir(root).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "non-UTF-8 file name")?;
        let lower = name.to_ascii_lowercase();
        if (lower.starts_with("rupora-update-")
            || [".exe", ".msi", ".dmg", ".deb", ".appimage"]
                .iter()
                .any(|ext| lower.ends_with(ext)))
            && !expected.contains(&name)
        {
            return Err(format!("unverified release file: {name}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rupora::updater::{UpdateArtifact, UpdatePayload, derive_verifying_key, sign_manifest};
    use sha2::{Digest as _, Sha256};

    fn fixture(change: impl Fn(&mut UpdateArtifact)) -> (tempfile::TempDir, Version, [u8; 32]) {
        let root = tempfile::tempdir().unwrap();
        let version = Version::parse("2.1.0-rc.2").unwrap();
        let secret = [42; 32];
        for (target, mut names) in packages(&version) {
            names.sort();
            let artifacts = names
                .into_iter()
                .map(|name| {
                    let bytes = name.as_bytes();
                    fs::write(root.path().join(&name), bytes).unwrap();
                    let mut item = UpdateArtifact {
                        url: format!("{RELEASES_URL}/download/v{version}/{name}"),
                        sha256: format!("{:x}", Sha256::digest(bytes)),
                        size: bytes.len() as u64,
                        name,
                    };
                    change(&mut item);
                    item
                })
                .collect();
            let file = root.path().join(manifest_asset_name(&target));
            let signed = sign_manifest(
                UpdatePayload {
                    schema: 1,
                    version: version.to_string(),
                    target,
                    artifacts,
                },
                &secret,
            )
            .unwrap();
            fs::write(file, serde_json::to_vec(&signed).unwrap()).unwrap();
        }
        (root, version, derive_verifying_key(&secret))
    }

    #[test]
    fn verifies_every_target_and_detects_a_same_size_package_change() {
        let (root, version, key) = fixture(|_| {});
        let root = root.path();
        fs::write(root.join("rupora-linux-aarch64.cdx.json"), "{}").unwrap();
        verify(root, &version, &key).unwrap();
        assert!(verify(root, &Version::new(2, 1, 0), &key).is_err());
        assert!(verify(root, &version, &derive_verifying_key(&[9; 32])).is_err());
        let name = "rupora_2.1.0-rc.2_aarch64-linux-aarch64.AppImage";
        fs::write(root.join(name), vec![0; name.len()]).unwrap();
        assert!(
            verify(root, &version, &key)
                .unwrap_err()
                .contains("checksum")
        );
    }

    #[test]
    fn rejects_unlisted_installers_and_missing_manifests() {
        let (root, version, key) = fixture(|_| {});
        let root = root.path();
        let extra = root.join("leftover.EXE");
        fs::write(&extra, b"old").unwrap();
        assert!(
            verify(root, &version, &key)
                .unwrap_err()
                .contains("leftover.EXE")
        );
        fs::remove_file(extra).unwrap();
        fs::remove_file(root.join("rupora-update-aarch64-apple-darwin.json")).unwrap();
        assert!(
            verify(root, &version, &key)
                .unwrap_err()
                .contains("aarch64-apple-darwin")
        );
    }

    #[test]
    fn rejects_a_valid_signature_over_the_wrong_download_url() {
        let (root, version, key) = fixture(|item| {
            if item.name.ends_with("windows-x86_64.exe") {
                item.url = "https://example.test/package.exe".to_owned();
            }
        });
        assert!(
            verify(root.path(), &version, &key)
                .unwrap_err()
                .contains("misdirected")
        );
    }
}
