//! 画面に依存しないロジック。winit / softbuffer / cosmic-text をここに持ち込まない（CLAUDE.md 参照）。

pub mod atomic;
pub mod autosave;
pub mod charset;
pub mod history;
pub mod instance;
pub mod paths;
pub mod search;
pub mod select;
pub mod session;
pub mod textfile;
