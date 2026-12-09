//! `req-gui`: graphical user interface for req (HLR-0018).
//!
//! The GUI is a client of `req_engine` like the CLI and the MCP server. It
//! computes nothing itself: every figure, list and trace comes from the
//! engine, which a worker thread owns ([`worker`]). The window shows the
//! latest [`worker::Snapshot`] ([`app`]).

pub mod app;
pub mod colours;
pub mod worker;

pub use app::ReqGuiApp;
