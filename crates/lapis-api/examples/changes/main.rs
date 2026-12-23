//! Tests changes on the user's own account, in groups that each restore the
//! original state. Asks before every step and checks the result. If anything is
//! not as expected, it stops and undoes its changes. Never prints names or
//! texts.
//!
//! Sends nothing without `--live`.

mod collect;
mod comment;
#[path = "../common/mod.rs"]
mod common;
mod playlist;
mod upload;
mod walk;

use std::{env, path::PathBuf, process::ExitCode};

use lapis_model::Accounts;

use common::{Outcome, ask, confirm, finish, start};
use walk::{PAUSE, Step, Walk};

const HELP: &str = "\
cargo run -p lapis-api --features probe --example changes -- [options]

  --only <group>    playlist, collect, comment or upload; required with --live
  --live            talk to the service; without it the steps are only listed
  --yes             do not wait for Enter before every step
  --data <dir>      the directory where the console example saves the session
                    (default: %LOCALAPPDATA%\\lapis-console)

Every step waits for Enter. Press Ctrl+Z and Enter to stop and undo the changes,
or Ctrl+C to stop without undoing them. Reporting stays off.";

struct Group {
    name: &'static str,
    what: &'static str,
    steps: &'static [Step],
}

const GROUPS: [Group; 4] = [
    Group {
        name: "playlist",
        what: "a private playlist, and a song that is liked for a short time",
        steps: &playlist::STEPS,
    },
    Group {
        name: "collect",
        what: "a playlist, an album, an artist and a podcast in the library for a short time",
        steps: &collect::STEPS,
    },
    Group {
        name: "comment",
        what: "comments on a private playlist",
        steps: &comment::STEPS,
    },
    Group {
        name: "upload",
        what: "a generated sound file in the cloud drive",
        steps: &upload::STEPS,
    },
];

struct Options {
    live: bool,
    yes: bool,
    only: Option<&'static Group>,
    data: Option<PathBuf>,
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        live: false,
        yes: false,
        only: None,
        data: None,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--live" => options.live = true,
            "--yes" => options.yes = true,
            "--only" => {
                let name = value()?;
                let group = GROUPS.iter().find(|group| group.name == name);
                options.only = Some(group.ok_or(format!("there is no group called {name}"))?);
            }
            "--data" => options.data = Some(value()?.into()),
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    Ok(options)
}

fn describe(number: usize, step: &Step) {
    println!("\n{number}. {}", step.what);
    for request in step.requests {
        println!("     {request}");
    }
}

fn main() -> ExitCode {
    finish(options().map_err(Into::into).and_then(run))
}

fn run(options: Options) -> Outcome<()> {
    if !options.live {
        println!("{HELP}");
        let is_wanted = |group: &&Group| options.only.is_none_or(|only| only.name == group.name);
        for group in GROUPS.iter().filter(is_wanted) {
            println!("\n== {}: {}", group.name, group.what);
            for (number, step) in group.steps.iter().enumerate() {
                describe(number, step);
            }
        }
        println!("\nNothing was sent. Add --live to talk to the service.");
        return Ok(());
    }

    let group = options.only.ok_or("--live requires a group: see --only")?;
    let api = start(options.data, false, |_| ())?;
    let account = ask(api.account())?.ok_or("not signed in; run the console example first")?;
    api.careful(PAUSE);
    let mut walk = Walk::new(api, account.user.id);
    for (number, step) in group.steps.iter().enumerate() {
        describe(number, step);
        let go_on = if options.yes {
            Ok(())
        } else {
            println!("   Press Enter to continue, or Ctrl+Z and Enter to stop here:");
            confirm()
        };
        if let Err(error) = go_on.and_then(|()| (step.run)(&mut walk)) {
            println!("\nSTOPPED at step {number}: {error}");
            walk.undo();
            return Err("not all steps were completed".into());
        }
    }
    println!("\nEverything went as expected, and the original state is restored.");
    Ok(())
}
