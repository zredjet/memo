//! macOS: Finder の「このアプリケーションで開く」と Dock へのドロップで渡されるファイルを受け取る（docs/DECISIONS.md D39）。
//!
//! OS は開くファイルを Apple Event で送り、AppKit はそれを NSApplication のデリゲートの `application:openURLs:` に渡す。
//! デリゲートは winit が置いたもの（`WinitApplicationDelegate`）で、ほかのものに替えると winit が止まる
//! （winit 0.30 はデリゲートが自分のものであることを確認して、違えばパニックする）。
//! winit のデリゲートはこのメソッドを持たないので、そのクラスにメソッドを 1 つ追加する。
//! 依存クレートを追加しないため（ユーザーの判断）、Objective-C のランタイムの関数を直接呼ぶ。
//!
//! アプリが動いていないときは、OS がアプリを起動してから送る。届くのは、ウィンドウを作る前のことがある
//! （`App::on_open_request` はウィンドウが無くても動く）。

use std::cell::RefCell;
use std::ffi::{CStr, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// Objective-C のオブジェクトとクラス。
type Id = *mut c_void;
/// Objective-C のセレクタ（メソッドの名前）。
type Sel = *const c_void;

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn object_getClass(object: Id) -> Id;
    /// 戻り値は BOOL（arm64 では bool、x86_64 では signed char。どちらも 1 バイトなので i8 で受ける）。
    fn class_addMethod(class: Id, name: Sel, imp: *const c_void, types: *const c_char) -> i8;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
    /// 呼ぶメソッドの型に合わせた関数ポインタにしてから呼ぶ（`send0`、`send1`）。
    fn objc_msgSend();
}

/// 受け取ったファイルの渡し先。
type OnOpen = Box<dyn Fn(Vec<PathBuf>)>;

thread_local! {
    /// `install` で置く。AppKit はメインスレッドでデリゲートを呼ぶ。
    static ON_OPEN: RefCell<Option<OnOpen>> = const { RefCell::new(None) };
}

/// 開くファイルを受け取り始める。`EventLoop` を作った後（winit がデリゲートを置いた後）、`run_app` の前に、
/// メインスレッドで 1 度だけ呼ぶ。受け取るたびに `on_open` を呼ぶ（ファイルの URL が 1 つも無くても呼ぶ）。
pub fn install(on_open: impl Fn(Vec<PathBuf>) + 'static) -> Result<(), &'static str> {
    ON_OPEN.with(|cell| *cell.borrow_mut() = Some(Box::new(on_open)));
    // SAFETY: メインスレッドから、AppKit のクラスとメソッドを、宣言どおりの型で呼ぶ。
    // `delegate` が返すものは自動解放されることがあるので、プールの中で扱う。
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let result = add_method();
        objc_autoreleasePoolPop(pool);
        result
    }
}

unsafe fn add_method() -> Result<(), &'static str> {
    unsafe {
        let app: Id = send0(
            objc_getClass(c"NSApplication".as_ptr()),
            c"sharedApplication",
        );
        let delegate: Id = send0(app, c"delegate");
        if delegate.is_null() {
            return Err("NSApplication にデリゲートがありません");
        }
        let imp: unsafe extern "C" fn(Id, Sel, Id, Id) = open_urls;
        // 型の記号: 戻り値なし（v）、self（@）、_cmd（:）、NSApplication（@）、NSArray<NSURL>（@）。
        let added = class_addMethod(
            object_getClass(delegate),
            sel(c"application:openURLs:"),
            imp as *const c_void,
            c"v@:@@".as_ptr(),
        );
        if added == 0 {
            return Err("デリゲートにはすでに application:openURLs: があります");
        }
    }
    Ok(())
}

/// `-[WinitApplicationDelegate application:openURLs:]`（追加したメソッド）。AppKit がメインスレッドで呼ぶ。
unsafe extern "C" fn open_urls(_this: Id, _cmd: Sel, _application: Id, urls: Id) {
    // SAFETY: AppKit が渡す `urls` は NSArray<NSURL>。
    let paths = unsafe { file_paths(urls) };
    ON_OPEN.with(|cell| {
        if let Some(on_open) = &*cell.borrow() {
            on_open(paths);
        }
    });
}

/// NSArray<NSURL> から、ファイルの URL をパスにして取り出す（ほかの URL は捨てる）。
unsafe fn file_paths(urls: Id) -> Vec<PathBuf> {
    if urls.is_null() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    unsafe {
        let count: usize = send0(urls, c"count");
        for index in 0..count {
            let url: Id = send1(urls, c"objectAtIndex:", index);
            if url.is_null() || send0::<i8>(url, c"isFileURL") == 0 {
                continue;
            }
            // 返る文字列は自動解放される。AppKit がこのメソッドを呼ぶときのプールが空になる前にコピーを取る。
            let path: *const c_char = send0(url, c"fileSystemRepresentation");
            if !path.is_null() {
                let bytes = CStr::from_ptr(path).to_bytes();
                paths.push(PathBuf::from(OsStr::from_bytes(bytes)));
            }
        }
    }
    paths
}

fn sel(name: &CStr) -> Sel {
    // SAFETY: 終端のある文字列を渡す。同じ名前なら同じセレクタが返る。
    unsafe { sel_registerName(name.as_ptr()) }
}

/// 引数の無いメソッドを呼ぶ。`R` は、そのメソッドの戻り値と同じ大きさと扱いの型にする。
/// arm64 では `objc_msgSend` を可変長引数の関数として呼べないので、メソッドの型の関数ポインタにして呼ぶ。
unsafe fn send0<R>(receiver: Id, selector: &CStr) -> R {
    unsafe {
        let function = std::mem::transmute::<
            unsafe extern "C" fn(),
            unsafe extern "C" fn(Id, Sel) -> R,
        >(objc_msgSend);
        function(receiver, sel(selector))
    }
}

/// 引数が 1 つのメソッドを呼ぶ（`send0` と同じ注意）。
unsafe fn send1<A, R>(receiver: Id, selector: &CStr, argument: A) -> R {
    unsafe {
        let function = std::mem::transmute::<
            unsafe extern "C" fn(),
            unsafe extern "C" fn(Id, Sel, A) -> R,
        >(objc_msgSend);
        function(receiver, sel(selector), argument)
    }
}
