//! 二重起動の検出と、引数のファイルの受け渡し（docs/DECISIONS.md D28）。
//!
//! 保存先（セッションのディレクトリ）ごとに、動くプロセスは 1 つ。同じ保存先を 2 つのプロセスが書くと、
//! 同じタブのバックアップを互いに上書きして、未保存の本文を失うため。
//!
//! - どれが最初の起動かは、保存先の `lock` ファイルの排他ロックで決める（標準ライブラリの `File::try_lock`）。
//!   プロセスが落ちると OS がロックを外すので、古いロックは残らない。
//! - 2 つ目の起動は、引数のファイルを最初の起動へ送って終わる。送信経路は OS ごとに書く:
//!   macOS は保存先の Unix ソケット（標準ライブラリ）、Windows は名前付きパイプ（windows-sys）。
//! - 最初の起動は、待ち受け用のスレッドを 1 本持つ。普段は接続を待って寝ている。

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// 送る内容の先頭。別の形式のものを受け取らないように付ける。
const MAGIC: &[u8] = b"SHITAGAKI-OPEN 1\n";
/// これより大きいものは受け取らない。
const MAX_MESSAGE: usize = 1024 * 1024;
/// 最初の起動が待ち受けを始めるまで、2 つ目の起動が待つ時間。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

pub enum Instance {
    /// 最初の起動。保存先を使ってよい。持っている間、ロックを持ち続ける。
    Primary(Primary),
    /// すでに同じ保存先で動いているものがある。`forward` で引数を渡して終わる。
    Secondary,
}

pub struct Primary {
    root: PathBuf,
    _lock: File,
}

/// 保存先のロックを取る。`root` が無ければ作る。
pub fn acquire(root: &Path) -> io::Result<Instance> {
    fs::create_dir_all(root)?;
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(root.join("lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(Instance::Primary(Primary {
            root: root.to_path_buf(),
            _lock: lock,
        })),
        Err(TryLockError::WouldBlock) => Ok(Instance::Secondary),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

impl Primary {
    /// 2 つ目の起動からの通知を待ち受ける。届くたびに、待ち受けのスレッドで `on_open` を呼ぶ
    /// （ファイルが無くても呼ぶ。ウィンドウを前に出すため）。
    pub fn listen(&self, on_open: impl FnMut(Vec<PathBuf>) + Send + 'static) -> io::Result<()> {
        let listener = os::Listener::bind(&self.root)?;
        thread::Builder::new()
            .name("instance".into())
            .spawn(move || listener.serve(on_open))?;
        Ok(())
    }
}

/// 最初の起動へ `paths` を送る。相対パスは、この起動の作業ディレクトリから絶対パスにしてから送る。
/// 最初の起動が待ち受けを始める前なら、少し待って再試行する。
pub fn forward(root: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let paths: Vec<PathBuf> = paths
        .iter()
        .map(|path| std::path::absolute(path).unwrap_or_else(|_| path.clone()))
        .collect();
    let message = encode(&paths);
    let started = Instant::now();
    loop {
        match os::send(root, &message) {
            Ok(()) => return Ok(()),
            Err(error) if os::is_not_ready(&error) && started.elapsed() < CONNECT_TIMEOUT => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error),
        }
    }
}

/// 送る形: 先頭のマーカー、続けてファイルごとに「長さ（u32、リトルエンディアン）とパスのバイト列」。
fn encode(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for path in paths {
        let bytes = os::path_bytes(path);
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&bytes);
    }
    out
}

fn decode(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    let mut rest = bytes.strip_prefix(MAGIC)?;
    let mut paths = Vec::new();
    while !rest.is_empty() {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        if len > tail.len() {
            return None;
        }
        let (path, tail) = tail.split_at(len);
        paths.push(os::path_from_bytes(path)?);
        rest = tail;
    }
    Some(paths)
}

/// FNV-1a。保存先ごとに別の名前（Windows のパイプの名前、長いパスのときの Unix ソケット）を作るのに使う。
fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(unix)]
mod os {
    use std::io::{self, Read, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::{MAX_MESSAGE, decode, fnv1a};

    /// Unix ソケットのパスの長さの上限（macOS の `sun_path` は 104 バイト。終端の 1 バイトを引く）。
    const SOCKET_PATH_MAX: usize = 103;

    /// 保存先に置く。パスが長すぎてソケットを作れないときは、ユーザーごとの一時ディレクトリ（macOS の `$TMPDIR`）に、
    /// 保存先から作った名前で置く。
    fn socket_path(root: &Path) -> PathBuf {
        let path = root.join("instance.sock");
        if path.as_os_str().len() <= SOCKET_PATH_MAX {
            return path;
        }
        std::env::temp_dir().join(format!(
            "{}-{:016x}.sock",
            crate::paths::APP_NAME,
            fnv1a(root.as_os_str().as_bytes().iter().copied())
        ))
    }

    pub fn path_bytes(path: &Path) -> Vec<u8> {
        path.as_os_str().as_bytes().to_vec()
    }

    pub fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
    }

    pub struct Listener(UnixListener);

    impl Listener {
        pub fn bind(root: &Path) -> io::Result<Self> {
            let path = socket_path(root);
            // ロックを持っているので、残っているソケットは前のプロセスのもの。
            match std::fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            Ok(Self(UnixListener::bind(path)?))
        }

        pub fn serve(self, mut on_open: impl FnMut(Vec<PathBuf>)) {
            for stream in self.0.incoming() {
                let Ok(stream) = stream else { continue };
                // 何も送らずにつなぎっぱなしの相手で、待ち受けが止まらないようにする。
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut bytes = Vec::new();
                if stream
                    .take(MAX_MESSAGE as u64 + 1)
                    .read_to_end(&mut bytes)
                    .is_ok()
                    && bytes.len() <= MAX_MESSAGE
                    && let Some(paths) = decode(&bytes)
                {
                    on_open(paths);
                }
            }
        }
    }

    pub fn send(root: &Path, message: &[u8]) -> io::Result<()> {
        let mut stream = UnixStream::connect(socket_path(root))?;
        stream.write_all(message)?;
        stream.shutdown(std::net::Shutdown::Write)
    }

    /// 待ち受けがまだ始まっていない。
    pub fn is_not_ready(error: &io::Error) -> bool {
        matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        )
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::OsString;
    use std::io::{self, Write};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, ReadFile,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    use super::{MAX_MESSAGE, decode, fnv1a};

    /// パイプの名前は OS 全体で 1 つの名前空間にある。保存先のパスから作り、ユーザーごと・保存先ごとに分ける。
    fn pipe_name(root: &Path) -> String {
        let key = root.to_string_lossy().to_lowercase();
        format!(
            r"\\.\pipe\{}-{:016x}",
            crate::paths::APP_NAME,
            fnv1a(key.bytes())
        )
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub fn path_bytes(path: &Path) -> Vec<u8> {
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    pub fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
        let (pairs, rest) = bytes.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        Some(PathBuf::from(OsString::from_wide(&units)))
    }

    pub struct Listener(HANDLE);

    // HANDLE はポインタの形をしているだけで、どのスレッドからでも使える。待ち受けのスレッドへ渡す。
    unsafe impl Send for Listener {}

    impl Listener {
        pub fn bind(root: &Path) -> io::Result<Self> {
            let name = wide(&pipe_name(root));
            // FILE_FLAG_FIRST_PIPE_INSTANCE: 同じ名前のパイプを先に作られていたら失敗させる（なりすましを防ぐ）。
            let handle = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    0,
                    64 * 1024,
                    0,
                    std::ptr::null(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }

        /// 同じパイプを使い回して、1 つずつ受け取る。受け取っている間に来た相手は、少し待って再試行する（`is_not_ready`）。
        pub fn serve(self, mut on_open: impl FnMut(Vec<PathBuf>)) {
            loop {
                // 作った直後のパイプは、`ConnectNamedPipe` を呼ぶ前でも相手を受け付ける。呼ぶ前につながった相手は
                // ERROR_PIPE_CONNECTED、つないで書いて閉じるまで済ませた相手は ERROR_NO_DATA で通知される。
                // どちらも、書かれたものはパイプに残っているので読む（ERROR_NO_DATA を捨てていた。docs/M5-RESULTS.md「8」）。
                let connected = unsafe { ConnectNamedPipe(self.0, std::ptr::null_mut()) } != 0
                    || matches!(
                        unsafe { GetLastError() },
                        ERROR_PIPE_CONNECTED | ERROR_NO_DATA
                    );
                if connected {
                    if let Some(paths) = self.read_message().as_deref().and_then(decode) {
                        on_open(paths);
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                unsafe { DisconnectNamedPipe(self.0) };
            }
        }

        fn read_message(&self) -> Option<Vec<u8>> {
            let mut bytes = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(
                        self.0,
                        chunk.as_mut_ptr(),
                        chunk.len() as u32,
                        &mut read,
                        std::ptr::null_mut(),
                    )
                } != 0;
                if !ok {
                    // 相手が閉じた（書き終えた）。
                    return (unsafe { GetLastError() } == ERROR_BROKEN_PIPE).then_some(bytes);
                }
                if read == 0 {
                    return Some(bytes);
                }
                bytes.extend_from_slice(&chunk[..read as usize]);
                if bytes.len() > MAX_MESSAGE {
                    return None;
                }
            }
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn send(root: &Path, message: &[u8]) -> io::Result<()> {
        let mut pipe = std::fs::OpenOptions::new()
            .write(true)
            .open(pipe_name(root))?;
        // 2 つ目の起動は、ユーザーが起動したばかりなので前に出る権利を持っている。最初の起動に渡す。
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        pipe.write_all(message)
    }

    /// 待ち受けがまだ始まっていないか、ほかの相手から受け取っている最中。
    pub fn is_not_ready(error: &io::Error) -> bool {
        error.kind() == io::ErrorKind::NotFound
            || error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn temp_root(name: &str) -> PathBuf {
        // Unix ソケットのパスは 104 バイトまでなので、短くしておく。
        let dir = std::env::temp_dir().join(format!("mi-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn message_round_trips() {
        let paths = vec![
            PathBuf::from("/tmp/メモ.txt"),
            PathBuf::from("/tmp/space and\nnewline"),
            PathBuf::new(),
        ];
        assert_eq!(decode(&encode(&paths)), Some(paths));
        assert_eq!(decode(&encode(&[])), Some(vec![]));
    }

    #[test]
    fn malformed_messages_are_rejected() {
        assert_eq!(decode(b"hello"), None);
        let mut message = encode(&[PathBuf::from("/a")]);
        message.pop();
        assert_eq!(decode(&message), None, "途中で切れている");
        let mut message = MAGIC.to_vec();
        message.extend_from_slice(&[1, 0]);
        assert_eq!(decode(&message), None, "長さが途中で切れている");
    }

    #[test]
    fn only_one_primary_per_root() {
        let root = temp_root("lock");
        let first = acquire(&root).unwrap();
        assert!(matches!(first, Instance::Primary(_)));
        assert!(matches!(acquire(&root).unwrap(), Instance::Secondary));
        drop(first);
        assert!(matches!(acquire(&root).unwrap(), Instance::Primary(_)));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn forwards_paths_to_the_primary() {
        let root = temp_root("fwd");
        let Instance::Primary(primary) = acquire(&root).unwrap() else {
            panic!("最初の起動にならない");
        };
        let (tx, rx) = mpsc::channel();
        primary
            .listen(move |paths| tx.send(paths).unwrap())
            .unwrap();
        assert!(matches!(acquire(&root).unwrap(), Instance::Secondary));

        forward(&root, &[PathBuf::from("a.txt")]).unwrap();
        let received = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(received, [std::env::current_dir().unwrap().join("a.txt")]);

        // ファイルなし（前に出すだけ）も届く。続けて送っても 1 つずつ届く。
        // 絶対パスはそのまま届く（Windows では "/b" は絶対パスではないので、一時ディレクトリの下を使う）。
        let absolute = std::env::temp_dir().join("b.txt");
        forward(&root, &[]).unwrap();
        forward(&root, std::slice::from_ref(&absolute)).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Vec::<PathBuf>::new()
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), [absolute]);
        drop(primary);
        let _ = fs::remove_dir_all(&root);
    }

    /// エクスプローラーで複数のファイルを選んで「プログラムから開く」と、ファイルごとにプロセスが一度に起動する
    /// （docs/PLAN.md M5）。最初の起動が待ち受けを始める前から一斉に送り始めても、全部届く。
    #[test]
    fn many_forwards_at_once_all_arrive() {
        let root = temp_root("many");
        let Instance::Primary(primary) = acquire(&root).unwrap() else {
            panic!("最初の起動にならない");
        };
        let mut expected: Vec<PathBuf> = (0..15)
            .map(|i| std::env::temp_dir().join(format!("many-{i}.txt")))
            .collect();
        let senders: Vec<_> = expected
            .iter()
            .map(|path| {
                let (root, path) = (root.clone(), path.clone());
                thread::spawn(move || forward(&root, &[path]))
            })
            .collect();
        thread::sleep(Duration::from_millis(200));
        let (tx, rx) = mpsc::channel();
        primary
            .listen(move |paths| tx.send(paths).unwrap())
            .unwrap();
        for sender in senders {
            sender.join().unwrap().unwrap();
        }
        let mut received: Vec<PathBuf> = (0..expected.len())
            .flat_map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        received.sort();
        expected.sort();
        assert_eq!(received, expected);
        drop(primary);
        let _ = fs::remove_dir_all(&root);
    }

    /// 最初の起動が待ち受けの場所を作ってから受け取り始めるまでの間に、2 つ目の起動が「つなぐ・書く・閉じる」を済ませても届く。
    /// Windows では、この相手を `ConnectNamedPipe` が ERROR_NO_DATA で通知する（CI で 1 度落ちた。docs/M5-RESULTS.md「8」）。
    #[test]
    fn a_message_sent_before_serving_starts_arrives() {
        let root = temp_root("early");
        fs::create_dir_all(&root).unwrap();
        let listener = os::Listener::bind(&root).unwrap();
        let absolute = std::env::temp_dir().join("early.txt");
        forward(&root, std::slice::from_ref(&absolute)).unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || listener.serve(move |paths| tx.send(paths).unwrap()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), [absolute]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_long_root_still_works() {
        let mut root = temp_root("long");
        root.push("x".repeat(120));
        let Instance::Primary(primary) = acquire(&root).unwrap() else {
            panic!("最初の起動にならない");
        };
        let (tx, rx) = mpsc::channel();
        primary
            .listen(move |paths| tx.send(paths).unwrap())
            .unwrap();
        let absolute = std::env::temp_dir().join("c.txt");
        forward(&root, std::slice::from_ref(&absolute)).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), [absolute]);
        drop(primary);
        let _ = fs::remove_dir_all(temp_root("long"));
    }

    #[test]
    fn forwarding_without_a_primary_fails() {
        let root = temp_root("none");
        fs::create_dir_all(&root).unwrap();
        let started = Instant::now();
        assert!(forward(&root, &[]).is_err());
        assert!(started.elapsed() >= CONNECT_TIMEOUT);
        fs::remove_dir_all(&root).unwrap();
    }
}
