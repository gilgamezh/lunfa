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
use lunfa_core::db::AppDb;
use lunfa_core::{AccountId, BackendError, HistoryImport, HistoryImportFailure, Update};
use presage::libsignal_service::configuration::{Endpoint, ServiceCredentials};
use presage::libsignal_service::prelude::PushService;
use presage::libsignal_service::protocol::Aci;
use presage::libsignal_service::push_service::HttpAuthOverride;
use presage::libsignal_service::utils::TryIntoE164 as _;
use presage::proto::AttachmentPointer;
use presage::proto::attachment_pointer::AttachmentIdentifier;
use reqwest::{Method, StatusCode};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use url::Url;
use zeroize::Zeroizing;

use crate::Registered;
use crate::archive::{self, ArchiveError, ArchiveKeys, ArchiveSummary, MAX_ARCHIVE_BYTES};
use crate::import::{self, ImportReport};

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
/// How long a downloaded archive waits for the account's app database to open (the
/// keyring may be asking the user to unlock it).
const APP_DB_WAIT: Duration = Duration::from_secs(5 * 60);
/// Our user agent for these requests (`SPEC.md`, rules toward Signal).
const USER_AGENT: &str = concat!("lunfa/", env!("CARGO_PKG_VERSION"));

/// What came of asking the phone for message history while linking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryTransfer {
    /// The archive arrived, authenticated and decrypted, and was imported into the app
    /// database: the archive's counts, then what the import saved and skipped.
    Imported(ArchiveSummary, ImportReport),
    /// The archive arrived and decrypted, but the account's app database never opened
    /// (the keyring refused, say), so nothing was imported. These are its counts.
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

/// Where a transfer reports its progress: as [`Update::HistoryImport`] for the UI.
#[derive(Debug, Clone)]
pub(crate) struct Progress {
    updates: mpsc::Sender<Update>,
    account: AccountId,
}

impl Progress {
    pub(crate) fn new(updates: mpsc::Sender<Update>, account: AccountId) -> Self {
        Self { updates, account }
    }

    /// Pushes one state. Waits for room rather than dropping it: the end state must
    /// arrive.
    pub(crate) async fn report(&self, progress: HistoryImport) {
        let update = Update::HistoryImport {
            account: self.account.clone(),
            progress,
        };
        if self.updates.send(update).await.is_err() {
            tracing::debug!("nobody reads updates any more");
        }
    }
}

/// The state that ends a transfer, given how it ended and the last state reported before
/// that. An error is blamed on the step it happened in.
pub(crate) fn end_state(report: &HistoryReport, last: Option<&HistoryImport>) -> HistoryImport {
    let failed = |reason| HistoryImport::Failed { reason };
    match report {
        Ok(HistoryTransfer::Imported(_, report)) => HistoryImport::Done {
            chats: report.chats,
            messages: report
                .messages_inserted
                .saturating_add(report.messages_merged),
            skipped: report
                .skipped
                .values()
                .fold(0_u64, |sum, n| sum.saturating_add(*n)),
        },
        Ok(HistoryTransfer::Read(_)) => failed(HistoryImportFailure::NotSaved),
        Ok(HistoryTransfer::NotOffered | HistoryTransfer::ContinueWithoutUpload) => {
            HistoryImport::NoHistory
        }
        Ok(HistoryTransfer::RelinkRequested) => failed(HistoryImportFailure::PhoneRelinked),
        Ok(HistoryTransfer::TimedOut) => failed(HistoryImportFailure::PhoneTimedOut),
        Err(_) => match last {
            // Decrypting, reading or saving: the archive is at fault.
            Some(
                HistoryImport::Downloading {
                    total_bytes: Some(_),
                    ..
                }
                | HistoryImport::Importing { .. },
            ) => failed(HistoryImportFailure::Archive),
            _ => failed(HistoryImportFailure::Download),
        },
    }
}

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
        let phonenumber = (&data.phone_number)
            .try_into_e164()
            .map_err(|_| BackendError::new("the account's phone number is not valid"))?;
        let mut password = device_password(data)?;
        let credentials = ServiceCredentials {
            aci: Some(data.service_ids.aci),
            pni: Some(data.service_ids.pni),
            phonenumber,
            // Moved, not copied: libsignal-service keeps it in a plain `String` we cannot
            // wipe (#58), so at least there is only that one copy.
            password: Some(std::mem::take(&mut *password)),
            device_id: data.device_id.and_then(|id| id.try_into().ok()),
        };
        let push = PushService::new(data.signal_servers, Some(credentials), USER_AGENT);
        Ok(Some(Self {
            push,
            aci: data.service_ids.aci(),
            key,
        }))
    }

    /// Waits for the archive, downloads it, reads it and imports it, reporting each step
    /// to `progress`, then the end state.
    pub(crate) async fn run(
        self,
        app_db: watch::Receiver<Option<AppDb>>,
        progress: &Progress,
    ) -> HistoryReport {
        let mut last = None;
        let report = self.steps(app_db, progress, &mut last).await;
        progress.report(end_state(&report, last.as_ref())).await;
        report
    }

    /// [`Pending::run`] without the end state; `last` keeps the latest step reported.
    ///
    /// # Errors
    ///
    /// On a network failure, a refused request, or an archive that fails to decrypt or
    /// parse.
    async fn steps(
        self,
        mut app_db: watch::Receiver<Option<AppDb>>,
        progress: &Progress,
        last: &mut Option<HistoryImport>,
    ) -> HistoryReport {
        let step = async |last: &mut Option<HistoryImport>, state: HistoryImport| {
            *last = Some(state);
            progress.report(state).await;
        };
        let Self { mut push, aci, key } = self;
        step(last, HistoryImport::WaitingForPhone).await;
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
        step(
            last,
            HistoryImport::Downloading {
                received_bytes: 0,
                total_bytes: None,
            },
        )
        .await;
        let encrypted = tokio::time::timeout(DOWNLOAD_WAIT, download(&mut push, cdn, cdn_key))
            .await
            .map_err(|_| BackendError::new("downloading the history archive took too long"))??;
        let keys = ArchiveKeys::derive(&key, &aci, None);
        drop(key);
        let encrypted_bytes = u64::try_from(encrypted.len()).unwrap_or(u64::MAX);
        step(
            last,
            HistoryImport::Downloading {
                received_bytes: encrypted_bytes,
                total_bytes: Some(encrypted_bytes),
            },
        )
        .await;
        // Decrypting and counting a big archive is CPU work: keep it off the core.
        let (compressed, mut summary) = tokio::task::spawn_blocking(move || {
            let compressed = archive::decrypt(encrypted, &keys)?;
            let summary = archive::summarize(&compressed)?;
            Ok::<_, ArchiveError>((compressed, summary))
        })
        .await
        .map_err(|_| BackendError::new("reading the history archive stopped unexpectedly"))?
        .map_err(|err| BackendError::new(format!("could not read the history archive: {err}")))?;
        summary.encrypted_bytes = encrypted_bytes;
        tracing::info!(
            bytes = summary.encrypted_bytes,
            chats = summary.chats,
            items = summary.items,
            "read the history archive"
        );
        // The core opens the new account's database right after linking; it is usually
        // open long before the phone has uploaded.
        let db = match tokio::time::timeout(APP_DB_WAIT, app_db.wait_for(Option::is_some)).await {
            Ok(Ok(db)) => db.clone(),
            _ => None,
        };
        let Some(db) = db else {
            tracing::warn!("the app database is not open: history read but not imported");
            return Ok(HistoryTransfer::Read(summary));
        };
        step(last, HistoryImport::Importing { messages: 0 }).await;
        // Decompresses again as it imports: the plain archive is never held whole.
        let report = import::import(&compressed, aci, &db)
            .await
            .map_err(|err| BackendError::new(format!("could not import the history: {err}")))?;
        tracing::info!(
            chats = report.chats,
            inserted = report.messages_inserted,
            merged = report.messages_merged,
            "imported the history archive"
        );
        Ok(HistoryTransfer::Imported(summary, report))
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

/// This device's password, read from presage's registration data.
///
/// presage keeps the password crate-private but serialises it with the registration
/// data (its store saves it the same way), so read it from there. The serialised form
/// also holds the profile key and the phone number, so it goes into one buffer that is
/// sized up front (growing would leave unwiped copies behind) and wiped on drop, and
/// only the `password` field is parsed out of it. A presage patch could expose the
/// credentials instead (`research/link-and-sync.md`).
///
/// # Errors
///
/// If the data does not serialise or has no `password` string.
fn device_password(data: &impl serde::Serialize) -> Result<Zeroizing<String>, BackendError> {
    #[derive(serde::Deserialize)]
    struct Credentials {
        password: String,
    }

    let unreadable = || BackendError::new("could not read this device's credentials");
    let json = serialise_wiped(data).map_err(|_| unreadable())?;
    let Credentials { password } = serde_json::from_slice(&json).map_err(|_| unreadable())?;
    Ok(Zeroizing::new(password))
}

/// Serialises `value` as JSON into a buffer that is wiped on drop and never reallocates.
fn serialise_wiped(value: &impl serde::Serialize) -> serde_json::Result<Zeroizing<Vec<u8>>> {
    /// Counts the bytes written, so the real buffer can be sized exactly.
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(buf.len());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut count = Count(0);
    serde_json::to_writer(&mut count, value)?;
    let mut json = Zeroizing::new(Vec::with_capacity(count.0));
    serde_json::to_writer(&mut *json, value)?;
    Ok(json)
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

    fn summary() -> ArchiveSummary {
        ArchiveSummary::default()
    }

    #[test]
    fn each_ending_maps_to_one_end_state() {
        use HistoryImportFailure as F;
        let mut report = ImportReport {
            chats: 3,
            messages_inserted: 10,
            messages_merged: 2,
            ..ImportReport::default()
        };
        report.skipped.insert("sms", 4);
        report.skipped.insert("view_once", 1);
        let cases: [(HistoryReport, HistoryImport); 6] = [
            (
                Ok(HistoryTransfer::Imported(summary(), report)),
                HistoryImport::Done {
                    chats: 3,
                    messages: 12,
                    skipped: 5,
                },
            ),
            (
                Ok(HistoryTransfer::Read(summary())),
                HistoryImport::Failed {
                    reason: F::NotSaved,
                },
            ),
            (Ok(HistoryTransfer::NotOffered), HistoryImport::NoHistory),
            (
                Ok(HistoryTransfer::ContinueWithoutUpload),
                HistoryImport::NoHistory,
            ),
            (
                Ok(HistoryTransfer::RelinkRequested),
                HistoryImport::Failed {
                    reason: F::PhoneRelinked,
                },
            ),
            (
                Ok(HistoryTransfer::TimedOut),
                HistoryImport::Failed {
                    reason: F::PhoneTimedOut,
                },
            ),
        ];
        for (ended, want) in cases {
            assert_eq!(end_state(&ended, None), want, "{ended:?}");
        }
    }

    #[test]
    fn an_error_is_blamed_on_the_step_it_happened_in() {
        use HistoryImportFailure as F;
        let err: HistoryReport = Err(BackendError::new("boom"));
        let blame = |last: Option<HistoryImport>| match end_state(&err, last.as_ref()) {
            HistoryImport::Failed { reason } => reason,
            other => panic!("{other:?}"),
        };
        assert_eq!(blame(None), F::Download);
        assert_eq!(blame(Some(HistoryImport::WaitingForPhone)), F::Download);
        let downloading = |total_bytes| HistoryImport::Downloading {
            received_bytes: 0,
            total_bytes,
        };
        assert_eq!(blame(Some(downloading(None))), F::Download);
        // Downloaded: decrypting or reading failed.
        assert_eq!(blame(Some(downloading(Some(5)))), F::Archive);
        assert_eq!(
            blame(Some(HistoryImport::Importing { messages: 0 })),
            F::Archive
        );
    }

    #[test]
    fn progress_goes_out_as_updates_for_its_account() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (tx, mut rx) = mpsc::channel(4);
        let account = AccountId::try_from("acc-1").unwrap();
        let progress = Progress::new(tx, account.clone());
        rt.block_on(progress.report(HistoryImport::WaitingForPhone));
        assert_eq!(
            rx.try_recv().unwrap(),
            Update::HistoryImport {
                account,
                progress: HistoryImport::WaitingForPhone,
            }
        );
    }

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

    /// presage's real `RegistrationData`, from fake values. Deserialised because its
    /// password field is crate-private; a presage bump that renames it fails here.
    fn registration_data(password: &str) -> presage::manager::RegistrationData {
        use presage::libsignal_service::prelude::phonenumber;

        let phone_number = phonenumber::parse(None, "+15555550100").unwrap();
        // From text, not `from_value`: presage's profile key reads a borrowed string.
        let json = serde_json::json!({
            "signal_servers": "Staging",
            "device_name": "lunfa test",
            "phone_number": phone_number,
            "uuid": "00000000-0000-4000-8000-000000000001",
            "pni": "00000000-0000-4000-8000-000000000002",
            "password": password,
            "device_id": 2,
            "registration_id": 1234,
            "profile_key": "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=",
        });
        serde_json::from_str(&json.to_string()).unwrap()
    }

    #[test]
    fn the_device_password_is_read_from_presage_registration_data() {
        let data = registration_data("not-a-real-password");
        let password = device_password(&data).unwrap();
        assert_eq!(password.as_str(), "not-a-real-password");
    }

    #[test]
    fn data_without_a_password_is_an_error_that_shows_no_data() {
        let err = device_password(&serde_json::json!({ "profile_key": "c2VjcmV0" })).unwrap_err();
        assert_eq!(err.to_string(), "could not read this device's credentials");
        let err = device_password(&serde_json::json!({ "password": 7 })).unwrap_err();
        assert_eq!(err.to_string(), "could not read this device's credentials");
    }

    #[test]
    fn the_serialised_registration_data_never_reallocates() {
        // Growing the buffer would free a partial copy without wiping it.
        let data = registration_data("not-a-real-password");
        let json = serialise_wiped(&data).unwrap();
        assert_eq!(json.capacity(), json.len());
        assert_eq!(&json[..], serde_json::to_vec(&data).unwrap());
    }
}
