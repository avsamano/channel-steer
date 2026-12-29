//! Sits between Jellyfin and Dispatcharr's HDHomeRun output. When someone opens a
//! channel showing the same broadcast as one already playing, it redirects them to
//! the active channel. Video never passes through it.

pub mod config;
pub mod dispatcharr;
pub mod fingerprint;
pub mod listing;
pub mod matcher;
pub mod quiet;
pub mod scan;
pub mod steer;
pub mod teams;
pub mod verify;
pub mod web;
