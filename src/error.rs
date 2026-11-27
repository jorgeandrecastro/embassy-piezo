// Copyright (C) 2026 Jorge Andre Castro

//! Error types for the piezo driver.

/// Possible piezo driver errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiezoError {
    /// The timeout expired before a vibration was detected.
    Timeout,
    /// Reading or waiting on the GPIO pin failed.
    PinUnavailable,
}
