//! Essais de la coloration riche : langages ajoutés, classes, texte volumineux.

use super::*;
use std::time::{Duration, Instant};

struct Rien;
impl Resolve for Rien {
    fn user(&self, _: u64) -> String {
        String::new()
    }
    fn role(&self, _: u64) -> (String, u32) {
        (String::new(), 0)
    }
    fn channel(&self, _: u64) -> String {
        String::new()
    }
    fn time(&self, _: i64, _: TimeStyle) -> Option<String> {
        None
    }
    fn refresh_at(&self, _: i64) -> Option<i64> {
        None
    }
}

fn classes_of(lang: &str, code: &str) -> Vec<(String, Class)> {
    syntax::highlight(Some(lang), code).iter().map(|s| (s.text.clone(), if let SpanKind::Code(c) = s.kind { c } else { Class::Plain })).collect()
}

fn has(lang: &str, code: &str, text: &str, class: Class) {
    let c = classes_of(lang, code);
    assert!(c.iter().any(|(t, k)| t.contains(text) && *k == class), "{lang} : {text} {class:?} absent de {c:?}");
}

#[test]
fn html_and_xml_have_tags_and_strings() {
    has("html", "<div class=\"a\">x</div>", "div", Class::Tag);
    has("html", "<div class=\"a\">x</div>", "\"a\"", Class::String);
    has("xml", "<?xml version=\"1.0\"?><a b=\"c\"/>", "\"c\"", Class::String);
}

#[test]
fn php_ruby_yaml_are_colored() {
    has("php", "<?php\n// note\n", "// note", Class::Comment);
    has("ruby", "def f\n  puts \"a\" # fin\nend", "def", Class::Keyword);
    has("rb", "def f\n  puts \"a\" # fin\nend", "# fin", Class::Comment);
    has("yaml", "cle: valeur # fin\nn: 12", "# fin", Class::Comment);
    has("yaml", "cle: valeur\nn: 12", "12", Class::Number);
}

#[test]
fn old_aliases_stay_colored() {
    has("ps1", "if ($a) { echo 1 }", "if", Class::Keyword);
    has("conf", "# note\nk = 1", "# note", Class::Comment);
}

#[test]
fn large_text_is_linear_and_lossless() {
    let big = "let x = \"é\" + 12; // fin\n".repeat(4200);
    assert!(big.len() > 100_000);
    for lang in ["rs", "js", "py", "html", "yaml", "php", "ruby", "css", "sql", "diff"] {
        let t = Instant::now();
        let out: String = syntax::highlight(Some(lang), &big).iter().map(|s| s.text.as_str()).collect();
        assert_eq!(out, big, "{lang}");
        assert!(t.elapsed() < Duration::from_secs(5), "{lang} : {:?}", t.elapsed());
    }
    // Un bloc de code complet passe par l'analyse du document.
    let d = parse("```html\n<b>x</b>\n```", &Rien);
    assert_eq!(d.blocks.len(), 1);
}
