// Adapté de Serein (crates/ui/src/emoticons.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Conversion des émoticônes à l'envoi (réglage « Convertir les émoticônes »).
//! Seuls les jetons entiers, séparés par des blancs, valant exactement une
//! émoticône sont remplacés : le code en ligne et les blocs de code (même non
//! fermés), les adresses, `<:nom:id>`, `\:)`, `mot:)` et `:)mot` restent tels
//! quels. Le brouillon n'est jamais réécrit pendant la frappe : la conversion
//! ne touche que ce qui part.

use std::collections::HashMap;

/// Remplace les émoticônes isolées de `text`, en épargnant le code et les
/// jetons plus longs. Linéaire : les suites de backticks sont indexées en un
/// seul passage, sans parcours quadratique.
pub fn convert(text: &str) -> String {
    // Une suite sans correspondante est littérale ; sans cet index, des suites
    // isolées répétées feraient une recherche de fermeture quadratique.
    let mut runs = Vec::new();
    let mut offset = 0;
    while let Some(at) = text[offset..].find('`') {
        let start = offset + at;
        let end = start + text[start..].bytes().take_while(|b| *b == b'`').count();
        runs.push((start, end, None));
        offset = end;
    }
    let mut next = HashMap::new();
    for (start, end, closing) in runs.iter_mut().rev() {
        *closing = next.insert(*end - *start, *end);
    }
    let mut runs = runs.into_iter().peekable();
    let mut result = String::with_capacity(text.len());
    let mut offset = 0;
    while offset < text.len() {
        let tail = &text[offset..];
        if tail.starts_with('`') {
            while runs.peek().is_some_and(|(start, _, _)| *start < offset) {
                runs.next();
            }
            let Some((start, end, closing)) = runs.next() else { break };
            let escaped = text[..start].bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1;
            let end = if !escaped && (end - start >= 3 || closing.is_some()) {
                // Les barres obliques inverses sont littérales dans le code : même une
                // suite d'allure échappée ferme. Un bloc non fermé protège jusqu'à la fin.
                closing.unwrap_or(text.len())
            } else {
                end
            };
            result.push_str(&text[start..end]);
            offset = end;
            continue;
        }
        let Some(first) = tail.chars().next() else { break };
        if first.is_whitespace() {
            result.push(first);
            offset += first.len_utf8();
            continue;
        }
        let length = tail.find(|c: char| c.is_whitespace() || c == '`').unwrap_or(tail.len());
        let token = &tail[..length];
        result.push_str(replacement(token));
        offset += length;
    }
    result
}

/// Ce que vaut un jeton : l'emoji de l'émoticône, ou le jeton lui-même.
fn replacement(token: &str) -> &str {
    match token {
        ":)" | ":-)" => "🙂",
        ":(" | ":-(" => "🙁",
        ";)" | ";-)" => "😉",
        ":D" | ":-D" => "😃",
        ":P" | ":p" | ":-P" | ":-p" => "😛",
        ":o" | ":O" | ":-o" | ":-O" => "😮",
        ":/" | ":-/" => "😕",
        ":'(" => "😢",
        "<3" => "❤️",
        _ => token,
    }
}

#[cfg(test)]
mod tests {
    use super::convert;

    #[test]
    fn converts_standalone_emoticons_and_preserves_embedded_tokens() {
        assert_eq!(
            convert("Ahoj :) :-) :( :-( ;) ;-) :D :-D :P :p :-P :-p :o :O :-o :-O :/ :-/ :'( <3"),
            "Ahoj 🙂 🙂 🙁 🙁 😉 😉 😃 😃 😛 😛 😛 😛 😮 😮 😮 😮 😕 😕 😢 ❤️"
        );
        assert_eq!(convert("日本語\u{2003}:)\n<3"), "日本語\u{2003}🙂\n❤️");
        let protected = "https://example.test/:) <:smile:123> <a:wave:456> \\:) word:) :)word";
        assert_eq!(convert(protected), protected);
    }

    #[test]
    fn escaped_and_unmatched_inline_ticks_remain_literal() {
        assert_eq!(convert(r"literal \` :)"), r"literal \` 🙂");
        assert_eq!(convert(r"literal \\\` :)"), r"literal \\\` 🙂");
        assert_eq!(convert("literal ` :)"), "literal ` 🙂");
        assert_eq!(convert("literal `` :) ` :D"), "literal `` 🙂 ` 😃");
        assert_eq!(convert(r"\\` :) ` :)"), r"\\` :) ` 🙂");
    }

    #[test]
    fn matched_inline_code_keeps_backslashes_literal() {
        assert_eq!(convert("`:D` :) `` :) ` :D `` ;)"), "`:D` 🙂 `` :) ` :D `` 😉");
        assert_eq!(convert(r"` :) \` :)"), r"` :) \` 🙂");
    }

    #[test]
    fn fences_protect_code_and_allow_text_after_same_line_closing() {
        assert_eq!(convert("```js\n:)``` :)"), "```js\n:)``` 🙂");
        assert_eq!(convert("``` :) ``` :D"), "``` :) ``` 😃");
        let unclosed = "```js\n:)\n` :D";
        assert_eq!(convert(unclosed), unclosed);
    }

    #[test]
    fn mentions_stay_intact_and_text_after_them_converts() {
        assert_eq!(convert("<@123> :)"), "<@123> 🙂");
    }

    /// 20 000 suites de backticks et autant de `:)` alternés : pas de parcours
    /// quadratique (le temps limite est large, une version quadratique le dépasse de loin).
    #[test]
    fn many_backtick_runs_stay_linear() {
        let long: String = "` :) ".repeat(20_000);
        let t = std::time::Instant::now();
        let out = convert(&long);
        assert!(t.elapsed() < std::time::Duration::from_millis(50), "{:?}", t.elapsed());
        // Les suites se ferment deux à deux : un `:)` sur deux est dans du code.
        assert_eq!(out.matches('🙂').count(), 10_000);
        // Suites de longueurs toutes différentes : aucune ne se ferme.
        let mut open = String::new();
        for n in 1..=600usize {
            open.push_str(&"`".repeat(n));
            open.push_str(" :) ");
        }
        let t = std::time::Instant::now();
        let _ = convert(&open);
        assert!(t.elapsed() < std::time::Duration::from_millis(50), "{:?}", t.elapsed());
    }
}
