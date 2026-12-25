//! Terminal of the Snowy desktop, with PowerShell in it.

mod config;
mod glyphs;
mod settings;
mod tab;
mod window;

use gtk::prelude::*;
use gtk::{gio, glib};

use window::Window;

/// The arguments: `-d FOLDER` to begin there, `-p PROFILE` by name, and `-e` or `--` with a program of its own.
#[derive(Debug, Default, PartialEq)]
struct Arguments {
    directory: Option<String>,
    profile: Option<String>,
    command: Vec<String>,
}

fn parse(arguments: &[String]) -> Result<Arguments, String> {
    let mut found = Arguments::default();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let mut value = || rest.next().cloned().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "-d" | "--startingDirectory" => found.directory = Some(value()?),
            "-p" | "--profile" => found.profile = Some(value()?),
            "-e" | "--" => {
                found.command = rest.cloned().collect();
                break;
            }
            _ => return Err(format!("unknown argument: {argument}")),
        }
    }
    Ok(found)
}

fn open(app: &gtk::Application, line: &gio::ApplicationCommandLine) -> Result<(), String> {
    let words: Vec<String> = line.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let arguments = parse(&words)?;
    let config = window::config();
    let mut profile = match &arguments.profile {
        Some(name) => Some(config.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(name)).cloned().ok_or(format!("no profile is called {name}"))?),
        None => None,
    };
    if let Some(first) = arguments.command.first() {
        let quoted: Vec<String> = arguments.command.iter().map(|w| glib::shell_quote(w).to_string_lossy().into_owned()).collect();
        let mut own = profile.unwrap_or_default();
        (own.name, own.command) = (first.clone(), quoted.join(" "));
        profile = Some(own);
    }
    // Relative to where the user is, which may not be where the first window was started.
    let directory = arguments.directory.or_else(|| line.cwd().map(|_| ".".into()).filter(|_| !arguments.command.is_empty()));
    let directory = directory.map(|d| line.create_file_for_arg(&d).path().map_or(d, |p| p.to_string_lossy().into_owned()));
    Window::open(app, profile, directory);
    Ok(())
}

fn main() -> glib::ExitCode {
    // Has to be known before GTK starts.
    if config::Config::load().software_rendering && std::env::var_os("GSK_RENDERER").is_none() {
        // SAFETY: nothing else runs yet that could read the environment.
        unsafe { std::env::set_var("GSK_RENDERER", "cairo") };
    }
    glib::set_application_name("Terminal");
    let app = gtk::Application::builder()
        .application_id("org.snowytr.SnowyTerminal")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_startup(|_| snowy_ui::init(include_str!("style.css")));
    app.connect_command_line(|app, line| match open(app, line) {
        Ok(()) => glib::ExitCode::SUCCESS.into(),
        Err(err) => {
            eprintln!("snowy-terminal: {err}");
            glib::ExitCode::from(2).into()
        }
    });
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let words = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        let found = parse(&words("-d /tmp -p Bash -- ls -l -d")).unwrap();
        assert_eq!((found.directory.as_deref(), found.profile.as_deref()), (Some("/tmp"), Some("Bash")));
        assert_eq!(found.command, ["ls", "-l", "-d"]);
        assert!(parse(&words("-d")).is_err());
        assert!(parse(&words("--what")).is_err());
    }
}
