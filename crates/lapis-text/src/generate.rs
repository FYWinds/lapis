//! From messages to functions.
//!
//! Of Fluent it takes text, places, other messages and terms put in, attributes,
//! and choices by a number or by a word. There are no functions such as
//! `NUMBER`: the client writes numbers and dates itself, and puts them in.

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

/// The languages [`is_one`](crate::is_one) knows how to count in.
const COUNTED: [&str; 4] = ["zh", "ja", "ko", "en"];

/// The places that say how many there are. A number is written there in groups of
/// digits, unlike a year or the number of an episode.
const AMOUNTS: [&str; 9] = [
    "count", "all", "left", "moved", "known", "there", "here", "whole", "total",
];

/// Makes the functions of all messages in `locales`, a directory of the crate
/// that is built. They are in `text.rs` in the directory for that. `base` is the
/// language that has them all; what another one lacks is said in this one.
///
/// # Panics
///
/// When something in the files cannot be said, with all there is to repair.
pub fn generate(base: &str) {
    let dir = Path::new("locales");
    println!("cargo::rerun-if-changed={}", dir.display());
    let made = make(dir, base).unwrap_or_else(|problems| {
        panic!("the messages cannot be used:\n{}", problems.join("\n"));
    });
    for missing in &made.missing {
        println!("cargo::warning={missing}");
    }
    let to = env::var_os("OUT_DIR").expect("this runs in a build script");
    fs::write(PathBuf::from(to).join("text.rs"), made.code).expect("the output can be written");
}

#[derive(Debug)]
struct Made {
    code: String,
    /// What is not there in every language.
    missing: Vec<String>,
}

type Problems = Vec<String>;

/// The files of a language by their names.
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
    let (first, others) = said.split_first().expect("there is the base");

    let mut missing = Vec::new();
    let mut modules: BTreeMap<&str, String> = BTreeMap::new();
    for (id, message) in &first.functions {
        let mut ways = vec![first.way(message)];
        for other in others {
            ways.push(match other.functions.get(id) {
                Some(message) => other.way(message),
                None => {
                    missing.push(format!("{}: `{}` is not there", other.language.name, id.1));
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

    // It is not used otherwise as long as there is one language.
    let mut code = "use ::lapis_text as _;\n".to_owned();
    for (name, functions) in modules {
        // Nobody reads this, but what nobody uses is still to be told.
        let _ = write!(
            code,
            "#[allow(clippy::all, clippy::allow_attributes, unreachable_pub, reason = \"made\")]\n\
             pub mod {} {{\n{functions}}}\n",
            identifier(name)
        );
    }
    Ok(Made { code, missing })
}

/// The names of the directories, that of the base first.
fn languages(dir: &Path, base: &str) -> Result<Vec<String>, String> {
    let entries = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_by_key(|name| (name != base, name.clone()));
    if names.first().is_none_or(|name| name != base) {
        return Err(format!("{}: there is no {base}", dir.display()));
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

/// Everything that is said in one language.
struct Messages<'a> {
    language: &'a Language,
    /// By the file and the name of the function.
    functions: BTreeMap<(&'a str, String), &'a Pattern<String>>,
    /// What can be put into others, as it is written there.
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
            Entry::Junk { content } => return Err(format!("this is no message: {content}")),
            _ => return Ok(()),
        };
        if let Some(value) = value
            && self.parts.insert(id.clone(), value).is_some()
        {
            return Err(format!("`{id}` is there twice"));
        }
        if id.starts_with('-') {
            return Ok(());
        }
        // For a translator the names of all files stand side by side.
        let own = id
            .strip_prefix(file)
            .and_then(|rest| rest.strip_prefix('-'));
        let own = own.ok_or_else(|| format!("`{id}` does not begin with `{file}-`"))?;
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
                return Err(format!("`{file}-{name}` is there twice"));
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
            return Err("it is put into itself".to_owned());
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
            return Err("only what is put in can decide".to_owned());
        };
        let place = identifier(&id.name);
        let is_number = |key: &VariantKey<String>| match key {
            VariantKey::NumberLiteral { .. } => true,
            VariantKey::Identifier { name } => name == "one",
        };
        let counts = variants.iter().any(|it| is_number(&it.key));
        let name = &self.language.name;
        if counts && !COUNTED.iter().any(|known| name.starts_with(known)) {
            return Err(format!("nobody has written how {name} counts"));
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
                    return Err(format!("no language here has [{key}]"));
                }
                VariantKey::Identifier { name: key } => {
                    format!("::std::convert::AsRef::<str>::as_ref(&{place}) == {key:?}")
                }
            };
            let _ = write!(code, "if {condition} {{ {value} }} else ");
        }
        let rest = rest.ok_or("nothing is said otherwise")?;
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
            _ => return Err("there are no functions".to_owned()),
        };
        let part = self.parts.get(&id).filter(|_| attribute.is_none());
        let part = part.ok_or_else(|| format!("`{id}` is not there"))?;
        pieces.add(self.pattern(part, places, depth + 1)?);
        Ok(())
    }
}

/// What a place is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Shown,
    Word,
    Counted,
}

fn is_amount(place: &str) -> bool {
    AMOUNTS.contains(&place)
}

/// Remembers a place where it stands first.
fn note(places: &mut Vec<(String, Kind)>, name: &str, kind: Kind) {
    match places.iter_mut().find(|(known, _)| known == name) {
        Some((_, known)) => *known = kind.max(*known),
        None => places.push((name.to_owned(), kind)),
    }
}

/// How something is said in one language.
struct Way {
    code: String,
    /// The same for a reader.
    text: String,
    places: Vec<(String, Kind)>,
}

/// Text, and code for what is put in.
#[derive(Default)]
struct Pieces {
    /// For `format!`.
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

    /// What can stand alone if nothing is put in.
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
    // An empty problem stands for a language that lacks this.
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
                return Err(format!("not every language has ${place}"));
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
    let (first, others) = said.split_first().expect("the base has it");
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

/// A message on one line, for a reader.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn locales(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a directory");
        for (path, text) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().expect("a parent")).expect("it can be made");
            fs::write(path, text).expect("it can be written");
        }
        dir
    }

    fn made(files: &[(&str, &str)]) -> Made {
        make(locales(files).path(), "zh-CN").expect("everything can be said")
    }

    fn problems(files: &[(&str, &str)]) -> String {
        let problems = make(locales(files).path(), "zh-CN").expect_err("something is wrong");
        problems.join("\n")
    }

    #[test]
    fn a_message_becomes_a_function_that_takes_what_it_has_places_for() {
        let code = made(&[(
            "zh-CN/list.ftl",
            "-app = lapis\n\
             list-play = 播放\n    .hint = 用 { -app } 放\n\
             list-type = { $name }：{ $count } 首 { \"{\" }\n",
        )])
        .code;
        assert!(
            code.contains("pub fn play() -> &'static str { \"播放\" }"),
            "{code}"
        );
        assert!(
            code.contains("pub fn play_hint() -> &'static str { \"用 lapis 放\" }"),
            "{code}"
        );
        let with_places = "pub fn r#type(name: impl ::std::fmt::Display, \
                           count: impl ::lapis_text::Amount) -> ::std::string::String \
                           { ::std::format!(\"{}：{} 首 {{\", name, \
                           ::lapis_text::Amount::written(&count)) }";
        assert!(code.contains(with_places), "{code}");
    }

    #[test]
    fn languages_say_it_in_their_own_ways() {
        let english = "a-songs = { $count ->\n    [0] none\n    [one] { $count } song\n   \
                       *[other] { $count } songs\n }\n";
        let made = made(&[
            ("zh-CN/a.ftl", "a-songs = { $count } 首\na-more = 更多\n"),
            ("en/a.ftl", english),
        ]);
        assert_eq!(made.missing, ["en: `more` is not there"]);
        let code = made.code;
        assert!(
            code.contains("count: impl ::lapis_text::Amount + ::lapis_text::Count"),
            "{code}"
        );
        assert!(
            code.contains("match ::lapis_text::language() { 1 => "),
            "{code}"
        );
        assert!(code.contains("::lapis_text::is_one(\"en\","), "{code}");
        assert!(
            code.contains("pub fn more() -> &'static str { \"更多\" }"),
            "{code}"
        );
    }

    #[test]
    fn what_cannot_be_said_is_told_all_at_once() {
        let said = problems(&[
            (
                "zh-CN/a.ftl",
                "b-wrong = 1\na-lost = { a-nothing }\na-number = { NUMBER($count) }\na-one = 1\n",
            ),
            ("en/a.ftl", "a-one = { $extra }\na-new = 1\n"),
        ]);
        for problem in [
            "`b-wrong` does not begin with `a-`",
            "`lost`: `a-nothing` is not there",
            "`number`: there are no functions",
            "`one`: not every language has $extra",
            "`new` is not in zh-CN",
        ] {
            assert!(said.contains(problem), "{problem}\nin\n{said}");
        }
        let broken = problems(&[("zh-CN/a.ftl", "a-one = 1\na-two\n")]);
        assert!(broken.contains("a.ftl:2"), "{broken}");
    }
}
