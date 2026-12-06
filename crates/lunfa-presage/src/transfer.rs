//! Link & Sync: asking the phone for message history while linking, waiting for its
//! archive, downloading it and reading it (`research/link-and-sync.md`).
//!
//! Adapted from faro (<https://github.com/harababurel/faro>,
//! `crates/faro-presage/src/link.rs` and `crates/faro-presage/src/transfer.rs` at rev
//! 80662a2, its D164; AGPL-3.0, copyright the faro contributors). The long poll follows
//! Signal Desktop's `getTransferArchive` (`ts/textsecure/WebAPI.preload.ts`, rev c1bd1e3).
//!
//! The steps:
//! 1. The QR code's `sgnl://linkdevice` URL carries `capabilities=backup5`, so the phone
//!    offers to transfer history ([`offer_history`]).
//! 2. If the user accepts, the provisioning message carries a one-time
//!    `ephemeral_backup_key`; presage hands it out as
//!    `RegistrationData::ephemeral_backup_key` and never stores it.
//! 3. The new device long-polls `GET /v1/devices/transfer_archive` until the phone has
//!    uploaded the archive to the transit CDN, or says it won't.
//! 4. It downloads the archive from the CDN and decrypts it with keys made from that
//!    one-time key and the account's ACI (`src/archive.rs`).
//!
//! M0 spike: the archive is only counted ([`ArchiveSummary`]), nothing is imported. Logs
//! carry counts, never content, numbers or keys.

use std::time::Duration;

use futures::AsyncReadExt as _;
use lunfa_core::BackendError;
use presage::libsignal_service::configuration::{Endpoint, ServiceCredentials};
use presage::libsignal_service::prelude::PushService;
use presage::libsignal_service::protocol::Aci;
use presage::libsignal_service::push_service::HttpAuthOverride;
use presage::libsignal_service::utils::TryIntoE164 as _;
use presage::proto::AttachmentPointer;
use presage::proto::attachment_pointer::AttachmentIdentifier;
use reqwest::{Method, StatusCode};
use tokio::time::Instant;
use url::Url;
use zeroize::Zeroizing;

use crate::Registered;
use crate::archive::{self, ArchiveKeys, ArchiveSummary, MAX_ARCHIVE_BYTES};

/// The link capability that makes the phone offer history (Signal Desktop's
/// `LinkedDeviceCapabilities.backup5`).
const CAPABILITY: &str = "backup5";
/// How long to wait for the phone to build and upload the archive. Signal Desktop waits
/// up to an hour; a big account takes minutes.
const UPLOAD_WAIT: Duration = Duration::from_secs(30 * 60);
/// How long the server holds each poll. Below the 65 s read timeout of libsignal-service's
/// HTTP client, so a quiet poll is never cut off.
const POLL_SECS: u64 = 55;
/// Extra time the client gives each poll to answer (Signal Desktop gives 15 s).
const POLL_LEEWAY: Duration = Duration::from_secs(15);
/// A poll answered faster than this waits [`POLL_PAUSE`] before the next one, so a
/// server that does not hold polls is not hammered.
const POLL_FAST: Duration = Duration::from_secs(1);
const POLL_PAUSE: Duration = Duration::from_secs(2);
/// How long the download may take in all.
const DOWNLOAD_WAIT: Duration = Duration::from_secs(30 * 60);
/// Our user agent for these requests (`SPEC.md`, rules toward Signal).
const USER_AGENT: &str = concat!("lunfa/", env!("CARGO_PKG_VERSION"));

/// What came of asking the phone for message history while linking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryTransfer {
    /// The archive arrived, authenticated and decrypted, and these are its counts. M0
    /// imports nothing.
    Read(ArchiveSummary),
    /// The phone sent no history key: the user chose not to transfer history, or the
    /// phone cannot.
    NotOffered,
    /// The phone gave up on the transfer and asked to continue without history.
    ContinueWithoutUpload,
    /// The phone asked this device to link again.
    RelinkRequested,
    /// The phone did not upload the archive within the wait.
    TimedOut,
}

/// What the backend reports once a history transfer ends.
pub type HistoryReport = Result<HistoryTransfer, BackendError>;

/// Adds `backup5` to the provisioning URL's capabilities, keeping any already there.
pub(crate) fn offer_history(url: &Url) -> Url {
    let mut pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    match pairs.iter_mut().find(|(name, _)| name == "capabilities") {
        Some((_, list)) => {
            if !list.split(',').any(|capability| capability == CAPABILITY) {
                if !list.is_empty() {
                    list.push(',');
                }
                list.push_str(CAPABILITY);
            }
        }
        None => pairs.push(("capabilities".to_owned(), CAPABILITY.to_owned())),
    }
    let mut out = url.clone();
    out.query_pairs_mut().clear().extend_pairs(pairs);
    out
}

/// Everything a transfer needs from a freshly linked account; the manager itself stays
/// behind.
pub(crate) struct Pending {
    push: PushService,
    aci: Aci,
    key: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pending(..)")
    }
}

impl Pending {
    /// The transfer the phone offered when linking `manager`, or `None` if it offered
    /// none.
    ///
    /// # Errors
    ///
    /// If the account's credentials cannot be read.
    pub(crate) fn from_linked(manager: &Registered) -> Result<Option<Self>, BackendError> {
        let data = manager.registration_data();
        let Some(key) = data.ephemeral_backup_key() else {
            return Ok(None);
        };
        let key = Zeroizing::new(key);
        // presage keeps the device password crate-private but serialises it with the
        // registration data (its store saves it the same way), so read it from there.
        // A presage patch could expose the credentials instead (research/link-and-sync.md).
        let password = serde_json::to_value(data)
            .ok()
            .and_then(|value| value.get("password")?.as_str().map(str::to_owned))
            .ok_or_else(|| BackendError::new("could not read this device's credentials"))?;
        let phonenumber = (&data.phone_number)
            .try_into_e164()
            .map_err(|_| BackendError::new("the account's phone number is not valid"))?;
        let credentials = ServiceCredentials {
            aci: Some(data.service_ids.aci),
            pni: Some(data.service_ids.pni),
            phonenumber,
            password: Some(password),
            device_id: data.device_id.and_then(|id| id.try_into().ok()),
        };
        let push = PushService::new(data.signal_servers, Some(credentials), USER_AGENT);
        Ok(Some(Self {
            push,
            aci: data.service_ids.aci(),
            key,
        }))
    }

    /// Waits for the archive, downloads it and reads it.
    ///
    /// # Errors
    ///
    /// On a network failure, a refused request, or an archive that fails to decrypt or
    /// parse.
    pub(crate) async fn run(self) -> HistoryReport {
        let Self { mut push, aci, key } = self;
        tracing::info!("waiting for the phone to upload the history archive");
        let (cdn, cdn_key) = match wait_for_archive(&push, Instant::now() + UPLOAD_WAIT).await? {
            Offer::Archive { cdn, key } => (cdn, key),
            Offer::ContinueWithoutUpload => {
                tracing::info!("the phone continued without uploading history");
                return Ok(HistoryTransfer::ContinueWithoutUpload);
            }
            Offer::RelinkRequested => {
                tracing::info!("the phone asked to link again");
                return Ok(HistoryTransfer::RelinkRequested);
            }
            Offer::TimedOut => {
                tracing::warn!("the phone did not upload the history archive in time");
                return Ok(HistoryTransfer::TimedOut);
            }
        };
        tracing::info!(cdn, "downloading the history archive");
        let encrypted = tokio::time::timeout(DOWNLOAD_WAIT, download(&mut push, cdn, cdn_key))
            .await
            .map_err(|_| BackendError::new("downloading the history archive took too long"))??;
        let keys = ArchiveKeys::derive(&key, &aci, None);
        drop(key);
        // Decrypting and decompressing a big archive is CPU work: keep it off the core.
        let summary = tokio::task::spawn_blocking(move || archive::read(encrypted, &keys))
            .await
            .map_err(|_| BackendError::new("reading the history archive stopped unexpectedly"))?
            .map_err(|err| {
                BackendError::new(format!("could not read the history archive: {err}"))
            })?;
        tracing::info!(
            bytes = summary.encrypted_bytes,
            chats = summary.chats,
            items = summary.items,
            "read the history archive"
        );
        Ok(HistoryTransfer::Read(summary))
    }
}

/// What the transfer-archive endpoint said.
#[derive(PartialEq, Eq)]
enum Offer {
    /// The archive is on this CDN, under this key.
    Archive {
        cdn: u32,
        key: String,
    },
    ContinueWithoutUpload,
    RelinkRequested,
    TimedOut,
}

impl std::fmt::Debug for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The CDN key reaches the (encrypted) archive: keep it out of logs.
        match self {
            Self::Archive { cdn, .. } => write!(f, "Archive {{ cdn: {cdn}, .. }}"),
            Self::ContinueWithoutUpload => f.write_str("ContinueWithoutUpload"),
            Self::RelinkRequested => f.write_str("RelinkRequested"),
            Self::TimedOut => f.write_str("TimedOut"),
        }
    }
}

/// The endpoint's JSON: `{cdn, key}` or `{error}`.
#[derive(serde::Deserialize)]
struct ArchiveResponse {
    cdn: Option<u32>,
    key: Option<String>,
    error: Option<String>,
}

/// Reads a `200` answer from the transfer-archive endpoint.
fn parse_offer(body: &[u8]) -> Result<Offer, BackendError> {
    let response: ArchiveResponse = serde_json::from_slice(body).map_err(|_| {
        BackendError::new("the server's transfer archive answer is not the expected JSON")
    })?;
    match (response.error.as_deref(), response.cdn, response.key) {
        (Some("RELINK_REQUESTED"), _, _) => Ok(Offer::RelinkRequested),
        (Some("CONTINUE_WITHOUT_UPLOAD"), _, _) => Ok(Offer::ContinueWithoutUpload),
        (Some(other), _, _) => Err(BackendError::new(format!(
            "the phone reported a transfer error Lunfa does not know: {}",
            other.chars().take(40).collect::<String>()
        ))),
        (None, Some(cdn), Some(key)) if !key.is_empty() => Ok(Offer::Archive { cdn, key }),
        (None, _, _) => Err(BackendError::new(
            "the server's transfer archive answer has no CDN location",
        )),
    }
}

/// Long-polls `GET /v1/devices/transfer_archive` until the phone answers or `until`.
async fn wait_for_archive(push: &PushService, until: Instant) -> Result<Offer, BackendError> {
    let failed = |err: &dyn std::fmt::Display| {
        BackendError::new(format!("asking for the history archive failed: {err}"))
    };
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Offer::TimedOut);
        }
        let secs = left.as_secs().clamp(1, POLL_SECS);
        let started = Instant::now();
        let request = push
            .request(
                Method::GET,
                Endpoint::service(format!("/v1/devices/transfer_archive?timeout={secs}")),
                HttpAuthOverride::NoOverride,
            )
            .map_err(|err| failed(&err))?
            .timeout(Duration::from_secs(secs) + POLL_LEEWAY);
        let status = match request.send().await {
            Ok(response) if response.status() == StatusCode::OK => {
                let body = response.bytes().await.map_err(|err| failed(&err))?;
                return parse_offer(&body);
            }
            Ok(response) => response.status(),
            // The server held the poll longer than promised: ask again.
            Err(err) if err.is_timeout() => StatusCode::NO_CONTENT,
            Err(err) => return Err(failed(&err)),
        };
        if status != StatusCode::NO_CONTENT {
            return Err(BackendError::new(format!(
                "asking for the history archive failed: HTTP {status}"
            )));
        }
        if started.elapsed() < POLL_FAST {
            tokio::time::sleep(POLL_PAUSE).await;
        }
    }
}

/// Downloads the archive from the transit CDN, at most [`MAX_ARCHIVE_BYTES`].
async fn download(push: &mut PushService, cdn: u32, key: String) -> Result<Vec<u8>, BackendError> {
    let failed = |err: &dyn std::fmt::Display| {
        BackendError::new(format!("downloading the history archive failed: {err}"))
    };
    let too_large = || {
        BackendError::new(format!(
            "the history archive is larger than {} MiB",
            MAX_ARCHIVE_BYTES >> 20
        ))
    };
    let pointer = AttachmentPointer {
        cdn_number: Some(cdn),
        attachment_identifier: Some(AttachmentIdentifier::CdnKey(key)),
        ..AttachmentPointer::default()
    };
    let download = push
        .get_attachment(&pointer)
        .await
        .map_err(|err| failed(&err))?;
    if download
        .content_length
        .is_some_and(|len| len > MAX_ARCHIVE_BYTES)
    {
        return Err(too_large());
    }
    let expected = download.content_length.unwrap_or(0).min(64 << 20);
    let mut bytes = Vec::with_capacity(usize::try_from(expected).unwrap_or(0));
    download
        .stream
        .take(MAX_ARCHIVE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(|err| failed(&err))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_ARCHIVE_BYTES) {
        return Err(too_large());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "sgnl://linkdevice?uuid=abc-123&pub_key=BQ%2Bx%2Fy%3D%3D";

    #[test]
    fn the_link_url_asks_for_history_and_keeps_its_fields() {
        let url = offer_history(&Url::parse(LINK).unwrap());
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        assert_eq!(
            pairs,
            vec![
                ("uuid".to_owned(), "abc-123".to_owned()),
                ("pub_key".to_owned(), "BQ+x/y==".to_owned()),
                ("capabilities".to_owned(), "backup5".to_owned()),
            ]
        );
        assert_eq!(url.scheme(), "sgnl");
        assert_eq!(url.host_str(), Some("linkdevice"));
    }

    #[test]
    fn existing_capabilities_are_kept_and_backup5_is_added_once() {
        let url = Url::parse(&format!("{LINK}&capabilities=nopni%2Cnopni2")).unwrap();
        let once = offer_history(&url);
        let twice = offer_history(&once);
        for url in [&once, &twice] {
            let capabilities: Vec<String> = url
                .query_pairs()
                .filter(|(name, _)| name == "capabilities")
                .map(|(_, value)| value.into_owned())
                .collect();
            assert_eq!(capabilities, vec!["nopni,nopni2,backup5".to_owned()]);
        }
    }

    #[test]
    fn the_endpoints_answers_are_read() {
        assert_eq!(
            parse_offer(br#"{"cdn":3,"key":"abcDEF_123"}"#).unwrap(),
            Offer::Archive {
                cdn: 3,
                key: "abcDEF_123".to_owned()
            }
        );
        assert_eq!(
            parse_offer(br#"{"error":"RELINK_REQUESTED"}"#).unwrap(),
            Offer::RelinkRequested
        );
        assert_eq!(
            parse_offer(br#"{"error":"CONTINUE_WITHOUT_UPLOAD"}"#).unwrap(),
            Offer::ContinueWithoutUpload
        );
        // Unknown fields from a newer server are ignored.
        assert_eq!(
            parse_offer(br#"{"cdn":2,"key":"k","extra":true}"#).unwrap(),
            Offer::Archive {
                cdn: 2,
                key: "k".to_owned()
            }
        );
    }

    #[test]
    fn bad_answers_are_errors() {
        for body in [
            &br#"{"error":"SOMETHING_NEW"}"#[..],
            br#"{"cdn":3}"#,
            br#"{"cdn":3,"key":""}"#,
            br#"{}"#,
            b"",
            b"not json",
        ] {
            assert!(
                parse_offer(body).is_err(),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn the_cdn_key_is_not_printed() {
        let offer = Offer::Archive {
            cdn: 3,
            key: "secret-cdn-key".to_owned(),
        };
        assert_eq!(format!("{offer:?}"), "Archive { cdn: 3, .. }");
    }
}
