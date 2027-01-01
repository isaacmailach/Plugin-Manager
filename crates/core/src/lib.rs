//! Everything the plugin manager does, without any user interface.
//!
//! Rule that must never be broken: this crate only *reads* plugin files. It never
//! loads or runs them, which is what keeps licence pop-ups (iLok and others) away.

pub mod clap;
pub mod elevate;
pub mod folders;
pub mod format;
pub mod instance;
pub mod lv2;
pub mod manifest;
pub mod metadata;
pub mod model;
pub mod names;
pub mod ops;
pub mod perms;
pub mod recycle;
pub mod scan;
pub mod signature;
pub mod store;
pub mod update;

pub use format::Format;
pub use model::*;
