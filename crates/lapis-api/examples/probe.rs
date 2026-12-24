//! Calls undocumented endpoints and saves the structure of the answers without
//! their content.
//!
//! Sends nothing without `--live`, and never calls an endpoint that may change
//! something.

mod common;

use std::{
    collections::HashSet,
    env, fs,
    path::PathBuf,
    process::ExitCode,
    time::{Duration, Instant},
};

use lapis_api::{
    Api,
    probe::{self, Answers},
};
use lapis_model::Accounts;
use serde::Deserialize;
use serde_json::{Value, json};

use common::{Outcome, ask, finish, start};

const HELP: &str = "\
cargo run -p lapis-api --features probe --example probe -- --list <file> [options]

  --list <file>     the requests, as JSON:
                    [{\"name\": \"lists\", \"path\": \"/api/user/playlist\",
                      \"params\": {\"uid\": \"${me:/profile/userId}\", \"limit\": 30},
                      \"times\": 2}]
                    Sent in this order. ${name:/path/to/value} inserts a value from
                    an earlier answer; it works in paths and parameters.
  --out <dir>       the output directory (default: probe in the current directory)
  --live            talk to the service; without it the list is only checked
  --visitor         send the requests without an account; requires a data directory
                    without a session
  --data <dir>      the directory where the console example saves the session
                    (default: %LOCALAPPDATA%\\lapis-console)";

/// The pause between two requests.
const PAUSE: Duration = Duration::from_millis(1200);

struct Options {
    list: PathBuf,
    out: PathBuf,
    live: bool,
    visitor: bool,
    data: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Question {
    /// The name of the answer, which is also its file name.
    name: String,
    path: String,
    #[serde(default)]
    params: serde_json::Map<String, Value>,
    #[serde(default = "once")]
    times: u32,
}

fn once() -> u32 {
    1
}

fn main() -> ExitCode {
    finish(
        options()
            .map_err(Into::into)
            .and_then(|options| run(&options)),
    )
}

fn run(options: &Options) -> Outcome<()> {
    let list = fs::read(&options.list)
        .map_err(|error| format!("{} cannot be read: {error}", options.list.display()))?;
    let questions: Vec<Question> = serde_json::from_slice(&list)?;
    check(&questions)?;
    let count: u32 = questions.iter().map(|question| question.times).sum();
    if !options.live {
        println!("The list is valid: {count} requests. Nothing was sent; add --live to send them.");
        return Ok(());
    }

    let api = start(options.data.clone(), false, |_| {})?;
    api.careful(PAUSE);
    let account = ask(api.account())?;
    match (&account, options.visitor) {
        (None, false) => return Err("not signed in; run the console example first".into()),
        (Some(_), true) => return Err("an account is signed in; use another --data".into()),
        _ => {}
    }
    fs::create_dir_all(&options.out)?;
    ask_all(&api, options, &questions)
}

/// Finds all errors in a list before anything is sent.
fn check(questions: &[Question]) -> Outcome<()> {
    let mut known = HashSet::new();
    for question in questions {
        let Question {
            name, path, params, ..
        } = question;
        let is_plain = !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
        if !is_plain {
            return Err(format!("`{name}` cannot be the name of a file").into());
        }
        let texts = params.values().filter_map(Value::as_str);
        for text in texts.chain([path.as_str()]) {
            for reference in probe::references(text)? {
                if !known.contains(reference) {
                    return Err(format!("{name}: `{reference}` is not requested before").into());
                }
            }
        }
        // The client checks the path again with the inserted values.
        if !probe::is_read(&without_references(path)) {
            return Err(format!("{name}: {path} may change something").into());
        }
        if !known.insert(name.as_str()) {
            return Err(format!("`{name}` is used twice").into());
        }
    }
    Ok(())
}

fn without_references(path: &str) -> String {
    let mut parts = path.split("${");
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |out, part| {
        out + "0" + part.split_once('}').map_or("", |(_, after)| after)
    })
}

fn ask_all(api: &Api, options: &Options, questions: &[Question]) -> Outcome<()> {
    let mut answers = Answers::new();

    for question in questions {
        let (path, params) = match filled(question, &answers) {
            Ok(filled) => filled,
            Err(reason) => {
                println!("{}: skipped, {reason}", question.name);
                continue;
            }
        };
        for time in 1..=question.times {
            let (asked, waited) = (Instant::now(), api.pace().waited);
            // Also stops if the service cannot be reached or returns a status
            // other than 200.
            let answer = ask(api.probe(path.clone(), params.clone()))?;
            let took = asked.elapsed().saturating_sub(api.pace().waited - waited);

            let code = probe::code(&answer);
            let words = answer.get("message").or(answer.get("msg"));
            println!(
                "{} {time}/{}: {}, code {code} {}, {} ms",
                question.name,
                question.times,
                question.path,
                words.and_then(Value::as_str).unwrap_or_default(),
                took.as_millis()
            );
            let file = match time {
                1 => format!("{}.json", question.name),
                _ => format!("{}.{time}.json", question.name),
            };
            // The parameters as they are in the list. The inserted values are
            // not saved.
            let record = json!({
                "path": question.path,
                "params": question.params,
                "code": code,
                "shape": probe::shape(&answer),
            });
            fs::write(
                options.out.join(file),
                serde_json::to_string_pretty(&record)?,
            )?;
            if let Some(alarm) = api.pace().alarm {
                return Err(format!("{alarm}: find out why before running this again").into());
            }
            answers.insert(question.name.clone(), answer);
        }
    }
    println!("\nThe results are in {}.", options.out.display());
    Ok(())
}

type Filled = (String, Vec<(String, String)>);

fn filled(question: &Question, answers: &Answers) -> Result<Filled, String> {
    let path = probe::fill(&question.path, answers)?;
    let params = question
        .params
        .iter()
        .map(|(name, value)| {
            let text = match value {
                Value::String(text) => probe::fill(text, answers)?,
                other => other.to_string(),
            };
            Ok((name.clone(), text))
        })
        .collect::<Result<_, String>>()?;
    Ok((path, params))
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        list: PathBuf::new(),
        out: "probe".into(),
        live: false,
        visitor: false,
        data: None,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--list" => options.list = value()?.into(),
            "--out" => options.out = value()?.into(),
            "--live" => options.live = true,
            "--visitor" => options.visitor = true,
            "--data" => options.data = Some(value()?.into()),
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    if options.list.as_os_str().is_empty() {
        return Err(HELP.to_owned());
    }
    Ok(options)
}
