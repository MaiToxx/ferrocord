//! Carte d'un code cadeau, en lecture seule (lot L47) : le nom du cadeau, son
//! état (déjà utilisé, expiré, encore valable) et qui l'offre, lus par
//! `GET /entitlements/gift-codes/{code}` quand on ouvre un lien cadeau.
//!
//! Source : docs.discord.food, resources/entitlement, « Get Gift Code » et
//! « Gift Code Object ». Rien n'est jamais accepté ni acheté par Ferrocord :
//! « Accepter » ouvre Discord dans le navigateur, où l'on confirme (et où
//! Discord demande son captcha, ses moyens de paiement).
//!
//! Une seule carte à la fois ; une demande par code ouvert.

use super::event::Cmd;
use super::usersettings::Remote;
use super::{Problem, Store};

/// Longueur d'un code cadeau acceptée (ceux de Discord en font 16 à 24).
pub const MAX_CODE: usize = 32;

/// Code cadeau bien formé : lettres et chiffres seulement, longueur raisonnable.
pub fn valid_code(code: &str) -> bool {
    (2..=MAX_CODE).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Ce que Discord dit d'un code cadeau.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gift {
    /// Nom du produit offert (`store_listing.sku.name`, sinon `subscription_plan.name`) ; vide si Discord ne le joint pas.
    pub name: String,
    /// Nom de la personne qui l'offre, si Discord le donne.
    pub from: String,
    pub uses: u64,
    pub max_uses: u64,
    /// Fin de validité, en millisecondes depuis 1970.
    pub expires_ms: Option<i64>,
    /// Déjà utilisé par ce compte (`redeemed`).
    pub redeemed: bool,
}

/// État d'un cadeau à un instant donné.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Available,
    /// Utilisé (par ce compte, ou au maximum de ses utilisations).
    Used,
    Expired,
}

impl Gift {
    pub fn standing(&self, now_ms: i64) -> Standing {
        if self.redeemed || (self.max_uses > 0 && self.uses >= self.max_uses) {
            Standing::Used
        } else if self.expires_ms.is_some_and(|e| e <= now_ms) {
            Standing::Expired
        } else {
            Standing::Available
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GiftCmd {
    Lookup(String),
}

#[derive(Debug)]
pub enum GiftEvent {
    Looked { code: String, result: Result<Gift, Problem> },
}

/// La carte ouverte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GiftCard {
    pub code: String,
    pub gift: Remote<Gift>,
}

#[derive(Default)]
pub struct Gifts {
    pub card: Option<GiftCard>,
}

impl Gifts {
    pub fn clear(&mut self) {
        *self = Gifts::default();
    }
}

impl Store {
    /// Lien cadeau ouvert : la carte s'affiche à l'instant (« Chargement »), la lecture part.
    /// Un code mal formé n'ouvre rien.
    pub fn gift_open(&mut self, code: &str) {
        if !valid_code(code) {
            return;
        }
        if self.gift.card.as_ref().is_some_and(|c| c.code == code && matches!(c.gift, Remote::Loading)) {
            return;
        }
        self.gift.card = Some(GiftCard { code: code.to_string(), gift: Remote::Loading });
        self.push_command(Cmd::Gift(GiftCmd::Lookup(code.to_string())));
    }

    pub fn gift_close(&mut self) {
        self.gift.card = None;
    }

    pub(super) fn apply_gift(&mut self, e: GiftEvent) {
        let GiftEvent::Looked { code, result } = e;
        // Réponse tardive d'une carte fermée ou remplacée : oubliée.
        let Some(card) = self.gift.card.as_mut().filter(|c| c.code == code) else { return };
        card.gift = match result {
            Ok(g) => Remote::Ready(g),
            Err(p) => Remote::Failed(p),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Event;

    fn gift() -> Gift {
        Gift { name: "Nitro".into(), from: "Alice".into(), uses: 0, max_uses: 1, expires_ms: Some(2_000), redeemed: false }
    }

    #[test]
    fn only_well_formed_codes_open_a_card() {
        let mut s = Store::new();
        for bad in ["", "a", "ab/cd", "ab cd", "ab-cd", &"x".repeat(MAX_CODE + 1)] {
            s.gift_open(bad);
        }
        assert!(s.gift.card.is_none() && s.take_commands().is_empty());
        s.gift_open("AbC123xyz");
        assert_eq!(s.take_commands(), vec![Cmd::Gift(GiftCmd::Lookup("AbC123xyz".into()))]);
        assert_eq!(s.gift.card.as_ref().map(|c| c.gift.clone()), Some(Remote::Loading));
        s.gift_open("AbC123xyz");
        assert!(s.take_commands().is_empty(), "une seule demande par code ouvert");
    }

    #[test]
    fn a_late_answer_for_another_code_is_ignored() {
        let mut s = Store::new();
        s.gift_open("AAAA1111");
        s.gift_open("BBBB2222");
        s.apply(Event::Gift(GiftEvent::Looked { code: "AAAA1111".into(), result: Ok(gift()) }));
        assert_eq!(s.gift.card.as_ref().map(|c| c.gift.clone()), Some(Remote::Loading));
        s.apply(Event::Gift(GiftEvent::Looked { code: "BBBB2222".into(), result: Err(Problem::Forbidden) }));
        assert_eq!(s.gift.card.as_ref().map(|c| c.gift.clone()), Some(Remote::Failed(Problem::Forbidden)));
        s.gift_close();
        s.apply(Event::Gift(GiftEvent::Looked { code: "BBBB2222".into(), result: Ok(gift()) }));
        assert!(s.gift.card.is_none());
    }

    #[test]
    fn standing_follows_use_and_expiry() {
        let g = gift();
        assert_eq!(g.standing(1_000), Standing::Available);
        assert_eq!(g.standing(2_000), Standing::Expired);
        assert_eq!(Gift { redeemed: true, ..g.clone() }.standing(1_000), Standing::Used);
        assert_eq!(Gift { uses: 1, ..g.clone() }.standing(1_000), Standing::Used);
        assert_eq!(Gift { max_uses: 0, expires_ms: None, ..g }.standing(9_999_999), Standing::Available, "sans limite connue : valable");
    }
}
