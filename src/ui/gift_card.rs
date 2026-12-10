//! Carte d'un lien cadeau, en lecture seule (lot L47) : le nom du cadeau, qui
//! l'offre, son état et sa date de fin, lus par `state::gifts`. « Accepter »
//! ouvre la page du cadeau dans le navigateur : Ferrocord n'accepte, n'achète
//! ni n'offre rien (Discord y demande confirmation, captcha et paiement).

use super::App;
use crate::i18n::table::messages::{f as mf, t as mt};
use crate::i18n::{time, Lang};
use crate::state::gifts::{Gift, Standing};
use crate::state::usersettings::Remote;
use crate::state::Problem;
use eframe::egui::{self, Id, RichText};

/// Page de Discord où un cadeau s'accepte.
pub(super) fn accept_url(code: &str) -> String {
    format!("https://discord.com/gifts/{code}")
}

/// Ce que la carte dit d'un état de lecture : le texte principal, et si « Accepter » est offert.
pub(super) fn status(lang: Lang, gift: &Remote<Gift>, now_ms: i64) -> (String, bool) {
    match gift {
        Remote::Idle | Remote::Loading => (mt::GIFT_LOADING.get(lang).to_string(), false),
        Remote::Failed(Problem::Http(404)) => (mt::GIFT_NOT_FOUND.get(lang).to_string(), false),
        Remote::Failed(_) => (mt::GIFT_FAILED.get(lang).to_string(), false),
        Remote::Ready(g) => match g.standing(now_ms) {
            Standing::Available => (mt::GIFT_AVAILABLE.get(lang).to_string(), true),
            Standing::Used => (mt::GIFT_USED.get(lang).to_string(), false),
            Standing::Expired => (mt::GIFT_EXPIRED.get(lang).to_string(), false),
        },
    }
}

/// La ligne d'échéance : « Valable jusqu'au … » seulement si le cadeau peut encore l'être,
/// « Expiré le … » s'il a expiré, rien s'il est déjà utilisé (la ligne contredirait l'état).
/// Toujours une date, jamais « Aujourd'hui » ni « Hier », qui ne se lisent pas après « jusqu'au ».
pub(super) fn deadline(lang: Lang, gift: &Gift, now_ms: i64) -> Option<String> {
    let ms = gift.expires_ms?;
    let date = time::medium_date(lang, ms);
    match gift.standing(now_ms) {
        Standing::Available => Some(mf::gift_until(lang, date)),
        Standing::Expired => Some(mf::gift_expired_on(lang, date)),
        Standing::Used => None,
    }
}

impl App {
    /// Aperçu hors ligne : la carte du cadeau `code` ouverte, avec ce que Discord en aurait dit
    /// (`None` : encore en lecture). Aucune requête ne part.
    #[doc(hidden)]
    pub fn preview_gift(&mut self, code: &str, gift: Option<Gift>) {
        use crate::state::gifts::{GiftCard, GiftEvent};
        self.store.gift.card = Some(GiftCard { code: code.to_string(), gift: Remote::Loading });
        if let Some(g) = gift {
            self.store.apply(crate::state::Event::Gift(GiftEvent::Looked { code: code.to_string(), result: Ok(g) }));
        }
    }

    /// Fenêtre du cadeau ouvert, s'il y en a un ; appelée à chaque image par `route_links`.
    pub(super) fn gift_ui(&mut self, ctx: &egui::Context) {
        let Some(card) = self.store.gift.card.clone() else { return };
        let t = &self.theme;
        let lang = self.lang;
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let (state, can_accept) = status(lang, &card.gift, now_ms);
        let (mut accept, mut back) = (false, false);
        let out = super::widgets::modal(
            ctx,
            t,
            Id::unique("carte-cadeau"),
            400.0,
            mt::GIFT_TITLE.get(lang),
            crate::i18n::t::CLOSE_TIP.get(lang),
            |ui| {
                if let Remote::Ready(g) = &card.gift {
                    let name = if g.name.is_empty() { mt::GIFT_UNKNOWN_NAME.get(lang) } else { g.name.as_str() };
                    ui.add(egui::Label::new(RichText::new(name).family(super::fonts::demi()).size(t.typography.body + 2.0).color(t.colors.text_strong)).wrap());
                    if !g.from.is_empty() {
                        ui.label(RichText::new(mf::gift_from(lang, &g.from)).color(t.colors.muted));
                    }
                }
                ui.label(RichText::new(state).color(t.colors.text));
                if let Remote::Ready(g) = &card.gift
                    && let Some(line) = deadline(lang, g, now_ms)
                {
                    ui.label(RichText::new(line).color(t.colors.muted));
                }
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(mt::GIFT_NOTE.get(lang)).color(t.colors.muted).size(t.typography.small)).wrap());
            },
            |ui| {
                accept = ui.add_enabled(can_accept, |ui: &mut egui::Ui| super::widgets::button(ui, t, super::widgets::Kind::Primary, mt::GIFT_ACCEPT.get(lang))).clicked();
                back = super::widgets::button(ui, t, super::widgets::Kind::Link, mt::LEAVING_BACK.get(lang)).clicked();
            },
        );
        if accept {
            super::links::open_in_browser(ctx, &accept_url(&card.code));
        }
        if accept || back || out.closed {
            self.store.gift_close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_says_what_the_gift_is_and_only_offers_accept_when_it_can_be_claimed() {
        let gift = Gift { name: "Offre".into(), max_uses: 1, expires_ms: Some(2_000), ..Gift::default() };
        let fr = |g: &Remote<Gift>, now| status(Lang::Fr, g, now);
        assert_eq!(fr(&Remote::Loading, 0), ("Lecture du cadeau…".to_string(), false));
        assert_eq!(fr(&Remote::Ready(gift.clone()), 1_000), ("À récupérer".to_string(), true));
        assert_eq!(fr(&Remote::Ready(gift.clone()), 2_000), ("Expiré".to_string(), false));
        assert_eq!(fr(&Remote::Ready(Gift { redeemed: true, ..gift }), 1_000), ("Déjà utilisé".to_string(), false));
        assert!(fr(&Remote::Failed(Problem::Http(404)), 0).0.contains("introuvable"));
        assert!(fr(&Remote::Failed(Problem::Forbidden), 0).0.contains("pas pu être lu") && !fr(&Remote::Failed(Problem::Forbidden), 0).1);
        assert_eq!(accept_url("AbC123"), "https://discord.com/gifts/AbC123");
    }

    #[test]
    fn the_deadline_line_gives_a_date_and_never_contradicts_the_state() {
        const DAY: i64 = 86_400_000;
        let now = 1_700_000_000_000;
        let gift = |expires_ms, redeemed| Gift { max_uses: 1, expires_ms, redeemed, ..Gift::default() };
        // Échéance dans la journée : une date, pas « Aujourd'hui ».
        let today = deadline(Lang::Fr, &gift(Some(now + 1_000), false), now).unwrap();
        assert!(today.starts_with("Valable jusqu'au ") && !today.contains("Aujourd"), "{today}");
        let en = deadline(Lang::En, &gift(Some(now + 1_000), false), now).unwrap();
        assert!(en.starts_with("Valid until ") && !en.contains("Today"), "{en}");
        // Expiré hier : « Expiré le … », jamais « Hier ».
        let past = deadline(Lang::Fr, &gift(Some(now - DAY), false), now).unwrap();
        assert!(past.starts_with("Expiré le ") && !past.contains("Hier"), "{past}");
        // Déjà utilisé : aucune ligne ; sans échéance : aucune ligne.
        assert_eq!(deadline(Lang::Fr, &gift(Some(now + DAY), true), now), None);
        assert_eq!(deadline(Lang::Fr, &gift(None, false), now), None);
    }
}
