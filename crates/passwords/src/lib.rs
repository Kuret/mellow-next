#![forbid(unsafe_code)]

pub mod connector;
pub mod policy;

#[cfg(any(feature = "desktop", test))]
mod hints;

#[cfg(feature = "desktop")]
pub mod worker;
