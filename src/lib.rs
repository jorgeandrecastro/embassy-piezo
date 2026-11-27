//! # hazard3-piezo
//!
//! Async `no_std` driver for a piezoelectric vibration sensor (DO).
//!
//! Compatible with pins implementing `embedded-hal` and
//! `embedded-hal-async`, including `hazard3-rp` pins on RP2350.
//!
//! ## Features
//! - Native async through the `embedded-hal-async` GPIO `Wait` trait
//! - Rising edge detection without polling (zero CPU while waiting)
//! - Event counting with a configurable timeout
//! - Configurable debouncing to filter electrical bounce
//! - Compatible with global inter-task signals
//! - Zero allocation, zero `unsafe`
//!
//! The default time backend is `hazard3-time`. For upstream Embassy,
//! disable default features and enable `time-upstream`. The application
//! must provide the corresponding time driver.
//!
//! ## Minimal example
//! ```rust,ignore
//! use hazard3_piezo::PiezoVibration;
//! // pin: an already configured async GPIO input
//! let mut piezo = PiezoVibration::new(pin);
//!
//! piezo.wait_for_vibration().await?;
//! let count = piezo.count();
//! ```
//!
//! ## Example with debouncing
//! ```rust,ignore
//! // Human impacts: ignore electrical bounce shorter than 100 ms
//! let mut piezo = PiezoVibration::new_with_debounce(pin, 100);
//!
//! let event = piezo.wait_for_vibration().await?;
//! defmt::info!("impact #{}", event.count);
//! ```

#![no_std]
#![forbid(unsafe_code)]

pub mod error;
pub mod signals;

pub use error::PiezoError;

#[cfg(all(feature = "time-hazard3", feature = "time-upstream"))]
compile_error!("Les features \"time-hazard3\" et \"time-upstream\" sont exclusives.");
#[cfg(not(any(feature = "time-hazard3", feature = "time-upstream")))]
compile_error!("Activer une feature temporelle : \"time-hazard3\" ou \"time-upstream\".");

#[cfg(feature = "time-upstream")]
use embassy_time as time_backend;
#[cfg(all(feature = "time-hazard3", not(feature = "time-upstream")))]
use time_hazard3_backend as time_backend;

use embedded_hal::digital::InputPin;
use embedded_hal_async::digital::Wait;
pub use time_backend::Duration;
use time_backend::{Timer, with_timeout};

/// Timestamped vibration event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibrationEvent {
    /// Number of vibrations detected since the driver was created.
    pub count: u32,
    /// `true` if the pin is currently high (vibration in progress).
    pub active: bool,
}

/// Driver for a piezoelectric vibration sensor (digital DO output).
///
/// The sensor's DO pin goes high when a vibration occurs.
/// Sensitivity can be adjusted with the module's potentiometer.
///
/// # Debounce
///
/// The `debounce_ms` parameter filters electrical bounce after a rising
/// edge: if the pin goes low before the delay ends, the event is
/// ignored and waiting starts again.
///
/// | `debounce_ms` | Use case                                         |
/// |---------------|--------------------------------------------------|
/// | `0`           | Disabled: every rising edge is counted          |
/// | `5`           | Basic electrical filtering                       |
/// | `100`         | Human impacts (taps, mechanical impacts)         |
///
/// ⚠ Do not exceed the physical signal duration: too high a value
/// would cause legitimate events to be missed.
pub struct PiezoVibration<P> {
    pin: P,
    count: u32,
    debounce_ms: u64,
}

impl<P: InputPin + Wait> PiezoVibration<P> {
    /// Creates a driver without debouncing (`debounce_ms = 0`).
    ///
    /// Every rising edge is counted immediately.
    ///
    /// # Arguments
    /// * `pin`: already configured async GPIO input (sensor DO).
    pub fn new(pin: P) -> Self {
        Self {
            pin,
            count: 0,
            debounce_ms: 0,
        }
    }

    /// Creates a driver with debouncing.
    ///
    /// After each rising edge, waits `debounce_ms` milliseconds before
    /// confirming the event. If the pin has gone low in the meantime (bounce),
    /// the event is silently ignored and waiting starts again.
    ///
    /// # Arguments
    /// * `pin`: already configured async GPIO input (sensor DO).
    /// * `debounce_ms`: confirmation delay in milliseconds (`0` = disabled).
    ///
    /// # Recommended values
    /// - `0`: capture everything: high frequency, continuous signals, tests
    /// - `5`: basic electrical filtering
    /// - `100`: discrete human impacts (taps, mechanical impacts)
    pub fn new_with_debounce(pin: P, debounce_ms: u64) -> Self {
        Self {
            pin,
            count: 0,
            debounce_ms,
        }
    }

    // Instantaneous reading
    /// `true` if a vibration is detected now, or a GPIO error.
    pub fn is_vibrating(&mut self) -> Result<bool, PiezoError> {
        self.pin.is_high().map_err(|_| PiezoError::PinUnavailable)
    }

    /// Number of vibrations counted since the driver was created.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// Resets the counter to zero.
    pub fn reset_count(&mut self) {
        self.count = 0;
    }

    /// Returns a snapshot of the current state, or a GPIO error.
    pub fn state(&mut self) -> Result<VibrationEvent, PiezoError> {
        Ok(VibrationEvent {
            count: self.count,
            active: self.is_vibrating()?,
        })
    }

    fn record_vibration(&mut self) -> Result<VibrationEvent, PiezoError> {
        let active = self.is_vibrating()?;
        self.count = self.count.saturating_add(1);
        Ok(VibrationEvent {
            count: self.count,
            active,
        })
    }

    // Asynchronous waiting

    /// Waits for the next rising edge (start of a vibration).
    ///
    /// Does not consume CPU while waiting.
    ///
    /// If `debounce_ms > 0`, confirms that the pin is still high after the
    /// delay before accepting the event. Bounces (the pin going low before the
    /// delay ends) are ignored and waiting automatically starts again.
    ///
    /// Increments the internal counter for each confirmed detection.
    /// Returns `PinUnavailable` if a GPIO read or wait fails.
    pub async fn wait_for_vibration(&mut self) -> Result<VibrationEvent, PiezoError> {
        loop {
            self.pin
                .wait_for_high()
                .await
                .map_err(|_| PiezoError::PinUnavailable)?;

            if self.debounce_ms > 0 {
                Timer::after(Duration::from_millis(self.debounce_ms)).await;
                // Bounce: the signal went low before the delay ended; ignore it.
                if !self.is_vibrating()? {
                    continue;
                }
            }

            return self.record_vibration();
        }
    }

    /// Waits for the next rising edge with a timeout.
    ///
    /// The timeout covers the entire detection, including the debounce
    /// delay: an impact detected at `t` ms must leave at least `debounce_ms`
    /// ms before the timeout expires to be confirmed.
    ///
    /// # Returns
    /// - `Ok(VibrationEvent)`: vibration detected within the timeout
    /// - `Err(PiezoError::Timeout)`: timeout expired without a confirmed vibration
    /// - `Err(PiezoError::PinUnavailable)`: GPIO error
    pub async fn wait_for_vibration_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<VibrationEvent, PiezoError> {
        with_timeout(timeout, async {
            loop {
                self.pin
                    .wait_for_high()
                    .await
                    .map_err(|_| PiezoError::PinUnavailable)?;

                if self.debounce_ms > 0 {
                    Timer::after(Duration::from_millis(self.debounce_ms)).await;
                    if !self.is_vibrating()? {
                        continue;
                    }
                }

                return Ok::<(), PiezoError>(());
            }
        })
        .await
        .map_err(|_| PiezoError::Timeout)??;

        self.record_vibration()
    }

    /// Waits for a vibration to end (falling edge).
    ///
    /// Useful for measuring an event's duration. Returns a GPIO error
    /// if waiting fails.
    pub async fn wait_for_silence(&mut self) -> Result<(), PiezoError> {
        self.pin
            .wait_for_low()
            .await
            .map_err(|_| PiezoError::PinUnavailable)
    }

    /// Waits for a vibration to end with a timeout.
    ///
    /// # Returns
    /// - `Ok(())`: silence reached within the timeout
    /// - `Err(PiezoError::Timeout)`: vibration still active after the timeout
    /// - `Err(PiezoError::PinUnavailable)`: GPIO error
    pub async fn wait_for_silence_timeout(&mut self, timeout: Duration) -> Result<(), PiezoError> {
        with_timeout(timeout, self.pin.wait_for_low())
            .await
            .map_err(|_| PiezoError::Timeout)?
            .map_err(|_| PiezoError::PinUnavailable)
    }

    // Counting over a time window

    /// Waits for a duration, then returns the change in the counter.
    ///
    /// # Example
    /// ```rust,ignore
    /// // Wait 2 seconds, then read the change in the counter.
    /// let n = piezo.count_during(Duration::from_secs(2)).await;
    /// ```
    ///
    /// This method does not detect vibrations itself. The mutable borrow
    /// prevents another task from modifying this driver while waiting.
    pub async fn count_during(&mut self, window: Duration) -> u32 {
        let start = self.count;
        Timer::after(window).await;
        self.count.saturating_sub(start)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::{
        cell::Cell,
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use embedded_hal::digital::{ErrorKind, ErrorType};
    use std::rc::Rc;
    use time_hazard3_backend::{Duration as MockDuration, MockDriver};

    #[derive(Default)]
    struct PinState {
        high: Cell<bool>,
        fail_read: Cell<bool>,
        fail_wait: Cell<bool>,
    }

    struct MockPin(Rc<PinState>);

    impl ErrorType for MockPin {
        type Error = ErrorKind;
    }

    impl InputPin for MockPin {
        fn is_high(&mut self) -> Result<bool, Self::Error> {
            if self.0.fail_read.get() {
                Err(ErrorKind::Other)
            } else {
                Ok(self.0.high.get())
            }
        }

        fn is_low(&mut self) -> Result<bool, Self::Error> {
            self.is_high().map(|high| !high)
        }
    }

    impl Wait for MockPin {
        async fn wait_for_high(&mut self) -> Result<(), Self::Error> {
            if self.0.fail_wait.get() {
                Err(ErrorKind::Other)
            } else {
                Ok(())
            }
        }

        async fn wait_for_low(&mut self) -> Result<(), Self::Error> {
            if self.0.fail_wait.get() {
                Err(ErrorKind::Other)
            } else {
                Ok(())
            }
        }

        async fn wait_for_rising_edge(&mut self) -> Result<(), Self::Error> {
            self.wait_for_high().await
        }
        async fn wait_for_falling_edge(&mut self) -> Result<(), Self::Error> {
            self.wait_for_low().await
        }
        async fn wait_for_any_edge(&mut self) -> Result<(), Self::Error> {
            self.wait_for_high().await
        }
    }

    #[test]
    fn debounce_and_timeouts() {
        let clock = MockDriver::get();
        clock.reset();
        let state = Rc::new(PinState::default());
        state.high.set(true);
        let mut piezo = PiezoVibration::new_with_debounce(MockPin(state.clone()), 10);
        let mut cx = Context::from_waker(Waker::noop());

        {
            let mut detection = pin!(piezo.wait_for_vibration_timeout(Duration::from_millis(5)));
            assert!(detection.as_mut().poll(&mut cx).is_pending());
            clock.advance(MockDuration::from_millis(5));
            assert_eq!(
                detection.as_mut().poll(&mut cx),
                Poll::Ready(Err(PiezoError::Timeout))
            );
        }
        assert_eq!(piezo.count(), 0);
        {
            let mut detection = pin!(piezo.wait_for_vibration_timeout(Duration::from_millis(30)));
            assert!(detection.as_mut().poll(&mut cx).is_pending());
            state.high.set(false);
            clock.advance(MockDuration::from_millis(10));
            assert!(detection.as_mut().poll(&mut cx).is_pending());
            state.high.set(true);
            clock.advance(MockDuration::from_millis(10));
            assert_eq!(
                detection.as_mut().poll(&mut cx),
                Poll::Ready(Ok(VibrationEvent {
                    count: 1,
                    active: true
                }))
            );
        }
        assert_eq!(piezo.count(), 1);
        state.fail_wait.set(true);
        assert_eq!(
            pin!(piezo.wait_for_vibration_timeout(Duration::from_secs(1)))
                .as_mut()
                .poll(&mut cx),
            Poll::Ready(Err(PiezoError::PinUnavailable))
        );
        assert_eq!(
            pin!(piezo.wait_for_silence_timeout(Duration::from_secs(1)))
                .as_mut()
                .poll(&mut cx),
            Poll::Ready(Err(PiezoError::PinUnavailable))
        );
    }

    #[test]
    fn gpio_errors_are_reported() {
        let state = Rc::new(PinState::default());
        let mut piezo = PiezoVibration::new(MockPin(state.clone()));
        let mut cx = Context::from_waker(Waker::noop());

        state.fail_read.set(true);
        assert_eq!(piezo.is_vibrating(), Err(PiezoError::PinUnavailable));
        assert_eq!(piezo.state(), Err(PiezoError::PinUnavailable));
        assert_eq!(
            pin!(piezo.wait_for_vibration()).as_mut().poll(&mut cx),
            Poll::Ready(Err(PiezoError::PinUnavailable))
        );
        assert_eq!(piezo.count(), 0);
        state.fail_read.set(false);
        state.fail_wait.set(true);
        assert_eq!(
            pin!(piezo.wait_for_vibration()).as_mut().poll(&mut cx),
            Poll::Ready(Err(PiezoError::PinUnavailable))
        );
        assert_eq!(
            pin!(piezo.wait_for_silence()).as_mut().poll(&mut cx),
            Poll::Ready(Err(PiezoError::PinUnavailable))
        );
        assert_eq!(piezo.count(), 0);
    }
}
