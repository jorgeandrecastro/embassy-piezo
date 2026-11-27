// Copyright (C) 2026 Jorge Andre Castro

//! Global async signals for sharing piezo events.

#![forbid(unsafe_code)]

use sync_hazard3::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};

/// Signal to be published by the application when a vibration is detected.
/// The `u32` value is a cumulative event count.
pub static VIBRATION_SIGNAL: Signal<CriticalSectionRawMutex, u32> = Signal::new();
