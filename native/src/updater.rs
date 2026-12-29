use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const RELEASES_URL: &str = "https://github.com/qinyin233/rupora/releases";
const RELEASES_API: &str = "https://api.github.com/repos/qinyin233/rupora/releases?per_page=20";
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_RELEASES_API_BYTES: u64 = 2 * 1024 * 1024;
const MAX_UPDATE_ARTIFACTS: usize = 16;
const MAX_UPDATE_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateArtifact {
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatePayload {
    pub schema: u32,
    pub version: String,
    pub target: String,
    pub artifacts: Vec<UpdateArtifact>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedUpdateManifest {
    pub payload: UpdatePayload,
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: Version,
    pub page_url: String,
    pub notes: String,
    pub target: String,
    pub artifacts: Vec<UpdateArtifact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    Current { latest: Version },
    Available(UpdateInfo),
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

impl GitHubRelease {
    fn follows_channel(&self, current: &Version, version: &Version) -> bool {
        !current.pre.is_empty() || (!self.prerelease && version.pre.is_empty())
    }

    fn manifest_url(&self, target: &str, version: &Version) -> Result<String, String> {
        let name = manifest_asset_name(target);
        if !self.assets.iter().any(|asset| asset.name == name) {
            return Err(format!("release does not contain {name}"));
        }
        // Both links come from our repository and parsed tag. The API supplies
        // the inventory, never a URL to open in a browser or fetch directly.
        Ok(format!("{RELEASES_URL}/download/v{version}/{name}"))
    }
}

fn latest_release(
    current: &Version,
    releases: Vec<GitHubRelease>,
) -> Result<(Version, GitHubRelease), String> {
    releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let version = Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
            release
                .follows_channel(current, &version)
                .then_some((version, release))
        })
        .max_by(|(left, _), (right, _)| left.cmp_precedence(right))
        .ok_or_else(|| "no compatible releases were found".to_owned())
}

pub fn current_target() -> &'static str {
    env!("RUPORA_BUILD_TARGET")
}

pub fn manifest_asset_name(target: &str) -> String {
    format!("rupora-update-{target}.json")
}

pub fn sign_manifest(
    payload: UpdatePayload,
    signing_key: &[u8; 32],
) -> Result<SignedUpdateManifest, String> {
    validate_payload(&payload)?;
    let message = serde_json::to_vec(&payload)
        .map_err(|error| format!("cannot serialize update payload: {error}"))?;
    let signature = SigningKey::from_bytes(signing_key).sign(&message);
    Ok(SignedUpdateManifest {
        payload,
        signature: BASE64.encode(signature.to_bytes()),
    })
}

pub fn verify_manifest(
    manifest_json: &str,
    public_key: &[u8; 32],
    expected_target: &str,
    expected_version: &Version,
) -> Result<UpdatePayload, String> {
    if manifest_json.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("update manifest exceeds the size limit".to_owned());
    }
    let manifest: SignedUpdateManifest = serde_json::from_str(manifest_json)
        .map_err(|error| format!("invalid signed update manifest: {error}"))?;
    let key = VerifyingKey::from_bytes(public_key)
        .map_err(|error| format!("invalid update verification key: {error}"))?;
    if key.is_weak() {
        return Err("weak update verification key is not allowed".to_owned());
    }
    let signature_bytes = BASE64
        .decode(manifest.signature.as_bytes())
        .map_err(|error| format!("invalid update signature encoding: {error}"))?;
    let signature = Signature::from_slice(&signature_bytes)
        .map_err(|error| format!("invalid update signature: {error}"))?;
    let message = serde_json::to_vec(&manifest.payload)
        .map_err(|error| format!("cannot serialize update payload: {error}"))?;
    key.verify_strict(&message, &signature)
        .map_err(|_| "update manifest signature verification failed".to_owned())?;

    // Interpret release-controlled fields only after authenticating the exact payload.
    validate_payload(&manifest.payload)?;
    if manifest.payload.target != expected_target {
        return Err(format!(
            "update target mismatch: expected {expected_target}, got {}",
            manifest.payload.target
        ));
    }
    let version = parse_version(&manifest.payload.version)?;
    if version != *expected_version {
        return Err(format!(
            "update version mismatch: expected {expected_version}, got {version}"
        ));
    }
    Ok(manifest.payload)
}

pub fn verify_artifact(bytes: &[u8], artifact: &UpdateArtifact) -> Result<(), String> {
    if bytes.len() as u64 != artifact.size {
        return Err(format!(
            "artifact length mismatch: expected {}, got {}",
            artifact.size,
            bytes.len()
        ));
    }
    let actual = format!("{:x}", Sha256::digest(bytes));
    if actual != artifact.sha256 {
        return Err(format!(
            "artifact checksum mismatch: expected {}, got {actual}",
            artifact.sha256
        ));
    }
    Ok(())
}

pub fn decode_signing_key(value: &str) -> Result<[u8; 32], String> {
    decode_key(value, "signing")
}

pub fn decode_verifying_key(value: &str) -> Result<[u8; 32], String> {
    decode_key(value, "verification")
}

pub fn derive_verifying_key(signing_key: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(signing_key)
        .verifying_key()
        .to_bytes()
}

/// Keep the retry deadline separate from localized messages. The UI may
/// receive a worker result much later, e.g. after restoring a hidden window.
#[derive(Debug)]
pub(crate) enum CheckError {
    Failed(String),
    RateLimited(Instant),
}

impl From<String> for CheckError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl CheckError {
    pub(crate) fn message(self) -> String {
        match self {
            Self::Failed(error) => error,
            Self::RateLimited(until) => {
                rate_limit_message(until.saturating_duration_since(Instant::now()))
            }
        }
    }
}

pub(crate) const LIMIT_HINT: &str =
    "GitHub 请求次数已达上限，仍可打开「帮助 → 所有版本与校验信息」";

pub(crate) fn retry_minutes(wait: Duration) -> u64 {
    wait.as_millis().div_ceil(60_000).max(1) as u64
}

pub(crate) fn rate_limit_message(wait: Duration) -> String {
    let when = if wait.is_zero() {
        "可重新检查".to_owned()
    } else {
        format!("约 {} 分钟后重试", retry_minutes(wait))
    };
    format!("GitHub 请求次数已达上限，{when}。也可打开「帮助 → 所有版本与校验信息」。")
}

fn retry_delay(status: u16, headers: &ureq::http::HeaderMap, now: u64) -> Option<Duration> {
    let header = |name: &str| headers.get(name)?.to_str().ok()?.parse::<u64>().ok();
    let exhausted = header("x-ratelimit-remaining") == Some(0);
    let retry = header("retry-after");
    if status == 429 || (status == 403 && (exhausted || retry.is_some())) {
        // A reset on its own is also sent on successful requests. It only
        // governs retries when the primary quota is exhausted.
        let reset = header("x-ratelimit-reset")
            .filter(|_| exhausted)
            .and_then(|utc| utc.checked_sub(now));
        let seconds = [retry, reset]
            .into_iter()
            .flatten()
            .filter(|s| (1..=86_400).contains(s))
            .max()
            .unwrap_or(60);
        return Some(Duration::from_secs(seconds));
    }
    None
}

fn http_failure(status: u16, headers: &ureq::http::HeaderMap, now: u64, what: &str) -> CheckError {
    match retry_delay(status, headers, now) {
        Some(wait) => CheckError::RateLimited(Instant::now() + wait),
        None => CheckError::Failed(format!("无法获取{what}（HTTP {status}）")),
    }
}

fn fetch_json(
    agent: &ureq::Agent,
    url: &str,
    limit: u64,
    what: &str,
) -> Result<String, CheckError> {
    let mut request = agent
        .get(url)
        .header("User-Agent", concat!("RUPORA/", env!("CARGO_PKG_VERSION")));
    if url == RELEASES_API {
        request = request.header("Accept", "application/vnd.github+json");
    }
    let mut response = request.call().map_err(|error| match error {
        ureq::Error::Timeout(_) => format!("获取{what}超时，请稍后重试"),
        _ => format!("无法获取{what}，请检查网络连接（{error}）"),
    })?;
    if !response.status().is_success() {
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs();
        return Err(http_failure(
            response.status().as_u16(),
            response.headers(),
            now,
            what,
        ));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(limit + 1)
        .read_to_string()
        .map_err(|error| format!("无法读取{what}（{error}）"))?;
    if body.len() as u64 > limit {
        return Err(format!("{what}超过大小限制").into());
    }
    Ok(body)
}

pub fn check_for_update(current_version: &str) -> Result<UpdateStatus, String> {
    check_with_retry(current_version).map_err(CheckError::message)
}

pub(crate) fn check_with_retry(current_version: &str) -> Result<UpdateStatus, CheckError> {
    let current = parse_version(current_version)?;
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(12)))
        .build();
    let agent: ureq::Agent = config.into();
    let releases_json = fetch_json(&agent, RELEASES_API, MAX_RELEASES_API_BYTES, "版本列表")?;
    let releases: Vec<GitHubRelease> = serde_json::from_str(&releases_json)
        .map_err(|error| format!("invalid update response: {error}"))?;
    let (latest, release) = latest_release(&current, releases)?;
    if !latest.cmp_precedence(&current).is_gt() {
        return Ok(UpdateStatus::Current { latest });
    }

    let public_key = option_env!("RUPORA_UPDATE_PUBLIC_KEY")
        .ok_or_else(|| "update verification key is not configured in this build".to_owned())
        .and_then(decode_verifying_key)?;
    let target = current_target();
    let manifest_url = release.manifest_url(target, &latest)?;
    let manifest_json = fetch_json(&agent, &manifest_url, MAX_MANIFEST_BYTES, "更新清单")?;
    let payload = verify_manifest(&manifest_json, &public_key, target, &latest)?;
    status_from_release(&current, release, Some(payload)).map_err(Into::into)
}

fn status_from_release(
    current: &Version,
    release: GitHubRelease,
    verified_payload: Option<UpdatePayload>,
) -> Result<UpdateStatus, String> {
    if release.draft {
        return Err("latest release is still a draft".to_owned());
    }
    let latest = parse_version(&release.tag_name)?;
    if latest.cmp_precedence(current).is_gt() && release.follows_channel(current, &latest) {
        let payload = verified_payload
            .ok_or_else(|| "new release has no verified update manifest".to_owned())?;
        Ok(UpdateStatus::Available(UpdateInfo {
            page_url: format!("{RELEASES_URL}/tag/v{latest}"),
            version: latest,
            notes: release
                .body
                .unwrap_or_default()
                .chars()
                .take(4_000)
                .collect(),
            target: payload.target,
            artifacts: payload.artifacts,
        }))
    } else {
        Ok(UpdateStatus::Current { latest })
    }
}

fn validate_payload(payload: &UpdatePayload) -> Result<(), String> {
    if payload.schema != 1 {
        return Err(format!(
            "unsupported update manifest schema {}",
            payload.schema
        ));
    }
    parse_version(&payload.version)?;
    if payload.target.is_empty()
        || payload.target.len() > 128
        || !payload
            .target
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        || payload.artifacts.is_empty()
        || payload.artifacts.len() > MAX_UPDATE_ARTIFACTS
    {
        return Err("update manifest has invalid target or artifact count".to_owned());
    }
    let mut previous_name = None;
    for artifact in &payload.artifacts {
        if !is_safe_artifact_name(&artifact.name)
            || !artifact.url.starts_with("https://")
            || artifact.url.len() > 2_048
            || artifact.sha256.len() != 64
            || !artifact.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            || artifact
                .sha256
                .bytes()
                .any(|byte| byte.is_ascii_uppercase())
            || artifact.size == 0
            || artifact.size > MAX_UPDATE_ARTIFACT_BYTES
        {
            return Err(format!("invalid update artifact {}", artifact.name));
        }
        if previous_name.is_some_and(|previous| previous >= artifact.name.as_str()) {
            return Err("update artifacts must be sorted by unique name".to_owned());
        }
        previous_name = Some(artifact.name.as_str());
    }
    Ok(())
}

fn is_safe_artifact_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 200
        && !name.ends_with(['.', ' '])
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn decode_key(value: &str, kind: &str) -> Result<[u8; 32], String> {
    let decoded = BASE64
        .decode(value.trim().as_bytes())
        .map_err(|error| format!("invalid update {kind} key encoding: {error}"))?;
    decoded
        .try_into()
        .map_err(|_| format!("update {kind} key must contain exactly 32 bytes"))
}

fn parse_version(value: &str) -> Result<Version, String> {
    Version::parse(value.trim().trim_start_matches(['v', 'V']))
        .map_err(|error| format!("invalid release version {value:?}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, prerelease: bool) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag.to_owned(),
            body: Some("release notes".to_owned()),
            draft: false,
            prerelease,
            assets: Vec::new(),
        }
    }

    fn signed_payload(version: &str) -> (UpdatePayload, [u8; 32]) {
        let signing_key = [7u8; 32];
        let bytes = b"native package";
        let artifact = UpdateArtifact {
            name: "rupora-test.zip".to_owned(),
            url: "https://example.test/rupora-test.zip".to_owned(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
            size: bytes.len() as u64,
        };
        (
            UpdatePayload {
                schema: 1,
                version: version.to_owned(),
                target: "test-target".to_owned(),
                artifacts: vec![artifact],
            },
            signing_key,
        )
    }

    fn verified_payload(version: &str) -> UpdatePayload {
        signed_payload(version).0
    }

    #[test]
    fn verifies_a_signed_manifest_and_artifact() {
        let (payload, secret) = signed_payload("2.1.0");
        // Pin the wire format used by the v2 signer. A round trip with
        // the same library on both sides would miss incompatible changes.
        let public = decode_verifying_key("6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=").unwrap();
        assert_eq!(derive_verifying_key(&secret), public);
        let manifest = sign_manifest(payload.clone(), &secret).unwrap();
        assert_eq!(
            manifest.signature,
            "kIMs/3pEAFDNLyv5WbXac+MJaYQDgrR41Zw5TWyFO0cLO4dcP46KYBQ8+0FmJjv8/PzFgtFVz9V0Ix7L4Yl6AQ=="
        );
        let json = serde_json::to_string(&manifest).unwrap();

        let verified = verify_manifest(
            &json,
            &public,
            "test-target",
            &Version::parse("2.1.0").unwrap(),
        )
        .unwrap();
        assert_eq!(verified, payload);
        verify_artifact(b"native package", &verified.artifacts[0]).unwrap();
    }

    #[test]
    fn rejects_manifest_tampering_wrong_targets_and_bad_artifacts() {
        let (payload, secret) = signed_payload("2.1.0");
        let public = SigningKey::from_bytes(&secret).verifying_key().to_bytes();
        let manifest = sign_manifest(payload, &secret).unwrap();
        let mut value = serde_json::to_value(manifest).unwrap();
        value["payload"]["artifacts"][0]["size"] = 1.into();
        let tampered = serde_json::to_string(&value).unwrap();

        assert!(
            verify_manifest(
                &tampered,
                &public,
                "test-target",
                &Version::parse("2.1.0").unwrap()
            )
            .unwrap_err()
            .contains("signature")
        );

        let (payload, secret) = signed_payload("2.1.0");
        let manifest = sign_manifest(payload, &secret).unwrap();
        let json = serde_json::to_string(&manifest).unwrap();
        assert!(
            verify_manifest(
                &json,
                &public,
                "another-target",
                &Version::parse("2.1.0").unwrap()
            )
            .unwrap_err()
            .contains("target mismatch")
        );
        assert!(verify_artifact(b"changed", &manifest.payload.artifacts[0]).is_err());
    }

    #[test]
    fn rejects_weak_update_verification_keys() {
        let (payload, secret) = signed_payload("2.1.0");
        let manifest = sign_manifest(payload, &secret).unwrap();
        let json = serde_json::to_string(&manifest).unwrap();
        let mut weak_key = [0u8; 32];
        weak_key[0] = 1;

        let error = verify_manifest(
            &json,
            &weak_key,
            "test-target",
            &Version::parse("2.1.0").unwrap(),
        )
        .unwrap_err();
        assert!(error.contains("weak"));
    }

    #[test]
    fn rejects_unsafe_or_unbounded_update_artifacts() {
        for name in ["..", ".", "../escape.exe", "trailing.", "line\nbreak"] {
            let (mut payload, secret) = signed_payload("2.1.0");
            payload.artifacts[0].name = name.to_owned();
            assert!(
                sign_manifest(payload, &secret).is_err(),
                "accepted {name:?}"
            );
        }

        let (mut payload, secret) = signed_payload("2.1.0");
        payload.artifacts[0].size = MAX_UPDATE_ARTIFACT_BYTES + 1;
        assert!(sign_manifest(payload, &secret).is_err());
    }

    #[test]
    fn recognizes_a_new_stable_release_with_verified_metadata() {
        let status = status_from_release(
            &Version::parse("2.0.0").unwrap(),
            release("v2.1.0", false),
            Some(verified_payload("2.1.0")),
        )
        .unwrap();

        assert!(matches!(status, UpdateStatus::Available(_)));
    }

    #[test]
    fn refuses_to_offer_an_unsigned_new_release() {
        let error = status_from_release(
            &Version::parse("2.0.0").unwrap(),
            release("v2.1.0", false),
            None,
        )
        .unwrap_err();
        assert!(error.contains("verified update manifest"));
    }

    #[test]
    fn newest_compatible_release_skips_drafts_and_inconsistent_channels() {
        let choices = || {
            let mut draft = release("v3.0.0", false);
            draft.draft = true;
            vec![
                draft,
                release("v2.2.0-alpha.1", false),
                release("v2.0.1", false),
                release("v2.1.0", true),
                release("misc", false),
                release("v1.1.0", false),
            ]
        };
        let (stable, _) = latest_release(&Version::new(2, 0, 0), choices()).unwrap();
        assert_eq!(stable, Version::new(2, 0, 1));
        let alpha = Version::parse("2.0.0-alpha.4").unwrap();
        let (preview, _) = latest_release(&alpha, choices()).unwrap();
        assert_eq!(preview.to_string(), "2.2.0-alpha.1");
    }

    #[test]
    fn release_links_use_the_repository_and_exact_manifest_target() {
        let current = Version::new(2, 0, 0);
        let releases = serde_json::from_str(
            r#"[{
            "tag_name": "v2.1.0", "html_url": "https://example.test/",
            "assets": [{
                "name": "rupora-update-test-target.json",
                "browser_download_url": "https://example.test/update.json"
            }]
        }]"#,
        )
        .unwrap();
        let (latest, release) = latest_release(&current, releases).unwrap();
        assert_eq!(
            release.manifest_url("test-target", &latest).unwrap(),
            format!("{RELEASES_URL}/download/v2.1.0/rupora-update-test-target.json")
        );
        assert!(release.manifest_url("another-target", &latest).is_err());
        let UpdateStatus::Available(update) =
            status_from_release(&current, release, Some(verified_payload("2.1.0"))).unwrap()
        else {
            panic!("expected an update");
        };
        assert_eq!(update.page_url, format!("{RELEASES_URL}/tag/v2.1.0"));
    }

    #[test]
    fn github_rate_limits_respect_both_limits_and_ignore_unrelated_headers() {
        let mut headers = ureq::http::HeaderMap::new();
        let delay = |seconds| Some(Duration::from_secs(seconds));
        headers.insert("X-RateLimit-Reset", "1397".parse().unwrap());
        assert_eq!(retry_delay(403, &headers, 1000), None);
        assert_eq!(retry_delay(429, &headers, 1000), delay(60));
        headers.insert("X-RateLimit-Remaining", "0".parse().unwrap());
        assert_eq!(retry_delay(403, &headers, 1000), delay(397));
        let error = http_failure(403, &headers, 1000, "版本列表").message();
        assert!(error.contains("7 分钟后重试") && error.contains("所有版本与校验信息"));
        headers.insert("Retry-After", "60".parse().unwrap());
        assert_eq!(retry_delay(429, &headers, 1000), delay(397));
        assert_eq!(retry_delay(429, &headers, 1380), delay(60));
        headers.insert("X-RateLimit-Remaining", "10".parse().unwrap());
        assert_eq!(retry_delay(403, &headers, 1000), delay(60));
        assert_eq!(retry_delay(503, &headers, 1000), None);
        assert_eq!(retry_delay(200, &headers, 1000), None);
    }

    #[test]
    fn rate_limits_have_a_bounded_fallback_and_round_up_to_the_next_minute() {
        let mut headers = ureq::http::HeaderMap::new();
        headers.insert("X-RateLimit-Remaining", "0".parse().unwrap());
        headers.insert("X-RateLimit-Reset", "1397".parse().unwrap());
        for bad in ["invalid", "0", "86401", "18446744073709551615"] {
            headers.insert("Retry-After", bad.parse().unwrap());
            assert_eq!(
                retry_delay(403, &headers, 1500),
                Some(Duration::from_secs(60))
            );
            assert_eq!(
                retry_delay(429, &headers, 0),
                Some(Duration::from_secs(1397))
            );
        }
        assert_eq!(retry_minutes(Duration::from_secs(60)), 1);
        assert_eq!(retry_minutes(Duration::from_millis(60_001)), 2);
        assert_eq!(retry_minutes(Duration::from_millis(1)), 1);
        assert!(rate_limit_message(Duration::ZERO).contains("可重新检查"));
    }

    #[test]
    fn ordinary_http_failures_do_not_claim_a_rate_limit() {
        let headers = ureq::http::HeaderMap::new();
        for code in [403, 404, 503] {
            assert_eq!(
                http_failure(code, &headers, 0, "更新清单").message(),
                format!("无法获取更新清单（HTTP {code}）")
            );
        }
        assert!(
            http_failure(429, &headers, 0, "版本列表")
                .message()
                .contains("1 分钟后重试")
        );
    }

    #[test]
    fn stable_channel_uses_semver_even_when_the_release_flag_is_wrong() {
        let current = Version::new(2, 0, 0);
        let beta = release("v2.1.0-beta.1", false);
        let status = status_from_release(&current, beta, None).unwrap();
        assert!(matches!(status, UpdateStatus::Current { .. }));
    }

    #[test]
    fn build_metadata_alone_is_not_a_new_release() {
        let current = Version::new(2, 0, 0);
        let status = status_from_release(&current, release("v2.0.0+build2", false), None).unwrap();
        assert!(matches!(status, UpdateStatus::Current { .. }));
    }

    #[test]
    fn does_not_offer_prereleases_to_stable_users() {
        let status = status_from_release(
            &Version::parse("2.0.0").unwrap(),
            release("v2.1.0-beta.1", true),
            None,
        )
        .unwrap();

        assert_eq!(
            status,
            UpdateStatus::Current {
                latest: Version::parse("2.1.0-beta.1").unwrap()
            }
        );
    }

    #[test]
    fn allows_prerelease_users_to_follow_the_prerelease_channel() {
        let status = status_from_release(
            &Version::parse("2.0.0-alpha.1").unwrap(),
            release("v2.0.0-beta.1", true),
            Some(verified_payload("2.0.0-beta.1")),
        )
        .unwrap();

        assert!(matches!(status, UpdateStatus::Available(_)));
    }

    #[test]
    fn accepts_release_metadata_without_notes() {
        let mut release = release("v2.1.0", false);
        release.body = None;

        let status = status_from_release(
            &Version::parse("2.0.0").unwrap(),
            release,
            Some(verified_payload("2.1.0")),
        )
        .unwrap();

        let UpdateStatus::Available(update) = status else {
            panic!("expected an update");
        };
        assert!(update.notes.is_empty());
    }
}
