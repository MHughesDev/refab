//! Marlin over USB serial driver for the Refab bridge (ADR-0018).
//!
//! One printer brand behind the `PrinterDriver` trait, with its simulated
//! printer (a fake Marlin serial device). Depends on `refab-driver` only.
//!
//! Skeleton only (M0-01). The driver is added by M1-03.

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {
        assert_eq!(env!("CARGO_PKG_NAME"), "refab-driver-marlin-usb");
    }
}
