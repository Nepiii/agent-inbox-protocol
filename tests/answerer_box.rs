//! The closed box around the answerer (Decision 017, layer 2), proved with the real program
//! and the real launcher: on Linux bubblewrap and the answerer's own filters
//! (`answerer_box/linux.rs`), on macOS Seatbelt on a validated version
//! (`answerer_box/macos.rs`). One suite on both systems, each running its own tests.
#![cfg(any(target_os = "linux", target_os = "macos"))]

#[cfg(target_os = "linux")]
#[path = "answerer_box/linux.rs"]
mod linux;
#[cfg(target_os = "macos")]
#[path = "answerer_box/macos.rs"]
mod macos;
