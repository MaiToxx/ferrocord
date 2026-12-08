//! Horloge de dernière entrée (clavier ou souris) de la session Windows,
//! pour le statut « inactif » automatique (`net::idle`), et état de
//! verrouillage de la session. Appels Win32 sans équivalent sûr dans `std` ni
//! dans les dépendances.

/// Valeur de l'horloge système (`GetTickCount`) à la dernière entrée de
/// l'utilisateur, toutes applications confondues. `None` hors de Windows ou
/// si le système refuse : pas de statut inactif automatique.
pub fn last_input_tick() -> Option<u32> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        // SAFETY: `info` est une structure valide, vivante pendant l'appel,
        // dont `cbSize` est renseigné comme l'exige l'API ; l'appel n'écrit
        // que dans cette structure.
        let ok = unsafe { GetLastInputInfo(&mut info) }.as_bool();
        ok.then_some(info.dwTime)
    }
    #[cfg(not(windows))]
    None
}

// Adapté de Serein (crates/platform/src/idle.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
/// La session Windows de l'utilisateur est-elle verrouillée (écran de
/// verrouillage) ? Faux hors de Windows ou si le système refuse de répondre :
/// sans réponse, on ne conclut pas à une absence. Un seul appel, sans
/// attente notable ; à lire hors du fil d'interface.
pub fn session_locked() -> bool {
    #[cfg(windows)]
    {
        use windows::core::PWSTR;
        use windows::Win32::System::RemoteDesktop::{WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK};
        let mut buffer = PWSTR::null();
        let mut len = 0u32;
        // SAFETY: l'appel remplit `buffer` d'une allocation du service WTS de
        // `len` octets ; elle n'est lue que si elle contient un `WTSINFOEXW`
        // entier (lecture non alignée, par prudence) et est toujours libérée.
        unsafe {
            if WTSQuerySessionInformationW(Some(WTS_CURRENT_SERVER_HANDLE), WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buffer, &mut len).is_err() || buffer.is_null() {
                return false;
            }
            let locked = len as usize >= std::mem::size_of::<WTSINFOEXW>() && {
                let info = buffer.0.cast::<WTSINFOEXW>().read_unaligned();
                info.Level == 1 && info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32
            };
            WTSFreeMemory(buffer.0.cast());
            locked
        }
    }
    #[cfg(not(windows))]
    false
}

#[cfg(all(test, windows))]
mod tests {
    /// L'appel répond sans planter ; la session de l'essai est ouverte
    /// (l'essai tourne dans la session de l'utilisateur, déverrouillée).
    #[test]
    fn session_locked_answers() {
        let _ = super::session_locked();
    }
}
