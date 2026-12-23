//! Generates functions from Fluent messages.
//!
//! Supports text, variables, references to messages and terms, attributes, and
//! selectors on a number or a word. Fluent functions such as `NUMBER` are not
//! supported: the client formats numbers and dates itself and passes them in.

use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use fluent_syntax::{
    ast::{Entry, Expression, InlineExpression, Pattern, PatternElement, Resource, VariantKey},
    parser,
};

/// Languages whose singular [`is_one`](crate::is_one) handles.
const COUNTED: [&str; 4] = ["zh", "ja", "ko", "en"];

/// Variables that contain an amount. Their digits are grouped, unlike those of a
/// year or an episode number.
const AMOUNTS: [&str; 9] = [
    "count", "all", "left", "moved", "known", "there", "here", "whole", "total",
];

/// Generates the functions for all messages in `locales`, a directory of the
/// crate being built, and writes them to `text.rs` in `OUT_DIR`. `base` is the
/// language that has every message. Messages missing in another language fall
/// back to it.
///
/// # Panics
///
/// If the files contain errors. The panic message lists all of them.
pub fn generate(base: &str) {
    let dir = Path::new("locales");
    println!("cargo::rerun-if-changed={}", dir.display());
    let made = make(dir, base).unwrap_or_else(|problems| {
        panic!("the messages contain errors:\n{}", problems.join("\n"));
    });
    for missing in &made.missing {
        println!("cargo::warning={missing}");
    }
    let to = env::var_os("OUT_DIR").expect("this runs in a build script");
    fs::write(PathBuf::from(to).join("text.rs"), made.code).expect("the output is writable");
}

#[derive(Debug)]
struct Made {
    code: String,
    /// Warnings about messages that a language does not have.
    missing: Vec<String>,
}

type Problems = Vec<String>;

/// A language and its files, keyed by file name without extension.
struct Language {
    name: String,
    files: BTreeMap<String, Resource<String>>,
}

fn make(dir: &Path, base: &str) -> Result<Made, Problems> {
    let mut problems = Problems::new();
    let languages = languages(dir, base).map_err(|problem| vec![problem])?;
    let languages: Vec<Language> = languages
        .into_iter()
        .map(|name| Language {
            files: read(&dir.join(&name), &mut problems),
            name,
        })
        .collect();
    let said: Vec<Messages<'_>> = languages
        .iter()
        .map(|language| Messages::new(language, &mut problems))
        .collect();
    let (first, others) = said.split_first().expect("the base language exists");

    let mut missing = Vec::new();
    let mut modules: BTreeMap<&str, String> = BTreeMap::new();
    for (id, message) in &first.functions {
        let mut ways = vec![first.way(message)];
        for other in others {
            ways.push(match other.functions.get(id) {
                Some(message) => other.way(message),
                None => {
                    missing.push(format!("{}: `{}` is missing", other.language.name, id.1));
                    Err(String::new())
                }
            });
        }
        match function(&id.1, ways) {
            Ok(code) => modules.entry(id.0).or_default().push_str(&code),
            Err(problem) => problems.push(format!("{}.ftl: `{}`: {problem}", id.0, id.1)),
        }
    }
    for other in others {
        let extra = other
            .functions
            .keys()
            .filter(|id| !first.functions.contains_key(id));
        problems.extend(extra.map(|id| {
            format!(
                "{}/{}.ftl: `{}` is not in {base}",
                other.language.name, id.0, id.1
            )
        }));
    }
    if !problems.is_empty() {
        return Err(problems);
    }

    // Otherwise the dependency is unused while there is only one language.
    let mut code = "use ::lapis_text as _;\n".to_owned();
    for (name, functions) in modules {
        // Style lints do not matter in generated code. Lints for unused code
        // stay enabled to report unused messages.
        let _ = write!(
            code,
            "#[allow(clippy::all, clippy::allow_attributes, unreachable_pub, reason = \"generated\")]\n\
             pub mod {} {{\n{functions}}}\n",
            identifier(name)
        );
    }
    Ok(Made { code, missing })
}

/// Returns the names of the language directories, with the base first.
fn languages(dir: &Path, base: &str) -> Result<Vec<String>, String> {
    let entries = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_by_key(|name| (name != base, name.clone()));
    if names.first().is_none_or(|name| name != base) {
        return Err(format!("{}: `{base}` is missing", dir.display()));
    }
    Ok(names)
}

fn read(dir: &Path, problems: &mut Problems) -> BTreeMap<String, Resource<String>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|kind| kind != "ftl") {
            continue;
        }
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text.replace("\r\n", "\n"),
            Err(error) => {
                problems.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        match parser::parse(text.clone()) {
            Ok(file) => {
                files.insert(name.into_owned(), file);
            }
            Err((_, errors)) => problems.extend(errors.iter().map(|error| {
                let line = text[..error.pos.start.min(text.len())]
                    .matches('\n')
                    .count()
                    + 1;
                format!("{}:{line}: {}", path.display(), error.kind)
            })),
        }
    }
    files
}

/// All messages of one language.
struct Messages<'a> {
    language: &'a Language,
    /// Keyed by file name and function name.
    functions: BTreeMap<(&'a str, String), &'a Pattern<String>>,
    /// Messages and terms that can be referenced, keyed by their identifier in a
    /// reference.
    parts: BTreeMap<String, &'a Pattern<String>>,
}

impl<'a> Messages<'a> {
    fn new(language: &'a Language, problems: &mut Problems) -> Self {
        let mut this = Self {
            language,
            functions: BTreeMap::new(),
            parts: BTreeMap::new(),
        };
        for (file, content) in &language.files {
            for entry in &content.body {
                if let Err(problem) = this.add(file, entry) {
                    problems.push(format!("{}/{file}.ftl: {problem}", language.name));
                }
            }
        }
        this
    }

    fn add(&mut self, file: &'a str, entry: &'a Entry<String>) -> Result<(), String> {
        let (id, value, attributes) = match entry {
            Entry::Message(it) => (it.id.name.clone(), it.value.as_ref(), &it.attributes),
            Entry::Term(it) => (format!("-{}", it.id.name), Some(&it.value), &it.attributes),
            Entry::Junk { content } => return Err(format!("not a valid message: {content}")),
            _ => return Ok(()),
        };
        if let Some(value) = value
            && self.parts.insert(id.clone(), value).is_some()
        {
            return Err(format!("`{id}` is defined twice"));
        }
        if id.starts_with('-') {
            return Ok(());
        }
        // Translators see the identifiers of all files in one list.
        let own = id
            .strip_prefix(file)
            .and_then(|rest| rest.strip_prefix('-'));
        let own = own.ok_or_else(|| format!("`{id}` does not start with `{file}-`"))?;
        let whole = value.map(|value| (own.to_owned(), value));
        let attributes = attributes
            .iter()
            .map(|it| (format!("{own}-{}", it.id.name), &it.value));
        for (name, pattern) in whole.into_iter().chain(attributes) {
            if self
                .functions
                .insert((file, name.clone()), pattern)
                .is_some()
            {
                return Err(format!("`{file}-{name}` is defined twice"));
            }
        }
        Ok(())
    }

    fn way(&self, pattern: &Pattern<String>) -> Result<Way, String> {
        let mut way = Way {
            code: String::new(),
            text: written(pattern),
            places: Vec::new(),
        };
        way.code = self.pattern(pattern, &mut way.places, 0)?.code_or_text();
        Ok(way)
    }

    fn pattern(
        &self,
        pattern: &Pattern<String>,
        places: &mut Vec<(String, Kind)>,
        depth: usize,
    ) -> Result<Pieces, String> {
        if depth > 8 {
            return Err("references are circular or nested too deeply".to_owned());
        }
        let mut pieces = Pieces::default();
        for element in &pattern.elements {
            match element {
                PatternElement::TextElement { value } => pieces.text(value),
                PatternElement::Placeable { expression } => {
                    self.expression(expression, &mut pieces, places, depth)?;
                }
            }
        }
        Ok(pieces)
    }

    fn expression(
        &self,
        expression: &Expression<String>,
        pieces: &mut Pieces,
        places: &mut Vec<(String, Kind)>,
        depth: usize,
    ) -> Result<(), String> {
        let (selector, variants) = match expression {
            Expression::Inline(inline) => return self.inline(inline, pieces, places, depth),
            Expression::Select { selector, variants } => (selector, variants),
        };
        let InlineExpression::VariableReference { id } = selector else {
            return Err("a selector must be a variable".to_owned());
        };
        let place = identifier(&id.name);
        let is_number = |key: &VariantKey<String>| match key {
            VariantKey::NumberLiteral { .. } => true,
            VariantKey::Identifier { name } => name == "one",
        };
        let counts = variants.iter().any(|it| is_number(&it.key));
        let name = &self.language.name;
        if counts && !COUNTED.iter().any(|known| name.starts_with(known)) {
            return Err(format!("counting in {name} is not implemented"));
        }
        note(
            places,
            &id.name,
            if counts { Kind::Counted } else { Kind::Word },
        );

        let mut code = String::new();
        let mut rest = None;
        for variant in variants {
            let value = self.pattern(&variant.value, places, depth + 1)?.owned();
            if variant.default {
                rest = Some(value);
                continue;
            }
            let condition = match &variant.key {
                VariantKey::NumberLiteral { value } => {
                    let number: u64 = value.parse().map_err(|_| format!("[{value}]"))?;
                    format!("::lapis_text::Count::count(&{place}) == {number}")
                }
                VariantKey::Identifier { name: key } if counts && key == "one" => {
                    format!("::lapis_text::is_one({name:?}, ::lapis_text::Count::count(&{place}))")
                }
                VariantKey::Identifier { name: key } if counts => {
                    return Err(format!("the plural category [{key}] is not supported"));
                }
                VariantKey::Identifier { name: key } => {
                    format!("::std::convert::AsRef::<str>::as_ref(&{place}) == {key:?}")
                }
            };
            let _ = write!(code, "if {condition} {{ {value} }} else ");
        }
        let rest = rest.ok_or("the selector has no default variant")?;
        pieces.code(format!("{code}{{ {rest} }}"));
        Ok(())
    }

    fn inline(
        &self,
        inline: &InlineExpression<String>,
        pieces: &mut Pieces,
        places: &mut Vec<(String, Kind)>,
        depth: usize,
    ) -> Result<(), String> {
        let (id, attribute) = match inline {
            InlineExpression::StringLiteral { value }
            | InlineExpression::NumberLiteral { value } => {
                pieces.text(value);
                return Ok(());
            }
            InlineExpression::VariableReference { id } => {
                let place = identifier(&id.name);
                note(places, &id.name, Kind::Shown);
                pieces.code(if is_amount(&id.name) {
                    format!("::lapis_text::Amount::written(&{place})")
                } else {
                    place
                });
                return Ok(());
            }
            InlineExpression::Placeable { expression } => {
                return self.expression(expression, pieces, places, depth);
            }
            InlineExpression::MessageReference { id, attribute } => (id.name.clone(), attribute),
            InlineExpression::TermReference {
                id,
                attribute,
                arguments: None,
            } => (format!("-{}", id.name), attribute),
            _ => return Err("functions and term arguments are not supported".to_owned()),
        };
        let part = self.parts.get(&id).filter(|_| attribute.is_none());
        let part = part.ok_or_else(|| format!("the reference to `{id}` cannot be resolved"))?;
        pieces.add(self.pattern(part, places, depth + 1)?);
        Ok(())
    }
}

/// How a message uses a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Shown,
    Word,
    Counted,
}

fn is_amount(place: &str) -> bool {
    AMOUNTS.contains(&place)
}

/// Adds a variable to the list, which is in the order of first use.
fn note(places: &mut Vec<(String, Kind)>, name: &str, kind: Kind) {
    match places.iter_mut().find(|(known, _)| known == name) {
        Some((_, known)) => *known = kind.max(*known),
        None => places.push((name.to_owned(), kind)),
    }
}

/// A message in one language.
struct Way {
    code: String,
    /// The text for the doc comment of the function.
    text: String,
    places: Vec<(String, Kind)>,
}

/// Text, and the code of the values inserted into it.
#[derive(Default)]
struct Pieces {
    /// The format string for `format!`.
    format: String,
    plain: String,
    values: Vec<String>,
}

impl Pieces {
    fn text(&mut self, text: &str) {
        self.plain.push_str(text);
        self.format
            .push_str(&text.replace('{', "{{").replace('}', "}}"));
    }

    fn code(&mut self, code: String) {
        self.format.push_str("{}");
        self.values.push(code);
    }

    fn add(&mut self, other: Self) {
        self.plain.push_str(&other.plain);
        self.format.push_str(&other.format);
        self.values.extend(other.values);
    }

    fn code_of_values(&self) -> String {
        format!(
            "::std::format!({:?}, {})",
            self.format,
            self.values.join(", ")
        )
    }

    /// A string literal if no values are inserted, otherwise a `format!` call.
    fn code_or_text(&self) -> String {
        if self.values.is_empty() {
            format!("{:?}", self.plain)
        } else {
            self.code_of_values()
        }
    }

    fn owned(&self) -> String {
        if self.values.is_empty() {
            format!("::std::string::String::from({:?})", self.plain)
        } else {
            self.code_of_values()
        }
    }
}

fn function(name: &str, ways: Vec<Result<Way, String>>) -> Result<String, String> {
    // An empty error means that the language does not have this message.
    let mut said = Vec::new();
    for (index, way) in ways.into_iter().enumerate() {
        match way {
            Ok(way) => said.push((index, way)),
            Err(problem) if problem.is_empty() => {}
            Err(problem) => return Err(problem),
        }
    }
    let mut places = said[0].1.places.clone();
    for (_, way) in &said[1..] {
        for (place, kind) in &way.places {
            if places.iter().all(|(known, _)| known != place) {
                return Err(format!("the base language does not use ${place}"));
            }
            note(&mut places, place, *kind);
        }
    }
    let arguments: Vec<String> = places
        .iter()
        .map(|(place, kind)| {
            let shown = if is_amount(place) {
                "::lapis_text::Amount"
            } else {
                "::std::fmt::Display"
            };
            let more = match kind {
                Kind::Shown => "",
                Kind::Word => " + ::std::convert::AsRef<str>",
                Kind::Counted => " + ::lapis_text::Count",
            };
            format!("{}: impl {shown}{more}", identifier(place))
        })
        .collect();
    let gives = if places.is_empty() {
        "&'static str"
    } else {
        "::std::string::String"
    };
    let value = |way: &Way| {
        if places.is_empty() || way.code.starts_with("::std::format!") {
            way.code.clone()
        } else {
            format!("::std::string::String::from({})", way.code)
        }
    };
    let (first, others) = said.split_first().expect("the base has every message");
    let body = if others.is_empty() {
        value(&first.1)
    } else {
        let mut body = "match ::lapis_text::language() { ".to_owned();
        for (index, way) in others {
            let _ = write!(body, "{index} => {}, ", value(way));
        }
        let _ = write!(body, "_ => {} }}", value(&first.1));
        body
    };
    Ok(format!(
        "/// `{}`\npub fn {}({}) -> {gives} {{ {body} }}\n",
        first.1.text,
        identifier(name),
        arguments.join(", ")
    ))
}

/// The message on one line, for the doc comment.
fn written(pattern: &Pattern<String>) -> String {
    let mut text = String::new();
    for element in &pattern.elements {
        match element {
            PatternElement::TextElement { value } => text.push_str(&value.replace('\n', " ")),
            PatternElement::Placeable { expression } => match expression {
                Expression::Inline(InlineExpression::VariableReference { id }) => {
                    let _ = write!(text, "{{ ${} }}", id.name);
                }
                Expression::Inline(InlineExpression::StringLiteral { value }) => {
                    text.push_str(value);
                }
                _ => text.push_str("{ … }"),
            },
        }
    }
    text
}

fn identifier(name: &str) -> String {
    const TAKEN: [&str; 24] = [
        "as", "async", "await", "box", "break", "continue", "do", "else", "enum", "final", "fn",
        "for", "if", "in", "loop", "match", "move", "mod", "ref", "return", "static", "type",
        "use", "where",
    ];
    let name = name.replace('-', "_");
    if TAKEN.contains(&name.as_str()) {
        format!("r#{name}")
    } else {
        name
    }
}
