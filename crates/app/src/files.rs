//! ファイルを開く・保存する・再読み込みする（docs/SPEC.md F2・F5・F9）。`App` のうち、ユーザーのファイルにかかわる部分。
//!
//! 文字コードの判定と変換、ファイルへの書き込みは `memo_core::charset`。ここは確認と、タブの状態の更新を受け持つ。

use std::fs::File;
use std::io::{self, Seek};
use std::path::{Path, PathBuf};

use cosmic_text::Attrs;
use memo_core::charset::{self, Detection};
use memo_core::paths::APP_NAME;
use memo_core::session::{Encoding, Eol, FileStamp, Source};
use rfd::{MessageButtons, MessageDialogResult, MessageLevel};

use crate::App;
use crate::doc;
use crate::menu::encoding_name;
use crate::store::Job;

/// これより大きいファイルは、開く前に確認する（Q6 → D36）。上限は設けない。
const LARGE_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// 開いたときのメモリの目安（本文の何倍か）。10MB で約 +41MB の実測から（docs/M0-RESULTS.md）。
const MEMORY_PER_TEXT_BYTE: u64 = 4;

/// 読んだファイル。
pub struct Opened {
    pub lines: doc::Lines,
    pub encoding: Encoding,
    /// 本文の改行の多いほう。改行が無ければ `None`。
    pub eol: Option<Eol>,
    pub confident: bool,
    pub lossy: bool,
    pub stamp: FileStamp,
}

/// ファイルを読む。`encoding` が無ければ判定する。
pub fn open_text(path: &Path, attrs: &Attrs, encoding: Option<Encoding>) -> io::Result<Opened> {
    let mut file = File::open(path)?;
    let stamp = charset::stamp_of(&file.metadata()?);
    let detection = match encoding {
        Some(encoding) => Detection {
            encoding,
            confident: true,
        },
        None => charset::detect(&mut file)?,
    };
    file.rewind()?;
    let (lines, summary) = doc::read_lines(&mut file, attrs, detection.encoding)?;
    Ok(Opened {
        lines,
        encoding: detection.encoding,
        eol: charset::dominant_eol(&summary),
        confident: detection.confident,
        lossy: summary.replaced_invalid,
        stamp,
    })
}

impl App {
    /// 「開く」のダイアログ（OS 標準。`rfd`）。
    pub(crate) fn open_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new();
        if let Some(window) = &self.window {
            dialog = dialog.set_parent(window.as_ref());
        }
        if let Some(dir) = self.active_dir() {
            dialog = dialog.set_directory(dir);
        }
        let Some(paths) = dialog.pick_files() else {
            return;
        };
        if let Some(index) = self.open_paths(paths) {
            self.activate(index);
        }
    }

    /// アクティブなタブのファイルがあるディレクトリ（ダイアログの最初の場所）。
    fn active_dir(&self) -> Option<PathBuf> {
        let path = self.tabs.get(self.active)?.path.as_ref()?;
        Some(path.parent()?.to_path_buf())
    }

    /// 大きなファイルを開く前に確認する（Q6 → D36）。小さいか、大きさが分からなければ確認せずに真。
    pub(crate) fn confirm_large(&self, path: &Path) -> bool {
        let Ok(metadata) = std::fs::metadata(path) else {
            return true;
        };
        let bytes = metadata.len();
        if bytes <= LARGE_FILE_BYTES {
            return true;
        }
        let mb = |bytes: u64| bytes.div_ceil(1024 * 1024);
        let name = path
            .file_name()
            .map_or_else(|| path.to_string_lossy(), |name| name.to_string_lossy());
        self.ask(
            MessageLevel::Warning,
            &format!(
                "「{name}」は {} MB あります。\n開くと、およそ {} MB のメモリを使います（目安）。開きますか？",
                mb(bytes),
                mb(bytes * MEMORY_PER_TEXT_BYTE)
            ),
            "開く",
            "やめる",
        )
    }

    /// アクティブなタブを保存する。`choose_path` が真か、無題のタブなら、保存先を聞く。保存したら真。
    pub(crate) fn save_active(&mut self, choose_path: bool) -> bool {
        let index = self.active;
        if self.tabs[index].doc.is_none() {
            self.prepare_active();
        }
        let Some(tab) = self.tabs.get(index) else {
            return false;
        };
        if tab.doc.is_none() {
            // 本文を読めていない（バックアップを読めなかった）。空で上書きしないよう、保存しない。
            self.alert(&format!(
                "「{}」の本文を読めていないので、保存できません。",
                tab.title
            ));
            return false;
        }
        let same_file = !choose_path && tab.path.is_some();
        if same_file && !tab.dirty && !tab.missing {
            return true;
        }
        let path = match (&tab.path, choose_path) {
            (Some(path), false) => path.clone(),
            _ => match self.ask_save_path(index) {
                Some(path) => path,
                None => return false,
            },
        };
        if !same_file
            && self
                .tabs
                .iter()
                .enumerate()
                .any(|(other, tab)| other != index && tab.path.as_ref() == Some(&path))
        {
            self.alert(&format!(
                "{} はほかのタブで開いています。そのタブを閉じてから保存してください。",
                path.display()
            ));
            return false;
        }

        let tab = &self.tabs[index];
        let (encoding, eol) = (tab.encoding, tab.eol);
        let doc = tab.doc.as_ref().expect("本文を読んである");
        // 書き始める前に確認する。表せない文字があれば、ファイルに触れない（黙って置き換えない。docs/SPEC.md F5）。
        if let Some((line, ch)) = doc.unencodable(encoding) {
            self.alert(&format!(
                "{} 行目の「{ch}」は {} で表せないので、保存できません。\n\
                 「ファイル → 文字コード」で UTF-8 などを選ぶか、その文字を消してください。",
                line + 1,
                encoding_name(encoding)
            ));
            return false;
        }
        if same_file
            && tab.lossy
            && !self.ask(
                MessageLevel::Warning,
                &format!(
                    "「{}」は、読めないバイトを「\u{fffd}」に置き換えて開いています。\n保存すると、元のバイトは失われます。保存しますか？",
                    tab.title
                ),
                "保存",
                "キャンセル",
            )
        {
            return false;
        }
        if same_file
            && let Some(known) = tab.file_stamp
            && let Ok(now) = charset::stamp(&path)
            && now != known
            && !self.ask(
                MessageLevel::Warning,
                &format!(
                    "「{}」は、開いた後にほかのアプリで変更されています。\n上書きすると、その変更は失われます。保存しますか？",
                    tab.title
                ),
                "上書き",
                "キャンセル",
            )
        {
            return false;
        }

        // 上書きの途中で落ちても本文が残るよう、先にバックアップを書き切る（Q9 → D34）。
        self.flush(Some(index));

        let tab = &mut self.tabs[index];
        let doc = tab.doc.as_mut().expect("本文を読んである");
        match doc.save(&path, encoding, eol) {
            Ok(stamp) => {
                doc.mark_clean();
                if tab.path.as_ref() != Some(&path) {
                    tab.title = crate::file_title(&path);
                    tab.path = Some(path);
                }
                tab.saved_encoding = encoding;
                tab.saved_eol = eol;
                tab.load_encoding = Some(encoding);
                tab.file_stamp = Some(stamp);
                tab.lossy = false;
                tab.missing = false;
                tab.external_seen = None;
                tab.dirty = false;
                tab.label = None;
                let remove = tab.autosave.cleaned().then(|| tab.id.clone());
                // session.json を書いてから、バックアップを消す（この順序。docs/ARCHITECTURE.md「書き込みの順序」）。
                self.save_session();
                if let Some(id) = remove {
                    self.send(Job::RemoveBackup(id));
                }
                self.sync_menu();
                self.request_redraw();
                true
            }
            Err(error) => {
                let title = tab.title.clone();
                self.alert(&format!(
                    "「{title}」を保存できませんでした。変更は残っています。\n{}\n{}",
                    path.display(),
                    save_error_reason(&error)
                ));
                false
            }
        }
    }

    /// 「名前を付けて保存」のダイアログ（OS 標準。同じ名前があれば、上書きしてよいかはダイアログが聞く）。
    fn ask_save_path(&self, index: usize) -> Option<PathBuf> {
        let tab = &self.tabs[index];
        let name = match &tab.path {
            Some(path) => crate::file_title(path),
            None => format!("{}.txt", tab.title),
        };
        let mut dialog = rfd::FileDialog::new().set_file_name(name);
        if let Some(window) = &self.window {
            dialog = dialog.set_parent(window.as_ref());
        }
        if let Some(dir) = tab
            .path
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .or_else(|| self.active_dir())
        {
            dialog = dialog.set_directory(dir);
        }
        dialog.save_file()
    }

    /// アクティブなタブを保存するときの文字コードか改行を変える（D35）。ファイルのタブは、変えたら未保存になる。
    pub(crate) fn set_format(&mut self, encoding: Option<Encoding>, eol: Option<Eol>) {
        let now_ms = self.now_ms();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if let Some(encoding) = encoding {
            tab.encoding = encoding;
        }
        if let Some(eol) = eol {
            tab.eol = eol;
        }
        if tab.doc.is_some() {
            // 未保存マークと自動保存を合わせる（バックアップと session.json に、新しい文字コードと改行が残る）。
            self.text_changed(self.active, now_ms);
        }
        self.save_session();
        self.sync_menu();
        self.request_redraw();
    }

    /// アクティブなタブのファイルを、文字コードを指定して再読み込みする。未保存の変更があれば、捨ててよいかを聞く。
    pub(crate) fn reopen(&mut self, encoding: Encoding) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if tab.path.is_none() {
            return;
        }
        if tab.dirty
            && !self.ask(
                MessageLevel::Warning,
                &format!(
                    "「{}」を {} で再読み込みすると、このタブの変更は失われます。再読み込みしますか？",
                    tab.title,
                    encoding_name(encoding)
                ),
                "再読み込みする",
                "キャンセル",
            )
        {
            return;
        }
        self.reload_active(Some(encoding));
    }

    /// アクティブなタブの本文を、ファイルから再読み込みする。`encoding` が無ければ再判定する。
    /// 未保存の変更は捨て、バックアップを消す。カーソルとスクロールの位置は、なるべく残す。
    fn reload_active(&mut self, encoding: Option<Encoding>) {
        let scale = self.scale();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let Some(path) = tab.path.clone() else { return };
        if let Some(doc) = tab.doc.take() {
            let mut position = doc.position();
            position.scroll_offset /= scale;
            tab.position = position;
        }
        tab.source = Source::File(path);
        tab.load_encoding = encoding;
        tab.missing = false;
        tab.external_seen = None;
        self.prepare_active();
        // 読んだ本文はファイルと同じ。前の変更のバックアップがあれば消す（session.json を書いてから）。
        let now_ms = self.now_ms();
        self.text_changed(self.active, now_ms);
        self.save_session();
        self.sync_menu();
        self.request_redraw();
    }

    /// アクティブなタブのファイルが、ほかのアプリで変えられていないかを確認する（docs/SPEC.md F9）。
    /// ウィンドウがアクティブになったときと、タブを切り替えたときに呼ぶ。
    pub(crate) fn check_external(&mut self) {
        let index = self.active;
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let (Some(path), Some(known), true) = (tab.path.clone(), tab.file_stamp, tab.doc.is_some())
        else {
            return;
        };
        match charset::stamp(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if tab.missing {
                    return;
                }
                // ファイルが消えた。本文はこのタブにしか無いので、未保存にしてバックアップへ書く（データを失わない）。
                let title = tab.title.clone();
                let tab = &mut self.tabs[index];
                tab.missing = true;
                if let Some(doc) = tab.doc.as_mut() {
                    doc.forget_clean();
                }
                let now_ms = self.now_ms();
                self.text_changed(index, now_ms);
                self.request_redraw();
                self.alert(&format!(
                    "「{title}」のファイルが見つかりません（移動したか、消されたようです）。\n{}\nタブの本文は残しています。保存すると、この場所に再作成します。",
                    path.display()
                ));
            }
            Err(error) => eprintln!("{}: {error}", path.display()),
            Ok(now) if now == known || tab.external_seen == Some(now) => {}
            Ok(now) => {
                if !tab.dirty {
                    // 未保存の変更が無ければ、黙って再読み込みする。
                    self.reload_active(None);
                    return;
                }
                let title = tab.title.clone();
                // 聞く前に、聞いているタブを描く（タブを切り替えた直後に聞くことがある）。
                self.redraw();
                // 既定のボタン（Return）は、本文を失わない「残す」。閉じたときも残す。
                let keep = self.choose(
                    MessageLevel::Warning,
                    &format!(
                        "「{title}」は、ほかのアプリで変更されました。\nこのタブの変更を残しますか？ 残さない場合は、ファイルの内容で再読み込みします（このタブの変更は失われます）。"
                    ),
                    "残す",
                    "再読み込みする",
                );
                if keep == Some(false) {
                    self.reload_active(None);
                } else {
                    // このタブの変更を残す。同じ変更について、もう聞かない。
                    // `file_stamp` は読んだときのままにして、保存するときに上書きしてよいかを聞く。
                    self.tabs[index].external_seen = Some(now);
                }
            }
        }
    }

    /// 本文を読んだ後に通知すること（判定に自信が無い、読めないバイトがあった。docs/SPEC.md F5）。
    pub(crate) fn notice_for(title: &str, opened: &Opened) -> Option<String> {
        let name = encoding_name(opened.encoding);
        if opened.lossy {
            Some(format!(
                "「{title}」を {name} として開きましたが、読めないバイトがあり、「\u{fffd}」に置き換えました。\n\
                 このまま保存すると、元のバイトは失われます。文字コードが違う場合は「ファイル → 文字コードを指定して再度開く」で選び直してください。"
            ))
        } else if !opened.confident {
            Some(format!(
                "「{title}」の文字コードをはっきり判定できませんでした。{name} として開いています。\n\
                 文字化けしている場合は「ファイル → 文字コードを指定して再度開く」で選び直してください。"
            ))
        } else {
            None
        }
    }

    /// メニューの文字コードと改行のチェックマークを、アクティブなタブに合わせる。
    pub(crate) fn sync_menu(&self) {
        if let (Some(menu), Some(tab)) = (&self.menu, self.tabs.get(self.active)) {
            menu.set_format(tab.encoding, tab.eol, tab.path.is_some());
        }
    }

    /// 「はい」か「いいえ」で答えられる問いを、2 つのボタンで聞く。1 つ目（`yes`）を選んだら真。閉じたら偽。
    pub(crate) fn ask(&self, level: MessageLevel, description: &str, yes: &str, no: &str) -> bool {
        self.choose(level, description, yes, no) == Some(true)
    }

    /// 2 つのボタンで聞く。1 つ目なら `Some(true)`、2 つ目なら `Some(false)`、閉じたら `None`。1 つ目が既定のボタン。
    ///
    /// macOS ではボタンに `yes` と `no` の名前を付ける。Windows（rfd の `MessageBoxW`）では名前を変えられないので、
    /// 「はい」「いいえ」にする（D32）。そのため `description` は、1 つ目を「はい」とする問いの形で書く。
    pub(crate) fn choose(
        &self,
        level: MessageLevel,
        description: &str,
        yes: &str,
        no: &str,
    ) -> Option<bool> {
        let buttons = if cfg!(windows) {
            MessageButtons::YesNo
        } else {
            MessageButtons::OkCancelCustom(yes.to_owned(), no.to_owned())
        };
        let mut dialog = rfd::MessageDialog::new()
            .set_level(level)
            .set_title(APP_NAME)
            .set_description(description)
            .set_buttons(buttons);
        if let Some(window) = &self.window {
            dialog = dialog.set_parent(window.as_ref());
        }
        match dialog.show() {
            MessageDialogResult::Ok | MessageDialogResult::Yes => Some(true),
            MessageDialogResult::No => Some(false),
            MessageDialogResult::Custom(label) if label == yes => Some(true),
            MessageDialogResult::Custom(label) if label == no => Some(false),
            _ => None,
        }
    }
}

/// 保存できなかった理由を、ユーザー向けのことばにする。よくあるものだけ言い換え、ほかは OS のことばのまま出す。
fn save_error_reason(error: &charset::SaveError) -> String {
    let charset::SaveError::Io(io_error) = error else {
        return error.to_string();
    };
    match io_error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => format!(
            "書き込みが許可されていません（読み取り専用のファイルか、権限がありません）。（{io_error}）"
        ),
        io::ErrorKind::NotFound => format!("保存先のフォルダが見つかりません。（{io_error}）"),
        io::ErrorKind::StorageFull => format!("ディスクに空きがありません。（{io_error}）"),
        _ => io_error.to_string(),
    }
}
