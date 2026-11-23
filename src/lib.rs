//! UnForge: a thorough uninstaller for Windows.
//!
//! The logic lives in this library so that it can be unit-tested; `main.rs`
//! only parses the command line and opens the window.
pub mod appx;
pub mod backup;
pub mod demo;
pub mod env;
pub mod export;
pub mod extensions;
pub mod flow;
pub mod icons;
pub mod lnk;
pub mod matcher;
pub mod model;
pub mod parse;
pub mod programs;
pub mod reg;
pub mod remove;
pub mod runner;
pub mod scan;
pub mod selftest;
pub mod settings;
pub mod snapshot;
pub mod startup;
pub mod sys;
pub mod ui;
pub mod util;
