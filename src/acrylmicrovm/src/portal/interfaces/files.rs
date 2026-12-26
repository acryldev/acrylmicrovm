// Modified by ACRYL, 2026
//! Files service interface.
//!
//! Provides tar-based upload/download to the guest container rootfs.

use crate::litebox::CopySourceKind;
use acrylmicrovm_shared::{
    AcrylMicrovmError, AcrylMicrovmResult, BoxByteStream, DownloadRequest, FilesClient, UploadChunk,
};
use futures::{Stream, StreamExt, TryStreamExt};
use std::path::Path;
use std::time::Duration;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tonic::transport::Channel;

const CHUNK_SIZE: usize = 1 << 20; // 1 MiB

/// Free space a copy out of a box always leaves on the host's disk.
const HOST_DISK_RESERVE: u64 = 1 << 30; // 1 GiB

/// Copies up to this size are never refused for disk space, so a nearly full
/// host can still take a small file out of a box.
const SMALL_COPY: u64 = 64 << 20; // 64 MiB

/// Longest wait for the next piece of a download. The guest reads straight
/// from its disk, so a longer silence means it hangs or holds the host up.
const DOWNLOAD_STALL: Duration = Duration::from_secs(120);

/// Files service interface.
pub struct FilesInterface {
    client: FilesClient<Channel>,
}

impl FilesInterface {
    /// Create from a channel.
    pub fn new(channel: Channel) -> Self {
        Self {
            client: FilesClient::new(channel),
        }
    }

    /// Upload a tar file to the guest and extract at dest_path.
    pub async fn upload_tar(
        &mut self,
        tar_path: &std::path::Path,
        dest_path: &str,
        container_id: Option<&str>,
        mkdir_parents: bool,
        overwrite: bool,
    ) -> AcrylMicrovmResult<()> {
        let dest = dest_path.to_string();
        let cid = container_id.unwrap_or_default().to_string();

        // Read entire tar file and build chunks
        // Note: For very large files, consider streaming with async_stream crate
        let mut file = File::open(tar_path)
            .await
            .map_err(|e| AcrylMicrovmError::Storage(format!("Failed to open tar file: {}", e)))?;

        let mut chunks = Vec::new();
        let mut buf = vec![0u8; CHUNK_SIZE];
        let mut first = true;

        loop {
            match file.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = UploadChunk {
                        dest_path: if first { dest.clone() } else { String::new() },
                        container_id: cid.clone(),
                        data: buf[..n].to_vec(),
                        mkdir_parents,
                        overwrite,
                        source_is_dir: None,
                    };
                    first = false;
                    chunks.push(chunk);
                }
                Err(e) => {
                    return Err(AcrylMicrovmError::Storage(format!(
                        "Failed to read tar file: {}",
                        e
                    )));
                }
            }
        }

        // Use futures::stream::iter for the upload stream
        let stream = futures::stream::iter(chunks);

        let response = self
            .client
            .upload(stream)
            .await
            .map_err(map_tonic_err)?
            .into_inner();

        if response.success {
            Ok(())
        } else {
            Err(AcrylMicrovmError::Internal(
                response.error.unwrap_or_else(|| "Upload failed".into()),
            ))
        }
    }

    /// Download a path from guest into a local tar file.
    ///
    /// `container_src` is passed as the caller wrote it: a trailing `/.`
    /// asks for the directory's contents (see `download_request`).
    pub async fn download_tar(
        &mut self,
        container_src: &str,
        container_id: Option<&str>,
        follow_symlinks: bool,
        tar_dest: &std::path::Path,
    ) -> AcrylMicrovmResult<()> {
        let request = download_request(container_src, container_id, follow_symlinks);

        let stream = tokio::time::timeout(DOWNLOAD_STALL, self.client.download(request))
            .await
            .map_err(|_| stalled(DOWNLOAD_STALL))?
            .map_err(map_tonic_err)?
            .into_inner()
            .map_ok(|chunk| chunk.data);

        save_download(stream, tar_dest, DOWNLOAD_STALL, free_space).await
    }

    /// Upload a byte stream to the guest and extract at `dest_path`.
    ///
    /// `source` is the archive shape (dir tree vs single file);
    /// [`CopySourceKind::Unknown`] when the caller cannot tell. It is attached
    /// to the first chunk only; guests that land by the archive's first entry
    /// ignore it.
    pub async fn upload_stream<S>(
        &mut self,
        stream: S,
        dest_path: &str,
        container_id: Option<&str>,
        mkdir_parents: bool,
        overwrite: bool,
        source: CopySourceKind,
    ) -> AcrylMicrovmResult<()>
    where
        S: futures::Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static,
    {
        let dest = dest_path.to_string();
        let cid = container_id.unwrap_or_default().to_string();

        // tonic client-streaming yields the message directly (no per-item
        // `Result`); a mid-stream error is signalled by ending the stream, and
        // the guest reports the failure in `UploadResponse`. The generator
        // parks the first source-stream error in a shared slot: the guest may
        // still report success on the truncated archive it received, and the
        // caller must not see that as a successful copy.
        let stream_err: std::sync::Arc<tokio::sync::Mutex<Option<std::io::Error>>> =
            std::sync::Arc::new(tokio::sync::Mutex::new(None));
        let stream_err_slot = stream_err.clone();
        let source_is_dir = source.to_wire();
        let chunks = async_stream::stream! {
            futures::pin_mut!(stream);
            let mut first = true;
            while let Some(item) = stream.next().await {
                match item {
                    Ok(data) => {
                        yield UploadChunk {
                            dest_path: if first { dest.clone() } else { String::new() },
                            container_id: cid.clone(),
                            data,
                            mkdir_parents,
                            overwrite,
                            source_is_dir: if first { source_is_dir } else { None },
                        };
                        first = false;
                    }
                    Err(e) => {
                        *stream_err_slot.lock().await = Some(e);
                        break;
                    }
                }
            }
        };

        let response = self
            .client
            .upload(chunks)
            .await
            .map_err(map_tonic_err)?
            .into_inner();

        // Prefer the source-stream failure over the guest's verdict: a pack or
        // read failure (or an explicit abort) must never surface as a
        // successful copy of a truncated archive.
        if let Some(e) = stream_err.lock().await.take() {
            return Err(AcrylMicrovmError::Internal(format!(
                "source stream failed during upload: {e}"
            )));
        }

        if response.success {
            Ok(())
        } else {
            Err(AcrylMicrovmError::Internal(
                response.error.unwrap_or_else(|| "Upload failed".into()),
            ))
        }
    }

    /// Download a path from the guest as a byte stream.
    ///
    /// Returns the stream plus the source shape read from the guest's first
    /// chunk. [`CopySourceKind::Unknown`] means the guest predates the hint
    /// (older peer).
    pub async fn download_stream(
        &mut self,
        container_src: &str,
        container_id: Option<&str>,
        follow_symlinks: bool,
    ) -> AcrylMicrovmResult<(BoxByteStream, CopySourceKind)> {
        let request = download_request(container_src, container_id, follow_symlinks);

        let mut stream = self
            .client
            .download(request)
            .await
            .map_err(map_tonic_err)?
            .into_inner();

        let first = stream.message().await.map_err(map_tonic_err)?;
        let source = CopySourceKind::from_wire(first.as_ref().and_then(|c| c.source_is_dir));
        let mut first_data = first.map(|c| c.data);

        let out = async_stream::stream! {
            if let Some(data) = first_data.take().filter(|d| !d.is_empty()) {
                yield Ok(data);
            }
            loop {
                match stream.message().await {
                    Ok(Some(chunk)) => {
                        if !chunk.data.is_empty() {
                            yield Ok(chunk.data);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        yield Err(std::io::Error::other(e));
                        break;
                    }
                }
            }
        };

        Ok((Box::pin(out), source))
    }
}

/// Write a guest's download to `dest`, bounded in both ways a hostile or broken
/// guest could abuse it: the host's disk keeps [`HOST_DISK_RESERVE`] free, and
/// silence longer than `stall` ends the download.
async fn save_download(
    stream: impl Stream<Item = Result<Vec<u8>, tonic::Status>>,
    dest: &Path,
    stall: Duration,
    free: impl Fn(&Path) -> AcrylMicrovmResult<u64>,
) -> AcrylMicrovmResult<()> {
    futures::pin_mut!(stream);
    let mut file = File::create(dest)
        .await
        .map_err(|e| AcrylMicrovmError::Storage(format!("Failed to create tar file: {}", e)))?;
    let mut written = 0u64;

    while let Some(chunk) = tokio::time::timeout(stall, stream.next())
        .await
        .map_err(|_| stalled(stall))?
    {
        let data = chunk.map_err(map_tonic_err)?;
        written += data.len() as u64;
        refuse_if_disk_low(written, data.len() as u64, dest, &free)?;
        file.write_all(&data)
            .await
            .map_err(|e| AcrylMicrovmError::Storage(format!("Failed to write tar file: {}", e)))?;
    }

    file.flush()
        .await
        .map_err(|e| AcrylMicrovmError::Storage(format!("Failed to flush tar file: {}", e)))
}

/// Refuse to unpack the archive `tar` to `dest` when that would use up the
/// host's disk: the unpacked files need about the archive's size once more.
pub(crate) fn ensure_room_to_unpack(tar: &Path, dest: &Path) -> AcrylMicrovmResult<()> {
    let size = std::fs::metadata(tar)
        .map_err(|e| AcrylMicrovmError::Storage(format!("Failed to read tar file: {}", e)))?
        .len();
    // the destination may not exist yet; its nearest existing parent is on the same disk
    let existing = dest
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(Path::new("."));

    refuse_if_disk_low(size, size, existing, &free_space)
}

/// Fail when a copy of `total` bytes, about to write `next` more at `at`,
/// would leave the host less than [`HOST_DISK_RESERVE`].
fn refuse_if_disk_low(
    total: u64,
    next: u64,
    at: &Path,
    free: &impl Fn(&Path) -> AcrylMicrovmResult<u64>,
) -> AcrylMicrovmResult<()> {
    if total > SMALL_COPY && free(at)? < HOST_DISK_RESERVE.saturating_add(next) {
        return Err(AcrylMicrovmError::ResourceExhausted(format!(
            "copy stopped: it would leave less than {} MiB free on the host's disk",
            HOST_DISK_RESERVE >> 20,
        )));
    }

    Ok(())
}

/// Bytes an ordinary user can still write on the disk that holds `path`.
fn free_space(path: &Path) -> AcrylMicrovmResult<u64> {
    let fs = nix::sys::statvfs::statvfs(path).map_err(|e| {
        AcrylMicrovmError::Storage(format!("Failed to read free disk space: {}", e))
    })?;

    // the field types differ between Linux and macOS
    #[allow(clippy::unnecessary_cast)]
    Ok((fs.blocks_available() as u64).saturating_mul(fs.fragment_size() as u64))
}

fn stalled(after: Duration) -> AcrylMicrovmError {
    AcrylMicrovmError::Internal(format!(
        "copy stopped: the box sent nothing for {} seconds",
        after.as_secs()
    ))
}

/// Build the guest request for reading `container_src` out.
///
/// The API spells "the contents, not the directory" as `SRC/.`; the wire
/// carries it as `include_parent: false`. Translating here — the one place
/// every host-side download passes through, local or relayed for a REST
/// caller — keeps guests that predate the spelling correct too: they read the
/// flag, and normalize the trailing `.` away when they resolve the path.
fn download_request(
    container_src: &str,
    container_id: Option<&str>,
    follow_symlinks: bool,
) -> DownloadRequest {
    DownloadRequest {
        src_path: container_src.to_string(),
        container_id: container_id.unwrap_or_default().to_string(),
        include_parent: !acrylmicrovm_shared::tar::specifies_current_dir(std::ffi::OsStr::new(
            container_src,
        )),
        follow_symlinks,
    }
}

/// Preserve the guest's error class instead of flattening it to `Internal`.
///
/// The guest rejects bad requests with real gRPC codes — an unreachable
/// destination, a missing source, a malformed path, a payload over its size
/// cap. Collapsing all of them into `Internal` turned every one into a 500 and
/// buried the reason inside a `status: …` string, which is exactly how a caller
/// ends up thinking a deliberate refusal was a server fault.
///
/// The arms are the complete set of codes `acrylmicrovm-guest`'s files service
/// emits; anything else is genuinely unclassified and stays a server fault.
fn map_tonic_err(err: tonic::Status) -> AcrylMicrovmError {
    let message = err.message().to_owned();
    match err.code() {
        tonic::Code::FailedPrecondition => AcrylMicrovmError::Unsupported(message),
        tonic::Code::InvalidArgument => AcrylMicrovmError::InvalidArgument(message),
        tonic::Code::NotFound => AcrylMicrovmError::NotFound(message),
        tonic::Code::ResourceExhausted => AcrylMicrovmError::ResourceExhausted(message),
        _ => AcrylMicrovmError::Internal(err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonic::Status;

    const STALL: Duration = Duration::from_millis(100);

    fn mib(n: usize) -> Vec<u8> {
        vec![7; n << 20]
    }

    /// A guest that never stops sending must not fill the host's disk.
    #[tokio::test]
    async fn endless_download_stops_before_the_host_disk_is_full() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out.tar");
        let disk = HOST_DISK_RESERVE + (100 << 20);
        let free = |p: &Path| Ok(disk - std::fs::metadata(p).unwrap().len());

        let endless = futures::stream::repeat(Ok(mib(1)));
        let error = save_download(endless, &dest, STALL, free)
            .await
            .unwrap_err();

        assert!(
            matches!(error, AcrylMicrovmError::ResourceExhausted(_)),
            "{error:?}"
        );
        // the file is written in the background, so the free space seen lags a little
        assert!(std::fs::metadata(&dest).unwrap().len() <= 110 << 20);
    }

    /// A nearly full host can still take a small file out of a box.
    #[tokio::test]
    async fn small_download_passes_on_a_nearly_full_disk() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out.tar");
        let chunks = futures::stream::iter([Ok(mib(1)), Ok(mib(2))]);

        save_download(chunks, &dest, STALL, |_| Ok(0))
            .await
            .unwrap();

        assert_eq!(std::fs::read(&dest).unwrap(), mib(3));
    }

    /// A guest that goes silent must not hold the caller forever.
    #[tokio::test]
    async fn silent_download_is_ended() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("out.tar");
        let silent = futures::stream::iter([Ok(mib(1))]).chain(futures::stream::pending());

        let error = save_download(silent, &dest, STALL, free_space)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("sent nothing"), "{error}");
    }

    #[test]
    fn unpack_room_is_checked_where_the_destination_will_be_made() {
        let dir = tempfile::tempdir().unwrap();
        let tar = dir.path().join("out.tar");
        std::fs::write(&tar, mib(1)).unwrap();
        ensure_room_to_unpack(&tar, &dir.path().join("not/made/yet")).unwrap();

        // sparse: an archive larger than any test machine's disk, without using it
        std::fs::File::create(&tar)
            .unwrap()
            .set_len(8 << 40)
            .unwrap();
        let error = ensure_room_to_unpack(&tar, &dir.path().join("not/made/yet")).unwrap_err();
        assert!(matches!(error, AcrylMicrovmError::ResourceExhausted(_)));
    }

    /// The API spells "the contents" as `SRC/.`; the wire still carries
    /// `include_parent`. Every host-side download — local, or relayed for a
    /// REST caller — goes through this translation.
    #[test]
    fn a_trailing_dot_asks_the_guest_for_the_contents() {
        assert!(download_request("/app", None, false).include_parent);
        assert!(download_request("/app/", None, false).include_parent);

        let contents = download_request("/app/.", Some("c1"), true);
        assert!(!contents.include_parent);
        assert_eq!(
            contents.src_path, "/app/.",
            "the path travels as the caller wrote it"
        );
        assert_eq!(contents.container_id, "c1");
        assert!(contents.follow_symlinks);
    }

    /// A destination the guest cannot reach is the caller's problem, not the
    /// server's — it must not arrive as a 500.
    #[test]
    fn unreachable_destination_maps_to_unsupported() {
        let error = map_tonic_err(Status::failed_precondition(
            "/tmp/x is under the container's '/tmp' mount",
        ));

        assert!(matches!(error, AcrylMicrovmError::Unsupported(_)));
        assert_eq!(error.http().0, 400);
    }

    #[test]
    fn missing_source_maps_to_not_found() {
        let error = map_tonic_err(Status::not_found("source path does not exist"));

        assert!(matches!(error, AcrylMicrovmError::NotFound(_)));
        assert_eq!(error.http().0, 404);
    }

    #[test]
    fn malformed_path_maps_to_invalid_argument() {
        let error = map_tonic_err(Status::invalid_argument("path must not contain .."));

        assert!(matches!(error, AcrylMicrovmError::InvalidArgument(_)));
        assert_eq!(error.http().0, 400);
    }

    /// Older guests cap an upload at 512 MiB and report `ResourceExhausted`.
    /// Flattened to `Internal` it reaches the caller as a 500 — the server
    /// blaming itself for a payload the caller chose.
    #[test]
    fn oversized_upload_maps_to_resource_exhausted() {
        let error = map_tonic_err(Status::resource_exhausted("upload too large"));

        assert!(
            matches!(error, AcrylMicrovmError::ResourceExhausted(_)),
            "{error:?}"
        );
        assert_eq!(error.http().0, 429);
    }

    /// Anything the guest did not classify stays a server fault, and keeps the
    /// full status text so the code is not lost.
    #[test]
    fn unclassified_status_stays_internal() {
        let error = map_tonic_err(Status::internal("failed to create temp file"));

        assert!(matches!(error, AcrylMicrovmError::Internal(_)));
        assert_eq!(error.http().0, 500);
    }

    /// The message must survive the remap — a refusal that arrives without the
    /// mount name in it is useless to the caller.
    #[test]
    fn refusal_message_survives_the_remap() {
        let error = map_tonic_err(Status::failed_precondition(
            "/tmp/x is under the container's '/tmp' mount",
        ));

        assert!(error.to_string().contains("'/tmp' mount"), "{error}");
    }
}
