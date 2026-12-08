//! Identité d'application de Windows (AppUserModelID) du processus.
//!
//! Déclarée tout au début du lancement, avant toute fenêtre : Windows relie
//! alors la fenêtre, son bouton de la barre des tâches, le raccourci du menu
//! Démarrer (qui porte la même identité, voir `install::shortcut`) et les
//! notifications (`desk::system`, même valeur). Sans cela, un processus
//! lancé hors du raccourci reçoit une identité déduite de son chemin.

/// Déclare l'identité du processus. Rend vrai si Windows l'a acceptée ; faux
/// hors de Windows. Sans gravité en cas d'échec : Windows déduit l'identité.
pub fn declare() -> bool {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
        let id = HSTRING::from(crate::state::notify::APP_USER_MODEL_ID);
        // SAFETY: `id` est une chaîne UTF-16 terminée par zéro, vivante pendant
        // l'appel ; Windows en garde sa propre copie.
        unsafe { SetCurrentProcessExplicitAppUserModelID(&id) }.is_ok()
    }
    #[cfg(not(windows))]
    false
}

#[cfg(all(test, windows))]
mod tests {
    /// L'identité déclarée est celle des notifications, et Windows la relit telle quelle.
    #[test]
    fn declared_identity_is_read_back() {
        use windows::Win32::UI::Shell::GetCurrentProcessExplicitAppUserModelID;
        assert!(super::declare());
        // SAFETY: l'appel rend une chaîne allouée par COM, libérée ci-dessous.
        let read = unsafe { GetCurrentProcessExplicitAppUserModelID() }.unwrap();
        // SAFETY: chaîne UTF-16 terminée par zéro rendue par l'appel ci-dessus.
        let text = unsafe { read.to_string() }.unwrap();
        // SAFETY: allouée par `CoTaskMemAlloc`, libérée une seule fois.
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(read.0.cast())) };
        assert_eq!(text, crate::state::notify::APP_USER_MODEL_ID);
    }
}
