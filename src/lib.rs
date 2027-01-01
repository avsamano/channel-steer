//! Sits between Jellyfin and Dispatcharr's HDHomeRun output. When someone opens a
//! channel showing the same broadcast as one already playing, it redirects them to
//! the active channel. Video never passes through it.
//! It can also repair the guide on its way to Jellyfin, and add channels
//! that list each live game once, put the channels in order, close streams that
//! Jellyfin left open, and use idle streams to check which channels work.

pub mod abandoned;
pub mod combined;
pub mod config;
pub mod copies;
pub mod digest;
pub mod dispatcharr;
pub mod doubts;
pub mod events;
pub mod export;
pub mod fingerprint;
pub mod guide;
pub mod jellyfin;
pub mod listing;
pub mod locals;
pub mod logs;
pub mod matcher;
pub mod order;
pub mod pages;
pub mod pairs;
pub mod probe;
pub mod quiet;
pub mod refresh;
pub mod scan;
pub mod settings;
pub mod sport;
pub mod steer;
pub mod teams;
pub mod trouble;
pub mod ui;
pub mod verify;
pub mod watch;
pub mod web;
pub mod zones;
