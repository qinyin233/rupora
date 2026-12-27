use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use fs2::FileExt;
use serde::{Deserialize, Serialize};

const REQUEST_VERSION: u32 = 1;
const MAX_INBOX_BYTES: u64 = 1024 * 1024;
const MAX_PATHS_PER_REQUEST: usize = 128;
const POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRequest {
    pub paths: Vec<PathBuf>,
}

#[derive(Debug)]
pub enum InstanceRole {
    Primary(InstanceCoordinator),
    Secondary,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InboxRead {
    Peek,
    Take,
}

#[derive(Debug)]
pub struct InstanceCoordinator {
    lock: File,
    inbox_path: PathBuf,
    last_poll: Instant,
}

#[derive(Serialize, Deserialize)]
struct WireRequest {
    version: u32,
    paths: Vec<WirePath>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum WirePath {
    Legacy(PathBuf),
    Native {
        format: NativePathFormat,
        data: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NativePathFormat {
    UnixBytes,
    WindowsUtf16Le,
}

impl InstanceCoordinator {
    pub fn acquire(app_id: &str, paths: &[PathBuf]) -> Result<InstanceRole, String> {
        let directory = eframe::storage_dir(app_id)
            .unwrap_or_else(|| std::env::temp_dir().join("rupora-instance"));
        Self::acquire_at(&directory, paths)
    }

    pub fn poll(&mut self) -> Result<Option<OpenRequest>, String> {
        self.poll_inbox(InboxRead::Take)
    }

    /// Restore the window first. Keep the request on disk until the editor
    /// is ready to switch documents, including after a primary restart.
    pub(crate) fn peek(&mut self) -> Result<Option<OpenRequest>, String> {
        self.poll_inbox(InboxRead::Peek)
    }

    fn poll_inbox(&mut self, mode: InboxRead) -> Result<Option<OpenRequest>, String> {
        if self.last_poll.elapsed() < POLL_INTERVAL {
            return Ok(None);
        }
        self.last_poll = Instant::now();
        self.read_inbox(mode)
    }

    pub(crate) fn acquire_at(directory: &Path, paths: &[PathBuf]) -> Result<InstanceRole, String> {
        fs::create_dir_all(directory)
            .map_err(|error| format!("cannot create instance directory: {error}"))?;
        let lock_path = directory.join("instance.lock");
        let inbox_path = directory.join("open-requests.jsonl");
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|error| format!("cannot open instance lock: {error}"))?;

        match lock.try_lock_exclusive() {
            Ok(()) => Ok(InstanceRole::Primary(Self {
                lock,
                inbox_path,
                last_poll: Instant::now() - POLL_INTERVAL,
            })),
            Err(error) if is_lock_contended(&error) => {
                forward_request(&inbox_path, paths)?;
                Ok(InstanceRole::Secondary)
            }
            Err(error) => Err(format!("cannot acquire instance lock: {error}")),
        }
    }

    fn read_inbox(&self, mode: InboxRead) -> Result<Option<OpenRequest>, String> {
        // Idle checks must neither create nor truncate the inbox. A request
        // that arrives just after this check is picked up on the next tick.
        match fs::metadata(&self.inbox_path) {
            Ok(metadata) if metadata.len() == 0 => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("cannot inspect instance inbox: {error}")),
            Ok(_) => {}
        }
        let mut inbox = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.inbox_path)
            .map_err(|error| format!("cannot open instance inbox: {error}"))?;
        // The secondary holds this lock through sync_data. Never block the
        // editor waiting for a partial request or a slow volume.
        match inbox.try_lock_exclusive() {
            Ok(()) => {}
            Err(error) if is_lock_contended(&error) => return Ok(None),
            Err(error) => return Err(format!("cannot lock instance inbox: {error}")),
        }

        let length = inbox
            .metadata()
            .map_err(|error| format!("cannot inspect instance inbox: {error}"))?
            .len();
        if length > MAX_INBOX_BYTES {
            inbox
                .set_len(0)
                .map_err(|error| format!("cannot reset oversized instance inbox: {error}"))?;
            FileExt::unlock(&inbox).ok();
            return Err("instance request inbox exceeded its safety limit".to_owned());
        }

        let mut contents = Vec::with_capacity(length as usize);
        inbox
            .read_to_end(&mut contents)
            .map_err(|error| format!("cannot read instance inbox: {error}"))?;
        if mode == InboxRead::Take {
            inbox
                .set_len(0)
                .map_err(|error| format!("cannot clear instance inbox: {error}"))?;
        }
        FileExt::unlock(&inbox).ok();

        let mut paths = Vec::new();
        let mut found_request = false;
        for line in contents.split(|byte| *byte == b'\n') {
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let Ok(request) = serde_json::from_slice::<WireRequest>(line) else {
                continue;
            };
            if request.version != REQUEST_VERSION {
                continue;
            }
            found_request = true;
            paths.extend(
                request
                    .paths
                    .into_iter()
                    .filter_map(|path| path.decode().ok())
                    // The limit belongs to each launch, not the combined inbox. All
                    // accepted requests must survive draining this bounded inbox.
                    .take(MAX_PATHS_PER_REQUEST),
            );
        }
        Ok(found_request.then_some(OpenRequest { paths }))
    }
}

impl Drop for InstanceCoordinator {
    fn drop(&mut self) {
        // CLOEXEC does not prevent a concurrent Unix child from retaining the
        // lock between fork and exec. End primary ownership before closing our
        // descriptor so new launches cannot forward to a stopped coordinator.
        while let Err(error) = FileExt::unlock(&self.lock) {
            if error.kind() != std::io::ErrorKind::Interrupted {
                break;
            }
        }
    }
}

fn is_lock_contended(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        return true;
    }
    let expected = fs2::lock_contended_error().raw_os_error();
    expected.is_some() && error.raw_os_error() == expected
}

fn forward_request(path: &Path, paths: &[PathBuf]) -> Result<(), String> {
    let paths = absolute_forwarded_paths(paths)?
        .into_iter()
        .map(WirePath::encode)
        .collect::<Result<Vec<_>, _>>()?;
    let request = WireRequest {
        version: REQUEST_VERSION,
        paths,
    };
    let mut encoded = serde_json::to_vec(&request)
        .map_err(|error| format!("cannot serialize instance request: {error}"))?;
    encoded.push(b'\n');

    let mut inbox = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("cannot open instance inbox: {error}"))?;
    inbox
        .lock_exclusive()
        .map_err(|error| format!("cannot lock instance inbox: {error}"))?;
    let old_length = inbox
        .metadata()
        .map_err(|error| format!("cannot inspect instance inbox: {error}"))?
        .len();

    let needs_separator = if old_length == 0 {
        false
    } else {
        inbox
            .seek(SeekFrom::End(-1))
            .and_then(|_| {
                let mut last = [0];
                inbox.read_exact(&mut last).map(|()| last[0] != b'\n')
            })
            .map_err(|error| format!("cannot inspect instance inbox ending: {error}"))?
    };

    let added_length = u64::try_from(encoded.len())
        .unwrap_or(u64::MAX)
        .saturating_add(u64::from(needs_separator));
    if old_length.saturating_add(added_length) > MAX_INBOX_BYTES {
        return Err("instance request inbox exceeded its safety limit".to_owned());
    }

    if needs_separator {
        inbox
            .write_all(b"\n")
            .map_err(|error| format!("cannot separate partial instance request: {error}"))?;
    }
    inbox
        .write_all(&encoded)
        .and_then(|()| inbox.sync_data())
        .map_err(|error| format!("cannot forward instance request: {error}"))?;
    FileExt::unlock(&inbox).ok();
    Ok(())
}

impl WirePath {
    fn encode(path: PathBuf) -> Result<Self, String> {
        if path.to_str().is_some() {
            return Ok(Self::Legacy(path));
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt as _;
            Ok(Self::Native {
                format: NativePathFormat::UnixBytes,
                data: BASE64.encode(path.as_os_str().as_bytes()),
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt as _;
            let bytes = path
                .as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            Ok(Self::Native {
                format: NativePathFormat::WindowsUtf16Le,
                data: BASE64.encode(bytes),
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err("current platform cannot forward a non-UTF-8 path".to_owned())
        }
    }

    fn decode(self) -> Result<PathBuf, String> {
        match self {
            Self::Legacy(path) => Ok(path),
            Self::Native {
                format: NativePathFormat::UnixBytes,
                data,
            } => {
                #[cfg(unix)]
                {
                    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
                    let bytes = BASE64
                        .decode(data)
                        .map_err(|error| format!("invalid Unix path encoding: {error}"))?;
                    Ok(PathBuf::from(OsString::from_vec(bytes)))
                }
                #[cfg(not(unix))]
                {
                    let _ = data;
                    Err("Unix path cannot be opened on this platform".to_owned())
                }
            }
            Self::Native {
                format: NativePathFormat::WindowsUtf16Le,
                data,
            } => {
                #[cfg(windows)]
                {
                    use std::{ffi::OsString, os::windows::ffi::OsStringExt as _};
                    let bytes = BASE64
                        .decode(data)
                        .map_err(|error| format!("invalid Windows path encoding: {error}"))?;
                    if !bytes.len().is_multiple_of(2) {
                        return Err("invalid Windows UTF-16 path length".to_owned());
                    }
                    let wide = bytes
                        .chunks_exact(2)
                        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                        .collect::<Vec<_>>();
                    Ok(PathBuf::from(OsString::from_wide(&wide)))
                }
                #[cfg(not(windows))]
                {
                    let _ = data;
                    Err("Windows path cannot be opened on this platform".to_owned())
                }
            }
        }
    }
}

fn absolute_forwarded_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let paths = paths.iter().take(MAX_PATHS_PER_REQUEST);
    let current_directory = if paths.clone().any(|path| path.is_relative()) {
        Some(
            std::env::current_dir()
                .map_err(|error| format!("cannot resolve forwarded file paths: {error}"))?,
        )
    } else {
        None
    };

    Ok(paths
        .map(|path| match &current_directory {
            Some(directory) if path.is_relative() => directory.join(path),
            _ => path.clone(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn closing_primary_releases_lock_while_a_duplicate_handle_survives() {
        let directory = tempfile::tempdir().unwrap();
        let primary = match InstanceCoordinator::acquire_at(directory.path(), &[]).unwrap() {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };
        // Keep the open file description alive as a concurrently spawned child
        // can do between fork and exec, without a scheduling-dependent test.
        let inherited = primary.lock.try_clone().unwrap();
        let pending = directory.path().join("queued.md");
        assert!(matches!(
            InstanceCoordinator::acquire_at(directory.path(), std::slice::from_ref(&pending))
                .unwrap(),
            InstanceRole::Secondary
        ));
        drop(primary);
        let replacement = match InstanceCoordinator::acquire_at(directory.path(), &[]).unwrap() {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("a released primary must not receive new requests"),
        };
        assert_eq!(
            replacement
                .read_inbox(InboxRead::Take)
                .unwrap()
                .unwrap()
                .paths,
            [pending]
        );
        drop(inherited);
        let next = directory.path().join("next.md");
        assert!(matches!(
            InstanceCoordinator::acquire_at(directory.path(), std::slice::from_ref(&next)).unwrap(),
            InstanceRole::Secondary
        ));
        assert_eq!(
            replacement
                .read_inbox(InboxRead::Take)
                .unwrap()
                .unwrap()
                .paths,
            [next]
        );
        drop(replacement);
        assert!(matches!(
            InstanceCoordinator::acquire_at(directory.path(), &[]).unwrap(),
            InstanceRole::Primary(_)
        ));
    }

    #[test]
    fn forwards_files_to_the_primary_instance() {
        let directory = tempfile::tempdir().expect("temp directory");
        let mut primary = match InstanceCoordinator::acquire_at(directory.path(), &[])
            .expect("acquire primary")
        {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };
        let expected = vec![PathBuf::from("notes.md"), PathBuf::from("文档.markdown")];

        assert!(matches!(
            InstanceCoordinator::acquire_at(directory.path(), &expected).expect("forward request"),
            InstanceRole::Secondary
        ));
        primary.last_poll = Instant::now() - POLL_INTERVAL;
        let request = primary.poll().expect("poll request").expect("request");

        let current_directory = std::env::current_dir().expect("current directory");
        assert_eq!(
            request.paths,
            expected
                .iter()
                .map(|path| current_directory.join(path))
                .collect::<Vec<_>>()
        );
        assert!(request.paths.iter().all(|path| path.is_absolute()));
    }

    #[test]
    fn draining_two_valid_launches_keeps_all_160_paths_in_order() {
        let directory = tempfile::tempdir().expect("temp directory");
        let mut primary = match InstanceCoordinator::acquire_at(directory.path(), &[]).unwrap() {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };
        let first = (0..80)
            .map(|index| directory.path().join(format!("first-{index}.md")))
            .collect::<Vec<_>>();
        let second = (0..80)
            .map(|index| directory.path().join(format!("second-{index}.md")))
            .collect::<Vec<_>>();
        for paths in [&first, &second] {
            assert!(matches!(
                InstanceCoordinator::acquire_at(directory.path(), paths).unwrap(),
                InstanceRole::Secondary
            ));
        }
        let expected = first.into_iter().chain(second).collect::<Vec<_>>();
        // Previously read_inbox cleared all requests and silently dropped the final 32.
        assert_eq!(primary.poll().unwrap().unwrap().paths, expected);
        assert!(primary.read_inbox(InboxRead::Take).unwrap().is_none());
    }

    #[test]
    fn each_queued_launch_retains_its_own_path_limit() {
        let directory = tempfile::tempdir().expect("temp directory");
        let mut primary = match InstanceCoordinator::acquire_at(directory.path(), &[]).unwrap() {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };
        let paths = (0..MAX_PATHS_PER_REQUEST + 7)
            .map(|index| directory.path().join(format!("document-{index}.md")))
            .collect::<Vec<_>>();
        for _ in 0..2 {
            forward_request(&primary.inbox_path, &paths).unwrap();
        }
        let expected = paths[..MAX_PATHS_PER_REQUEST]
            .iter()
            .chain(&paths[..MAX_PATHS_PER_REQUEST])
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(primary.poll().unwrap().unwrap().paths, expected);
        assert!(primary.read_inbox(InboxRead::Take).unwrap().is_none());
    }

    #[test]
    fn oversized_wire_request_does_not_consume_the_next_requests_budget() {
        let directory = tempfile::tempdir().expect("temp directory");
        let mut primary = match InstanceCoordinator::acquire_at(directory.path(), &[]).unwrap() {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };
        let paths = (0..MAX_PATHS_PER_REQUEST + 3)
            .map(|index| directory.path().join(format!("wire-{index}.md")))
            .collect::<Vec<_>>();
        let mut encoded = serde_json::to_vec(&WireRequest {
            version: REQUEST_VERSION,
            paths: paths
                .iter()
                .cloned()
                .map(WirePath::encode)
                .collect::<Result<_, _>>()
                .unwrap(),
        })
        .unwrap();
        encoded.push(b'\n');
        fs::write(&primary.inbox_path, encoded).unwrap();
        let last = directory.path().join("next-request.md");
        forward_request(&primary.inbox_path, std::slice::from_ref(&last)).unwrap();
        let expected = paths[..MAX_PATHS_PER_REQUEST]
            .iter()
            .cloned()
            .chain(std::iter::once(last))
            .collect::<Vec<_>>();
        assert_eq!(primary.poll().unwrap().unwrap().paths, expected);
    }

    #[test]
    fn a_second_launch_without_files_still_requests_focus() {
        let directory = tempfile::tempdir().expect("temp directory");
        let mut primary = match InstanceCoordinator::acquire_at(directory.path(), &[])
            .expect("acquire primary")
        {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };

        InstanceCoordinator::acquire_at(directory.path(), &[]).expect("forward focus");
        primary.last_poll = Instant::now() - POLL_INTERVAL;

        assert_eq!(
            primary.poll().expect("poll request"),
            Some(OpenRequest::default())
        );
    }

    #[test]
    fn idle_inbox_checks_leave_absent_and_empty_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let InstanceRole::Primary(primary) =
            InstanceCoordinator::acquire_at(dir.path(), &[]).unwrap()
        else {
            panic!("missing primary")
        };
        for mode in [InboxRead::Peek, InboxRead::Take] {
            assert!(primary.read_inbox(mode).unwrap().is_none());
        }
        assert!(!primary.inbox_path.exists());
        let file = File::create(&primary.inbox_path).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        let before = file.metadata().unwrap().modified().unwrap();
        assert!(primary.read_inbox(InboxRead::Take).unwrap().is_none());
        assert_eq!(file.metadata().unwrap().modified().unwrap(), before);
    }

    #[test]
    fn peeking_before_restart_keeps_every_request_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let InstanceRole::Primary(mut primary) =
            InstanceCoordinator::acquire_at(dir.path(), &[]).unwrap()
        else {
            panic!("missing primary")
        };
        let first = dir.path().join("首篇.md");
        let second = dir.path().join("第二篇.md");
        forward_request(&primary.inbox_path, std::slice::from_ref(&first)).unwrap();
        assert_eq!(
            primary.peek().unwrap().unwrap().paths,
            std::slice::from_ref(&first)
        );
        forward_request(&primary.inbox_path, std::slice::from_ref(&second)).unwrap();
        drop(primary);
        let InstanceRole::Primary(mut resumed) =
            InstanceCoordinator::acquire_at(dir.path(), &[]).unwrap()
        else {
            panic!("lost primary")
        };
        assert_eq!(resumed.poll().unwrap().unwrap().paths, [first, second]);
        assert!(resumed.read_inbox(InboxRead::Take).unwrap().is_none());
    }

    #[test]
    fn busy_inbox_defers_the_read_until_the_writer_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let InstanceRole::Primary(primary) =
            InstanceCoordinator::acquire_at(dir.path(), &[]).unwrap()
        else {
            panic!("missing primary")
        };
        forward_request(&primary.inbox_path, &[]).unwrap();
        let writer = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&primary.inbox_path)
            .unwrap();
        writer.lock_exclusive().unwrap();
        // Release on timeout as well so a blocking-read regression fails
        // without hanging the entire suite.
        let (release, until) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let result = until.recv_timeout(Duration::from_secs(5));
            FileExt::unlock(&writer).unwrap();
            result
        });
        for mode in [InboxRead::Peek, InboxRead::Take] {
            assert!(primary.read_inbox(mode).unwrap().is_none());
        }
        release.send(()).unwrap();
        thread.join().unwrap().unwrap();
        assert_eq!(
            primary.read_inbox(InboxRead::Take).unwrap(),
            Some(OpenRequest::default())
        );
    }

    #[test]
    fn preserves_requests_that_existed_when_the_primary_started() {
        let directory = tempfile::tempdir().expect("temp directory");
        let inbox_path = directory.path().join("open-requests.jsonl");
        let expected = directory.path().join("pending.md");
        let mut encoded = serde_json::to_vec(&WireRequest {
            version: REQUEST_VERSION,
            paths: vec![WirePath::encode(expected.clone()).unwrap()],
        })
        .expect("serialize request");
        encoded.push(b'\n');
        fs::write(&inbox_path, encoded).expect("write pending request");

        let mut primary = match InstanceCoordinator::acquire_at(directory.path(), &[])
            .expect("acquire primary")
        {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };
        primary.last_poll = Instant::now() - POLL_INTERVAL;

        assert_eq!(
            primary.poll().expect("poll pending request"),
            Some(OpenRequest {
                paths: vec![expected]
            })
        );
    }

    #[test]
    fn malformed_and_partial_lines_do_not_poison_later_requests() {
        let directory = tempfile::tempdir().expect("temp directory");
        let mut primary = match InstanceCoordinator::acquire_at(directory.path(), &[])
            .expect("acquire primary")
        {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };
        fs::write(
            &primary.inbox_path,
            b"not JSON\n{\"version\":1,\"paths\":[\"unfinished",
        )
        .expect("write damaged inbox");

        let relative = PathBuf::from("forwarded-after-damage.md");
        assert!(matches!(
            InstanceCoordinator::acquire_at(directory.path(), std::slice::from_ref(&relative))
                .expect("forward request after partial line"),
            InstanceRole::Secondary
        ));
        primary.last_poll = Instant::now() - POLL_INTERVAL;

        let request = primary.poll().expect("poll request").expect("request");
        assert_eq!(
            request.paths,
            vec![
                std::env::current_dir()
                    .expect("current directory")
                    .join(relative)
            ]
        );
    }

    #[test]
    fn rejects_a_request_when_existing_and_new_bytes_exceed_the_limit() {
        let directory = tempfile::tempdir().expect("temp directory");
        let inbox_path = directory.path().join("open-requests.jsonl");
        let original = vec![b'x'; MAX_INBOX_BYTES as usize - 1];
        fs::write(&inbox_path, &original).expect("fill inbox");

        let error = forward_request(&inbox_path, &[]).expect_err("inbox must remain bounded");

        assert!(error.contains("safety limit"));
        assert_eq!(fs::read(inbox_path).expect("read inbox"), original);
    }

    #[cfg(unix)]
    #[test]
    fn forwards_non_utf8_unix_paths() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

        let directory = tempfile::tempdir().unwrap();
        let mut primary = match InstanceCoordinator::acquire_at(directory.path(), &[]).unwrap() {
            InstanceRole::Primary(primary) => primary,
            InstanceRole::Secondary => panic!("first instance must be primary"),
        };
        let relative = PathBuf::from(OsString::from_vec(b"draft-\xff.md".to_vec()));
        assert!(matches!(
            InstanceCoordinator::acquire_at(directory.path(), std::slice::from_ref(&relative))
                .unwrap(),
            InstanceRole::Secondary
        ));
        primary.last_poll = Instant::now() - POLL_INTERVAL;
        let request = primary.poll().unwrap().unwrap();
        assert_eq!(
            request.paths,
            vec![std::env::current_dir().unwrap().join(relative)]
        );
    }

    #[cfg(windows)]
    #[test]
    fn wire_paths_round_trip_unpaired_utf16() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt as _};

        let path = PathBuf::from(OsString::from_wide(&[b'x' as u16, 0xd800]));
        let encoded = WirePath::encode(path.clone()).unwrap();
        let json = serde_json::to_vec(&encoded).unwrap();
        let decoded: WirePath = serde_json::from_slice(&json).unwrap();
        assert_eq!(decoded.decode().unwrap(), path);
    }
}
