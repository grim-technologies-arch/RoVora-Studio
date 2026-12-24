//! Exact source of one Luau function, type or value, so an agent need not read the whole file.

use std::path::Path;

use full_moon::{ast, node::Node, visitors::Visitor};

use crate::{files, index::Index};

/// One definition: its name and its first and last line, counted from 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub name: String,
    pub kind: &'static str,
    pub first: usize,
    pub last: usize,
}

#[derive(Default)]
struct Finder(Vec<Span>);

impl Finder {
    fn add(&mut self, name: String, kind: &'static str, node: &impl Node) {
        // `end_position` leaves out the closing brace of a table type, so ask the last token.
        let end = node.tokens().filter_map(|t| t.token().end_position().into()).map(|p: full_moon::tokenizer::Position| p.line()).max();
        if let (Some(a), Some(last)) = (node.start_position(), end) {
            let name = name.split_whitespace().collect::<String>();
            self.0.push(Span { name, kind, first: a.line(), last });
        }
    }
}

fn is_function(e: &ast::Expression) -> bool {
    matches!(e, ast::Expression::Function(_))
}

impl Visitor for Finder {
    fn visit_function_declaration(&mut self, n: &ast::FunctionDeclaration) {
        self.add(n.name().to_string(), "function", n);
    }
    fn visit_local_function(&mut self, n: &ast::LocalFunction) {
        self.add(n.name().token().to_string(), "function", n);
    }
    fn visit_assignment(&mut self, n: &ast::Assignment) {
        if let (Some(name), Some(value)) = (n.variables().iter().next(), n.expressions().iter().next()) && is_function(value) {
            self.add(name.to_string(), "function", n);
        }
    }
    fn visit_local_assignment(&mut self, n: &ast::LocalAssignment) {
        if let Some(name) = n.names().iter().next() {
            let kind = if n.expressions().iter().next().is_some_and(is_function) { "function" } else { "value" };
            self.add(name.token().to_string(), kind, n);
        }
    }
    fn visit_type_declaration(&mut self, n: &ast::luau::TypeDeclaration) {
        self.add(n.type_name().token().to_string(), "type", n);
    }
}

/// Every definition in a file. Empty when the file has a syntax error, because the ends would be guesses.
pub fn spans(text: &str) -> Vec<Span> {
    let Ok(tree) = full_moon::parse_fallible(text, full_moon::LuaVersion::luau()).into_result() else { return vec![] };
    let mut finder = Finder::default();
    finder.visit_ast(&tree);
    finder.0.sort_by_key(|s| s.first);
    finder.0
}

fn matches(name: &str, wanted: &str) -> bool {
    name.eq_ignore_ascii_case(wanted) || !wanted.contains(['.', ':']) && name.rsplit(['.', ':']).next().is_some_and(|n| n.eq_ignore_ascii_case(wanted))
}

/// Lines with their numbers, including the comments directly above.
fn cut(lines: &[&str], span: &Span) -> String {
    let mut first = span.first.max(1);
    while first > 1 && lines[first - 2].trim_start().starts_with("--") {
        first -= 1;
    }
    (first..=span.last.min(lines.len())).map(|n| format!("{n}: {}\n", lines[n - 1])).collect()
}

/// The source of `symbol`, everywhere it is defined, or in `file` only.
pub fn read(index: &Index, root: &Path, symbol: &str, file: Option<&Path>) -> Result<String, String> {
    let mut paths: Vec<_> = index.find(symbol, 200).into_iter().filter(|(p, s)| matches(&s.name, symbol) && file.is_none_or(|f| f == *p)).map(|(p, _)| p.to_path_buf()).collect();
    paths.dedup();
    let (mut out, mut shown) = (String::new(), 0);
    for path in &paths {
        let (text, _) = files::text(path)?;
        let lines: Vec<&str> = text.lines().collect();
        let name = path.strip_prefix(root).unwrap_or(path).display();
        let found = spans(&text);
        if found.is_empty() {
            out += &format!("{name} has a syntax error, so where {symbol} ends is unknown. Read the file itself.\n");
        }
        for span in found.iter().filter(|s| matches(&s.name, symbol)) {
            if shown == 6 {
                return Ok(out + "More definitions exist; give the file.");
            }
            out += &format!("{name} ({} {})\n{}\n", span.kind, span.name, cut(&lines, span));
            shown += 1;
        }
    }
    if out.is_empty() { Err(format!("No definition of {symbol:?} found. find_symbols accepts part of a name.")) } else { Ok(out) }
}

/// What a file defines, with line ranges and no bodies.
pub fn outline(path: &Path) -> Result<String, String> {
    let (text, _) = files::text(path)?;
    let found = spans(&text);
    // Locals inside functions are details; the ranges already cover them.
    let top = found.iter().filter(|s| !found.iter().any(|o| *o != **s && o.kind == "function" && o.first <= s.first && o.last >= s.last));
    let list: String = top.map(|s| format!("{}-{} {} {}\n", s.first, s.last, s.kind, s.name)).collect();
    if list.is_empty() { Err("No definitions could be read. The file may have a syntax error; read it directly.".into()) } else { Ok(format!("{} lines\n{list}", text.lines().count())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "local Shop = {}\nexport type Item = {\n\tid: string,\n}\n\n-- Buys one thing.\n-- Returns whether it worked.\nfunction Shop.Buy(self, item: Item): boolean\n\tlocal text = \"end\" -- end\n\tif item then\n\t\ttask.spawn(function() print(`{text} end`) end)\n\tend\n\treturn true\nend\n\nShop.Close = function()\nend\nlocal function helper() end\nreturn Shop\n";

    #[test]
    fn a_definition_is_cut_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Shop.luau");
        std::fs::write(&path, CODE).unwrap();
        let mut index = Index::default();
        index.refresh(dir.path());
        let buy = read(&index, dir.path(), "Buy", None).unwrap();
        assert!(buy.contains("6: -- Buys one thing.") && buy.contains("14: end\n") && !buy.contains("Close") && !buy.contains("export type"));
        assert!(read(&index, dir.path(), "shop.close", Some(&path)).unwrap().contains("17: end"));
        assert!(read(&index, dir.path(), "Item", None).unwrap().contains("4: }"));
        assert!(read(&index, dir.path(), "missing", None).is_err());
        assert_eq!(outline(&path).unwrap(), "19 lines\n1-1 value Shop\n2-4 type Item\n8-14 function Shop.Buy\n16-17 function Shop.Close\n18-18 function helper\n");
        std::fs::write(&path, "function Shop.Buy(\n").unwrap();
        index.refresh(dir.path());
        assert!(read(&index, dir.path(), "Buy", None).unwrap().contains("syntax error") && outline(&path).is_err());
    }
}
