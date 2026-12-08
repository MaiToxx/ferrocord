//! Comptes : jeton enveloppé ([`Token`]), coffre à jetons ([`Vault`]),
//! migration de l'ancien fichier en clair ([`migrate`]) et fil des comptes
//! ([`AccountLink`]) qui fait tous les appels au coffre et au disque hors du
//! fil d'interface.
//!
//! La liste des comptes connus (identifiant, nom, empreinte d'avatar, jamais
//! le jeton) vit dans `settings.toml` (voir `crate::settings`).

mod link;
pub mod lock;
pub mod migrate;
pub mod token;
pub mod vault;

pub use link::{AccountLink, Act, Expect, LinkOptions, Reply, Started, SHUTDOWN_WAIT};
pub use lock::{lock_path, InstanceLock};
pub use migrate::{legacy_path, CopyLeft, FileMark, FileState, Finish, Migration, Survey, WipeCheck, WipeFailure};
pub use token::{Token, TokenError};
pub use vault::{Faults, MemoryVault, SystemVault, TimedVault, Vault, VaultError};

use std::fmt;

/// Nom d'un compte dans le coffre et dans `settings.toml` : l'identifiant
/// Discord du compte, ou `importe` pour le jeton venu de l'ancien fichier
/// (dont l'identité n'est connue qu'après READY).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AccountKey(String);

impl AccountKey {
    const IMPORTED: &'static str = "importe";

    /// Clé du jeton migré depuis l'ancien fichier.
    pub fn imported() -> Self {
        AccountKey(Self::IMPORTED.into())
    }

    /// Clé d'un compte validé par Discord.
    pub fn of_user(id: u64) -> Self {
        AccountKey(id.to_string())
    }

    /// Clé lue dans un fichier : `importe` ou un identifiant décimal.
    pub fn parse(s: &str) -> Option<Self> {
        let ok = s == Self::IMPORTED || (!s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u64>().is_ok());
        ok.then(|| AccountKey(s.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_imported(&self) -> bool {
        self.0 == Self::IMPORTED
    }
}

impl fmt::Display for AccountKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Ce que [`forget_all`] a fait.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Forgotten {
    /// Sessions de Ferrocord fermées chez Discord.
    pub revoked: usize,
    /// Entrées du coffre effacées.
    pub erased: usize,
    /// Entrées du coffre qui n'ont pas pu l'être.
    pub failed: usize,
}

/// Désinstallation avec effacement des données : les sessions que Ferrocord a lui-même ouvertes (code
/// QR) sont d'abord fermées chez Discord par `revoke`, avec le jeton du coffre ; puis toutes les
/// entrées du coffre des comptes connus de `settings` sont effacées. Un jeton collé n'est jamais
/// révoqué (il partage la session d'un autre client), seulement oublié.
pub fn forget_all(settings: &crate::settings::Settings, vault: &dyn Vault, revoke: &mut dyn FnMut(&Token)) -> Forgotten {
    let mut done = Forgotten::default();
    for a in settings.accounts.iter().filter(|a| a.own_session) {
        if let Ok(Some(token)) = vault.get(&a.key) {
            revoke(&token);
            done.revoked += 1;
        }
    }
    let mut keys: Vec<&AccountKey> = settings.accounts.iter().map(|a| &a.key).collect();
    for k in settings.last_account.iter().chain(settings.written.iter().map(|(k, _)| k)) {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    for k in keys {
        match vault.delete(k) {
            Ok(()) => done.erased += 1,
            Err(_) => done.failed += 1,
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Account, Settings};

    /// Seules les sessions de Ferrocord sont fermées chez Discord ; toutes les entrées des comptes connus partent.
    #[test]
    fn forgetting_everything_revokes_only_own_sessions_and_erases_every_entry() {
        let (own, pasted, written_only) = (AccountKey::of_user(1), AccountKey::of_user(2), AccountKey::of_user(3));
        let vault = MemoryVault::with([(own.clone(), Token::from("MTAx.QzR4-A.wq8Vtz-FAUX")), (pasted.clone(), Token::from("MTAx.Yp3K-B.zz5Lmn-FAUX")), (written_only.clone(), Token::from("MTAx.Hd2W-E.pk7Jqs-FAUX"))]);
        let settings = Settings {
            accounts: vec![Account { own_session: true, ..Account::new(own.clone()) }, Account::new(pasted.clone())],
            written: vec![(written_only.clone(), 5)],
            ..Settings::default()
        };
        let mut revoked = Vec::new();
        let done = forget_all(&settings, &vault, &mut |t| revoked.push(t.clone()));
        assert_eq!(revoked, [Token::from("MTAx.QzR4-A.wq8Vtz-FAUX")], "le jeton collé n'est jamais révoqué");
        assert_eq!(done, Forgotten { revoked: 1, erased: 3, failed: 0 });
        assert_eq!(vault.len(), 0);
        // Coffre en panne : rien n'est révoqué (jeton illisible), l'échec est compté.
        vault.set_faults(Faults { unavailable: true, ..Default::default() });
        let mut calls = 0;
        let done = forget_all(&settings, &vault, &mut |_| calls += 1);
        assert_eq!((calls, done.erased, done.failed), (0, 0, 3));
    }

    #[test]
    fn keys_are_ids_or_imported() {
        assert_eq!(AccountKey::parse("importe"), Some(AccountKey::imported()));
        assert_eq!(AccountKey::parse("1000000000000000001"), Some(AccountKey::of_user(1000000000000000001)));
        for bad in ["", "abc", "-1", "1.5", "99999999999999999999", "importé", "12 ", "../x"] {
            assert_eq!(AccountKey::parse(bad), None, "{bad:?}");
        }
    }
}
