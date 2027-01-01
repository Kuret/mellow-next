//! Blocking, compared between engines. See README.md in this folder.
//!
//! Adapters fill in [`engines::Engine::filtered`]. Until then only the runs
//! without filtering work, which prove that every fixture can fail.
mod engines;
mod fixtures;
