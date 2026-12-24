//! Luau for the script editors: the real Luau grammar and VS Code's dark colours.

use std::path::Path;

use gpui_kit::component::{Theme, highlighter::{HighlightThemeStyle, LanguageConfig, LanguageRegistry}};

const COLOURS: &str = include_str!("luau.scm");

pub fn setup(theme: &mut Theme) {
    LanguageRegistry::singleton().register("luau", &LanguageConfig::new("luau", tree_sitter_luau::LANGUAGE.into(), vec![], COLOURS, "", ""));
    let paint = |c: &str| serde_json::json!({ "color": c });
    let style = serde_json::json!({
        "editor.background": "#00000000",
        "editor.gutter.background": "#00000000",
        "editor.foreground": "#D4D4D4",
        "editor.active_line.background": "#FFFFFF0A",
        "editor.line_number": "#6E7681",
        "editor.active_line_number": "#CCCCCC",
        "syntax": {
            "keyword": paint("#569CD6"), "label": paint("#C586C0"), "boolean": paint("#569CD6"),
            "string": paint("#CE9178"), "string.escape": paint("#D7BA7D"), "number": paint("#B5CEA8"),
            "comment": paint("#6A9955"), "function": paint("#DCDCAA"), "type": paint("#4EC9B0"),
            "variable": paint("#9CDCFE"), "variable.special": paint("#569CD6"), "property": paint("#9CDCFE"),
            "constant": paint("#4FC1FF"), "operator": paint("#D4D4D4"),
            "punctuation.delimiter": paint("#D4D4D4"), "punctuation.bracket": paint("#FFD700"),
        }
    });
    let mut highlight = (*theme.highlight_theme).clone();
    highlight.style = serde_json::from_value::<HighlightThemeStyle>(style).expect("the built-in colours are valid");
    theme.highlight_theme = std::sync::Arc::new(highlight);
}

/// The language a file is coloured as.
pub fn language(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
        "luau" | "lua" => "luau",
        "json" => "json",
        _ => "text",
    }
}

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator as _};

    /// The colour each name gets, by the editor's rule: the first match for a piece of text wins.
    fn colours(source: &str) -> std::collections::BTreeMap<String, String> {
        let language = tree_sitter_luau::LANGUAGE.into();
        let mut parser = Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(source, None).unwrap();
        let query = Query::new(&language, super::COLOURS).unwrap();
        let (mut cursor, mut seen, mut out) = (QueryCursor::new(), std::collections::HashSet::new(), std::collections::BTreeMap::new());
        let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
        while let Some(m) = matches.next() {
            for c in m.captures() {
                if seen.insert(c.node.byte_range()) {
                    out.insert(source[c.node.byte_range()].to_string(), query.capture_names()[c.index as usize].to_string());
                }
            }
        }
        out
    }

    #[test]
    fn names_get_the_colour_of_what_they_are() {
        let c = colours("local offset: Shape = Vector3.new(0, LIMIT)\nlocal function greet(player: Player): Answer return self.rate end\ntype Item = { name: string }\n");
        for (name, colour) in [("offset", "variable"), ("Shape", "type"), ("Vector3", "type"), ("new", "function"), ("LIMIT", "constant"), ("greet", "function"), ("player", "variable"), ("Player", "type"), ("Answer", "type"), ("self", "variable.special"), ("rate", "property"), ("Item", "type"), ("name", "property"), ("string", "type"), ("local", "keyword"), ("return", "label"), ("end", "keyword")] {
            assert_eq!(c.get(name).map(String::as_str), Some(colour), "{name}");
        }
    }
}
