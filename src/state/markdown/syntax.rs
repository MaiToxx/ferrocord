//! Coloration syntaxique des blocs de code : l'analyseur est dans `highlight.rs` (24 langages,
//! un seul balayage borné). Ici, la jonction avec les morceaux du document ; un langage inconnu
//! (ou absent) n'est pas coloré.

use super::highlight::{tokenize, Language, Token};
use super::{Span, SpanKind, Style};

/// Classe d'un morceau de code (sa couleur vient du thème).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Plain,
    Keyword,
    /// Types et classes.
    Type,
    /// Noms de fonctions ou de méthodes appelées.
    Function,
    String,
    Number,
    /// `true`, `null`, constantes.
    Constant,
    Comment,
    /// Décorateurs, macros, directives, noms d'attributs, clés.
    Attribute,
    /// Noms d'éléments de balisage.
    Tag,
    Punctuation,
    /// Ligne ajoutée d'un `diff`.
    Added,
    /// Ligne retirée d'un `diff`.
    Removed,
}

/// Morceaux colorés d'un bloc de code (langage `lang`, s'il est connu).
pub fn highlight(lang_name: Option<&str>, code: &str) -> Vec<Span> {
    let mut out = Vec::new();
    match lang_name.and_then(Language::from_tag) {
        Some(language) => {
            for (start, end, token) in tokenize(language, code) {
                push(&mut out, &code[start as usize..end as usize], class_of(token));
            }
        }
        None => push(&mut out, code, Class::Plain),
    }
    out
}

fn class_of(token: Token) -> Class {
    match token {
        Token::Plain => Class::Plain,
        Token::Keyword => Class::Keyword,
        Token::Type => Class::Type,
        Token::Function => Class::Function,
        Token::String => Class::String,
        Token::Comment => Class::Comment,
        Token::Number => Class::Number,
        Token::Constant => Class::Constant,
        Token::Attribute => Class::Attribute,
        Token::Tag => Class::Tag,
        Token::Punctuation => Class::Punctuation,
        Token::Added => Class::Added,
        Token::Removed => Class::Removed,
    }
}

fn push(out: &mut Vec<Span>, text: &str, class: Class) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.kind == SpanKind::Code(class)
    {
        last.text.push_str(text);
        return;
    }
    out.push(Span { text: text.to_string(), style: Style::default(), kind: SpanKind::Code(class) });
}
