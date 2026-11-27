# hazard3-piezo

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20or%20Apache--2.0-blue.svg)](https://opensource.org/licenses/MIT)

**Async `no_std` driver for a piezoelectric vibration sensor (digital DO output), for Hazard3 and `embedded-hal`-compatible GPIOs.**

native async, zero allocation, zero `unsafe`, detection without polling.

---

## ⚡ Features

- `#![forbid(unsafe_code)]`: safety enforced at compile time
- Rising edge detection **without polling**: zero CPU while waiting
- Configurable debouncing to filter electrical bounce
- Event counting with `saturating_add` (no panic on overflow)
- Configurable timeouts when waiting for vibration and silence
- Typed state snapshot `VibrationEvent { count, active }`
- Global inter-task `VIBRATION_SIGNAL` (interrupt-safe)
- Zero allocation, pure bare metal

---

## 📦 Installation

```toml
[dependencies]
hazard3-piezo = "0.3.0"
hazard3-rp = { version = "0.2.1", features = ["rp235xa", "time-driver", "critical-section-impl"] }
```

The default backend uses `hazard3-time` and the Hazard3 time driver
provided by `hazard3-rp` with its `time-driver` feature. The application must
initialize the HAL and provide an executor and a critical section
implementation suited to the target.

For the official Embassy backend, select instead:

```toml
hazard3-piezo = { version = "0.3.0", default-features = false, features = ["time-upstream"] }
```

The selected backend requires a compatible time driver and executor. The two
time features are mutually exclusive. Use `hazard3_piezo::Duration` to
get the type corresponding to the selected backend.

The migration changes the API: `PiezoVibration` is generic over the pin;
GPIO operations return a `Result`, and `is_vibrating` and `state`
require mutable access.

---

## 🔴 Wiring

| Module pin    | Connection | Note                                |
|---------------|-----------|--------------------------------------|
| VCC           | 3.3V      |                                      |
| GND           | Ground    |                                      |
| DO            | GPIOx     | Digital output: high = vibration     |
| AO            | —         | Analog output (not used here)        |

> **Sensitivity**: adjustable using the blue potentiometer on the module.
> If the pin stays high permanently, turn the potentiometer clockwise.
>
> Check the functions and availability of the selected pin on your board.

---

## 🚀 Usage

### Initializing the driver on RP2350

```rust,ignore
// The Rust crate name for hazard3-rp is embassy_rp.
use embassy_rp::{bind_interrupts, gpio::{self, Input, Pull}, peripherals};
use hazard3_piezo::PiezoVibration;

bind_interrupts!(struct Irqs {
    IO_IRQ_BANK0 => gpio::InterruptHandler<peripherals::PIN_7>;
});

let p = embassy_rp::init(Default::default());
let pin = Input::new_async(p.PIN_7, Irqs, Pull::Down);
let mut piezo = PiezoVibration::new_with_debounce(pin, 12);
// Or use PiezoVibration::new(pin) to disable debouncing.
```

### Debouncing: practical guide

After each rising edge, the driver waits `debounce_ms` milliseconds and
checks that the pin is still high. If the signal has gone low in the meantime
(electrical bounce), the event is ignored and waiting starts again without
incrementing the counter.

| `debounce_ms` | Use case                                      |
|---------------|-----------------------------------------------|
| `0`           | Disabled: every rising edge is counted       |
| `5–10`        | Light electrical filtering (risk of double-counting) |
| **`12`**      | **Reference value validated on a generic piezo DO module — exactly 1 count per tap** |
| `15–30`       | Acceptable range depending on the module; recalibrate if needed |
| `100`         | Slow impacts / damped mechanical impacts      |

> ⚠ **Each piezo module has a different pulse duration** — 12ms is the
> value validated for the reference module used during development
> of this crate, but it is a starting point to recalibrate for your own
> module if needed.
>
> **Recommended calibration method** (binary search):
> 1. Start at `5ms`. If each tap counts +2 or more → the debounce is too short.
> 2. Increase to `30ms`. If no vibration is detected → too long.
> 3. Narrow the interval until you get exactly **+1 per physical tap**.
> 4. **12ms** gave an exact result (1 tap = +1) on the test hardware —
>    start with this value before recalibrating if necessary.

### Waiting for a vibration (async blocking)

```rust
// Suspend the task until the next confirmed rising edge: zero CPU while waiting
let event = piezo.wait_for_vibration().await?;
// event.count  : u32 : total number of vibrations since startup
// event.active : bool : pin still high at this instant
```

### ⚠️ Avoiding double-counting in a continuous loop

If you call `wait_for_vibration()` repeatedly in a loop without
rearming, and the pin stays electrically high a little longer than
expected (sensor mechanical resonance, noise), the driver can retrigger
several times for a single physical impact. **Wait for the signal to go low**
before listening again:

```rust
use hazard3_piezo::{signals::VIBRATION_SIGNAL, Duration, PiezoVibration};
use embassy_rp::{gpio::Input, mode::Async};

async fn piezo_monitor_task(mut piezo: PiezoVibration<Input<'static, Async>>) -> Result<(), hazard3_piezo::PiezoError> {
    loop {
        let event = piezo.wait_for_vibration().await?;
        VIBRATION_SIGNAL.signal(event.count);

        // Rearm detection only after the pin goes low,
        // with a safety timeout to avoid getting stuck
        // if the sensor stays electrically high for an abnormally long time.
        match piezo.wait_for_silence_timeout(Duration::from_millis(200)).await {
            Ok(()) | Err(hazard3_piezo::PiezoError::Timeout) => {}
            Err(error) => return Err(error),
        }
    }
}
```

### With a timeout

```rust
use hazard3_piezo::{Duration, PiezoError};

match piezo.wait_for_vibration_timeout(Duration::from_secs(5)).await {
    Ok(event) => {
        // Vibration detected within 5 seconds
        // event.count and event.active are available
    }
    Err(PiezoError::Timeout) => {
        // No vibration for 5 seconds — sensor may be disconnected
    }
    Err(PiezoError::PinUnavailable) => {
        // Pin misconfigured
    }
}
```

> The timeout covers the entire detection, including the debounce delay.
> Example: with `timeout = 200 ms` and `debounce_ms = 100`, an impact at
> 150 ms leaves 50 ms for confirmation: if the timeout expires, `Timeout` is returned.

### Waiting for a vibration to end

```rust
// Wait for the pin to go low (end of the pulse)
piezo.wait_for_silence().await?;

// With a timeout (recommended in practice; see the double-counting section above)
match piezo.wait_for_silence_timeout(Duration::from_millis(200)).await {
    Ok(())                   => { /* silence reached */ }
    Err(PiezoError::Timeout) => { /* vibration still active */ }
    _                        => {}
}
```

### Instantaneous reading

```rust
if piezo.is_vibrating()? {
    // high at this instant
}

let state = piezo.state()?;
// state.count  : u32
// state.active : bool

let n = piezo.count();
piezo.reset_count();
```

> 💡 **Hardware debugging tip**: if you are unsure whether the wiring or sensor
> works before testing edge detection, add a temporary polling task
> that logs `is_vibrating()?` every 500ms. This confirms that the physical
> signal changes when you tap, independently of the debounce/edge-detection
> logic.

### Counting over a time window

```rust
use hazard3_piezo::Duration;

// Wait 2 seconds, then read the change in the counter.
// This method does not detect vibrations itself.
let hits = piezo.count_during(Duration::from_secs(2)).await;
```

The counter belongs to the driver, and the mutable borrow prevents another task
from calling its methods simultaneously: this method therefore cannot count
new vibrations while waiting. To count over a window, perform detection in
a separate task and share its result instead.

---

## 📡 Global signals

`VIBRATION_SIGNAL` publishes the `u32` counter for each vibration.
Safe to use from interrupts (`CriticalSectionRawMutex`).

```rust
use hazard3_piezo::signals::VIBRATION_SIGNAL;

// Producer task
let event = piezo.wait_for_vibration().await?;
VIBRATION_SIGNAL.signal(event.count);

// Consumer task (logger, LED, radio, OLED…)
async fn alert_task() {
    loop {
        let count = VIBRATION_SIGNAL.wait().await;
        // React to vibration number `count`
    }
}
```

> The signal publishes a `u32` (counter), not a `bool`: the consumer task
> can detect missed events between two `wait()` calls.

---

## 🏗️ Project structure
hazard3-piezo/

├── Cargo.toml

└── src/

├── lib.rs       ← Main driver, VibrationEvent, PiezoVibration

├── error.rs     ← PiezoError (Timeout, PinUnavailable)

└── signals.rs   ← VIBRATION_SIGNAL (CriticalSectionRawMutex)

---

## 📋 Public API: quick reference

### `PiezoVibration`

| Method | Async | Description |
|---------|-------|-------------|
| `PiezoVibration::new(pin)` | — | Creates the driver without debouncing |
| `PiezoVibration::new_with_debounce(pin, ms)` | — | Creates the driver with debouncing |
| `wait_for_vibration()` | ✅ | Waits for a confirmed vibration or returns a GPIO error |
| `wait_for_vibration_timeout(d)` | ✅ | Same with timeout → `Result<VibrationEvent, PiezoError>` |
| `wait_for_silence()` | ✅ | Waits for the falling edge |
| `wait_for_silence_timeout(d)` | ✅ | Same with timeout → `Result<(), PiezoError>` |
| `count_during(window)` | ✅ | Waits, then reads the change in the counter (without detecting vibrations) |
| `is_vibrating()` | — | Instantaneous pin reading → `Result<bool, PiezoError>` |
| `count()` | — | Cumulative counter since startup |
| `reset_count()` | — | Resets the counter to zero |
| `state()` | — | `VibrationEvent { count, active }` snapshot or GPIO error |

### `VibrationEvent`

| Field | Type | Description |
|-------|------|-------------|
| `count` | `u32` | Cumulative vibrations (never panics: `saturating_add`) |
| `active` | `bool` | Pin high at the time of reading |

### `PiezoError`

| Variant | Cause |
|---------|-------|
| `Timeout` | Timeout expired without an event |
| `PinUnavailable` | GPIO read or wait error |

---

## 🐞 Quick troubleshooting

| Symptom | Likely cause | Solution |
|---|---|---|
| Starting from scratch and unsure where to begin | — | Try `12ms` first (validated reference value), then adjust if needed |
| Nothing ever happens, even when tapping hard | Incorrect DO/GPIO wiring or missing power | Check VCC/GND/DO; test by polling `is_vibrating()` |
| `is_vibrating()` always stays `false` when tapping | Potentiometer sensitivity too low | Turn the blue potentiometer clockwise |
| Each tap counts +2 or more | Debounce too short for this module | Increase `debounce_ms` (try 15-30ms) |
| No detections after increasing the debounce | Debounce too long, pulse filtered out | Reduce gradually (binary search) |
| Counter increases rapidly without touching the sensor | Loop without rearming + pin stayed high | Add `wait_for_silence_timeout()` after each detection |

---

## 🛡️ License

Licensed under either of:

    MIT license (http://opensource.org/licenses/MIT)

    Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0)

at your option.

## 🦅 About

Developed by Jorge Andre Castro.