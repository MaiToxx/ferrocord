//! Les classes de coloration du code restent lisibles sur le fond du code, dans tous les préréglages.

use super::*;
use crate::state::markdown::Class;

#[test]
fn every_code_class_is_readable() {
    for p in Preset::ALL {
        let t = p.tokens();
        for class in [Class::Plain, Class::Keyword, Class::Type, Class::Function, Class::String, Class::Number, Class::Constant, Class::Attribute, Class::Tag, Class::Added] {
            let r = contrast_ratio(t.code_color(class), t.markdown.code_bg);
            assert!(r >= MIN_TEXT, "{} {class:?} : {r:.2}", p.key());
        }
        for class in [Class::Comment, Class::Punctuation] {
            let r = contrast_ratio(t.code_color(class), t.markdown.code_bg);
            assert!(r >= MIN_MUTED, "{} {class:?} : {r:.2}", p.key());
        }
    }
}
