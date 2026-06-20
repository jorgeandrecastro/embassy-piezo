// Copyright (C) 2026 Jorge Andre Castro
// GPL-2.0-or-later

//! Types d'erreur du driver Piezo.

/// Erreurs possibles du driver piézoélectrique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiezoError {
    /// Timeout atteint avant détection d'une vibration.
    Timeout,
    /// Pin non disponible ou mal configuré.
    PinUnavailable,
}